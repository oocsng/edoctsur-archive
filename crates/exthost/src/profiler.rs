//! V8 inspector CPU profiler client, sample distillation, and unresponsive-host analysis.
//! Matches Code-OSS `base/node/profiling.ts`, `extensionHostProfiler.ts`, and `profileAnalysisWorker.ts`.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const DEFAULT_CONNECT_TRIES: usize = 10;
const DEFAULT_RETRY_WAIT: Duration = Duration::from_millis(50);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const DEFAULT_SAMPLING_INTERVAL_US: u64 = 100;

/// Inspector endpoint reported by the Node extension host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectInfo {
    pub host: String,
    pub port: u16,
    pub devtools_url: Option<String>,
}

/// Extension directory used to attribute V8 call frame URLs to an extension id.
#[derive(Debug, Clone)]
pub struct ExtensionLocation {
    pub id: String,
    pub dir: PathBuf,
}

/// Decoded V8 CPU profile (plus raw JSON for lossless `.cpuprofile` saving).
#[derive(Debug, Clone)]
pub struct V8Profile {
    pub nodes: Vec<V8ProfileNode>,
    pub samples: Vec<u32>,
    pub time_deltas: Vec<u64>,
    pub start_time: u64,
    pub end_time: u64,
    pub raw: Value,
}

impl V8Profile {
    pub fn from_value(raw: Value) -> Result<Self, ProfilerError> {
        let obj = raw
            .as_object()
            .ok_or_else(|| ProfilerError::Protocol("profile is not a JSON object".into()))?;
        let start_time = obj
            .get("startTime")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let end_time = obj
            .get("endTime")
            .and_then(Value::as_u64)
            .unwrap_or(start_time);
        let nodes_val = obj
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(|| ProfilerError::Protocol("profile missing nodes array".into()))?;

        let mut nodes = Vec::with_capacity(nodes_val.len());
        for n in nodes_val {
            let id = n.get("id").and_then(Value::as_u64).unwrap_or(0) as u32;
            let children = n
                .get("children")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_u64().map(|x| x as u32))
                        .collect()
                })
                .unwrap_or_default();
            let cf = n.get("callFrame");
            let call_frame = V8CallFrame {
                url: cf
                    .and_then(|c| c.get("url"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                script_id: cf
                    .and_then(|c| c.get("scriptId"))
                    .and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_u64().map(|n| n.to_string())))
                    .unwrap_or_default(),
                function_name: cf
                    .and_then(|c| c.get("functionName"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                line_number: cf
                    .and_then(|c| c.get("lineNumber"))
                    .and_then(Value::as_i64)
                    .unwrap_or(-1),
                column_number: cf
                    .and_then(|c| c.get("columnNumber"))
                    .and_then(Value::as_i64)
                    .unwrap_or(-1),
            };
            nodes.push(V8ProfileNode {
                id,
                children,
                call_frame,
            });
        }

        let samples = obj
            .get("samples")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_u64().map(|x| x as u32))
                    .collect()
            })
            .unwrap_or_default();
        let time_deltas = obj
            .get("timeDeltas")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|v| v.as_u64().or_else(|| v.as_i64().map(|x| x.max(0) as u64)).unwrap_or(0))
                    .collect()
            })
            .unwrap_or_default();

        Ok(Self {
            nodes,
            samples,
            time_deltas,
            start_time,
            end_time,
            raw,
        })
    }
}

#[derive(Debug, Clone)]
pub struct V8ProfileNode {
    pub id: u32,
    pub children: Vec<u32>,
    pub call_frame: V8CallFrame,
}

#[derive(Debug, Clone)]
pub struct V8CallFrame {
    pub url: String,
    pub script_id: String,
    pub function_name: String,
    pub line_number: i64,
    pub column_number: i64,
}

/// Distilled extension host profile matching Code-OSS `IExtensionHostProfile`.
#[derive(Debug, Clone)]
pub struct ExtensionHostProfile {
    pub start_time: u64,
    pub end_time: u64,
    pub deltas: Vec<u64>,
    pub ids: Vec<String>,
    pub raw_data: Value,
}

impl ExtensionHostProfile {
    /// Sum of time deltas (in microseconds) per segment id (`"program"`, `"gc"`, `"self"`, or extension id).
    pub fn aggregated_times(&self) -> HashMap<String, u64> {
        let mut out = HashMap::new();
        for (id, &delta) in self.ids.iter().zip(self.deltas.iter()) {
            *out.entry(id.clone()).or_insert(0) += delta;
        }
        out
    }

    /// Total time (in microseconds) attributed to `extension_id` (case-insensitive).
    pub fn time_for(&self, extension_id: &str) -> u64 {
        let key = extension_id.to_ascii_lowercase();
        self.ids
            .iter()
            .zip(self.deltas.iter())
            .filter(|(id, _)| id.to_ascii_lowercase() == key)
            .map(|(_, &d)| d)
            .sum()
    }
}

/// Top-category summary for auto-profiler blame (`extensionsAutoProfiler.ts`).
#[derive(Debug, Clone, PartialEq)]
pub struct LocationAnalysis {
    pub top_category: String,
    pub top_aggregated_us: u64,
    pub total_us: u64,
    pub top_percentage: f64,
}

impl LocationAnalysis {
    /// Code-OSS `extensionsAutoProfiler.ts:213`: `topPercentage >= 95 && topAggregated >= 5e6`.
    pub fn exceeds_blame_threshold(&self) -> bool {
        self.top_percentage >= 95.0 && self.top_aggregated_us >= 5_000_000
    }
}

#[derive(Debug)]
pub enum ProfilerError {
    NoTarget,
    RuntimePaused,
    Protocol(String),
    Io(std::io::Error),
}

impl fmt::Display for ProfilerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTarget => write!(f, "no inspector target available"),
            Self::RuntimePaused => write!(f, "runtime is paused"),
            Self::Protocol(msg) => write!(f, "inspector protocol error: {msg}"),
            Self::Io(e) => write!(f, "inspector I/O error: {e}"),
        }
    }
}

impl std::error::Error for ProfilerError {}

impl From<std::io::Error> for ProfilerError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Parses a Node inspector URL (`ws://<host>:<port>/<auth>`) from extension host stderr
/// (Code-OSS `localProcessExtensionHost.ts:319-329`).
pub fn parse_inspector_url(text: &str) -> Option<InspectInfo> {
    // Only Node's own, complete line: extensions write to the same stderr.
    const PREFIX: &str = "Debugger listening on ws://";
    let rest = &text[text.find(PREFIX)? + PREFIX.len()..];
    let token = rest.split_once('\n')?.0.trim_end();
    let (host_port, auth) = token.split_once('/')?;
    if auth.is_empty() {
        return None;
    }
    let (host, port_str) = host_port.rsplit_once(':')?;
    let port: u16 = port_str.parse().ok()?;
    if host.is_empty() {
        return None;
    }
    let devtools_url = format!(
        "devtools://devtools/bundled/js_app.html?v8only=true&ws={host}:{port}/{auth}"
    );
    Some(InspectInfo {
        host: host.to_owned(),
        port,
        devtools_url: Some(devtools_url),
    })
}

/// Minimal RFC 6455 WebSocket + CDP JSON-RPC client over TCP for the local V8 inspector.
struct CdpClient {
    stream: TcpStream,
    read_buf: Vec<u8>,
    next_id: u64,
    mask_seed: u32,
}

impl CdpClient {
    async fn connect(ws_url: &str) -> Result<Self, ProfilerError> {
        let rest = ws_url
            .strip_prefix("ws://")
            .ok_or_else(|| ProfilerError::Protocol(format!("unsupported ws url: {ws_url}")))?;
        let (host_port, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let mut stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(host_port))
            .await
            .map_err(|_| ProfilerError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "inspector connect timed out")))??;

        let req = format!(
            "GET {path} HTTP/1.1\r\n\
             Host: {host_port}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await?;

        let mut buf = Vec::with_capacity(512);
        let mut tmp = [0u8; 512];
        let header_end = loop {
            if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                break pos + 4;
            }
            if buf.len() > 16 * 1024 {
                return Err(ProfilerError::Protocol("websocket upgrade header too large".into()));
            }
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Err(ProfilerError::Protocol("EOF during websocket handshake".into()));
            }
            buf.extend_from_slice(&tmp[..n]);
        };

        let status_line = String::from_utf8_lossy(&buf[..header_end]);
        let first_line = status_line.lines().next().unwrap_or("");
        if !first_line.contains(" 101 ") {
            return Err(ProfilerError::Protocol(format!(
                "websocket upgrade failed: {first_line}"
            )));
        }
        let leftover = buf.split_off(header_end);

        Ok(Self {
            stream,
            read_buf: leftover,
            next_id: 1,
            mask_seed: 0x1234_5678,
        })
    }

    async fn read_exact_buffered(&mut self, out: &mut [u8]) -> Result<(), ProfilerError> {
        let mut filled = 0;
        if !self.read_buf.is_empty() {
            let take = self.read_buf.len().min(out.len());
            out[..take].copy_from_slice(&self.read_buf[..take]);
            self.read_buf.drain(..take);
            filled = take;
        }
        if filled < out.len() {
            self.stream.read_exact(&mut out[filled..]).await?;
        }
        Ok(())
    }

    async fn write_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), ProfilerError> {
        self.mask_seed = self.mask_seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let mask = self.mask_seed.to_be_bytes();

        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | (opcode & 0x0f));
        if payload.len() < 126 {
            frame.push(0x80 | (payload.len() as u8));
        } else if payload.len() <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        self.stream.write_all(&frame).await?;
        Ok(())
    }

    async fn recv_text(&mut self) -> Result<String, ProfilerError> {
        let mut assembled = Vec::new();
        loop {
            let mut hdr = [0u8; 2];
            self.read_exact_buffered(&mut hdr).await?;
            let fin = (hdr[0] & 0x80) != 0;
            let opcode = hdr[0] & 0x0f;
            let masked = (hdr[1] & 0x80) != 0;
            let mut len = (hdr[1] & 0x7f) as u64;
            if len == 126 {
                let mut ext = [0u8; 2];
                self.read_exact_buffered(&mut ext).await?;
                len = u16::from_be_bytes(ext) as u64;
            } else if len == 127 {
                let mut ext = [0u8; 8];
                self.read_exact_buffered(&mut ext).await?;
                len = u64::from_be_bytes(ext);
            }
            let mut mask = [0u8; 4];
            if masked {
                self.read_exact_buffered(&mut mask).await?;
            }
            let mut payload = vec![0u8; len as usize];
            self.read_exact_buffered(&mut payload).await?;
            if masked {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= mask[i % 4];
                }
            }

            match opcode {
                0x8 => return Err(ProfilerError::Protocol("inspector closed websocket".into())),
                0x9 => {
                    self.write_frame(0xA, &payload).await?;
                }
                0xA => {}
                0x0..=0x2 => {
                    assembled.extend_from_slice(&payload);
                    if fin {
                        return String::from_utf8(assembled)
                            .map_err(|e| ProfilerError::Protocol(format!("invalid utf-8 frame: {e}")));
                    }
                }
                _ => {}
            }
        }
    }

    async fn send_command(
        &mut self,
        method: &str,
        params: Value,
        mut on_event: impl FnMut(&str, &Value),
    ) -> Result<Value, ProfilerError> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({
            "id": id,
            "method": method,
            "params": params,
        })
        .to_string();
        self.write_frame(0x1, payload.as_bytes()).await?;

        loop {
            let text = self.recv_text().await?;
            let msg: Value = serde_json::from_str(&text)
                .map_err(|e| ProfilerError::Protocol(format!("invalid CDP JSON: {e}")))?;
            if msg.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(err) = msg.get("error") {
                    let reason = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown CDP error");
                    return Err(ProfilerError::Protocol(reason.to_owned()));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
            if let Some(ev_method) = msg.get("method").and_then(Value::as_str) {
                on_event(ev_method, msg.get("params").unwrap_or(&Value::Null));
            }
        }
    }

    async fn close(mut self) {
        let _ = self.write_frame(0x8, &[]).await;
        let _ = self.stream.shutdown().await;
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

async fn discover_target_once(host: &str, port: u16) -> Result<String, ProfilerError> {
    let addr = format!("{host}:{port}");
    let mut stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr))
        .await
        .map_err(|_| ProfilerError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "inspector /json timed out")))??;

    let req = format!("GET /json HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await?;

    let body = tokio::time::timeout(CONNECT_TIMEOUT, read_http_body(&mut stream))
        .await
        .map_err(|_| ProfilerError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "inspector /json timed out")))??;

    let targets: Vec<Value> = serde_json::from_slice(&body)
        .map_err(|e| ProfilerError::Protocol(format!("invalid /json target list: {e}")))?;

    for target in targets {
        let Some(ws_url) = target.get("webSocketDebuggerUrl").and_then(Value::as_str) else {
            continue;
        };
        if ws_url.is_empty() {
            continue;
        }
        let kind = target.get("type").and_then(Value::as_str).unwrap_or("");
        if kind == "page" {
            let url = target.get("url").and_then(Value::as_str).unwrap_or("");
            if !url.contains("bootstrap/index.html") {
                continue;
            }
        }
        return Ok(ws_url.to_owned());
    }
    Err(ProfilerError::NoTarget)
}

/// Reads the response by its `Content-Length`: Node keeps the connection open whatever was asked.
async fn read_http_body(stream: &mut TcpStream) -> Result<Vec<u8>, ProfilerError> {
    let mut resp = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        if let Some(end) = find_subslice(&resp, b"\r\n\r\n") {
            let length = String::from_utf8_lossy(&resp[..end])
                .to_ascii_lowercase()
                .lines()
                .find_map(|l| l.strip_prefix("content-length:")?.trim().parse::<usize>().ok())
                .ok_or_else(|| ProfilerError::Protocol("/json response without Content-Length".into()))?;
            if resp.len() >= end + 4 + length {
                return Ok(resp[end + 4..end + 4 + length].to_vec());
            }
        }
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            return Err(ProfilerError::Protocol("malformed HTTP response from /json".into()));
        }
        resp.extend_from_slice(&buf[..n]);
    }
}

/// Active CDP profiling session over the V8 inspector websocket.
pub struct InspectorSession {
    client: CdpClient,
}

impl InspectorSession {
    pub async fn start(
        host: &str,
        port: u16,
        check_for_paused: bool,
    ) -> Result<Self, ProfilerError> {
        Self::start_with_retry(
            host,
            port,
            check_for_paused,
            DEFAULT_CONNECT_TRIES,
            DEFAULT_RETRY_WAIT,
        )
        .await
    }

    pub async fn start_with_retry(
        host: &str,
        port: u16,
        check_for_paused: bool,
        tries: usize,
        retry_wait: Duration,
    ) -> Result<Self, ProfilerError> {
        let attempts = tries.max(1);
        let mut last_err = ProfilerError::NoTarget;
        let mut client = None;

        for attempt in 0..attempts {
            match discover_target_once(host, port).await {
                Ok(ws_url) => match CdpClient::connect(&ws_url).await {
                    Ok(c) => {
                        client = Some(c);
                        break;
                    }
                    Err(e) => last_err = e,
                },
                Err(e) => last_err = e,
            }
            if attempt + 1 < attempts {
                tokio::time::sleep(retry_wait).await;
            }
        }

        let mut client = match client {
            Some(c) => c,
            None => return Err(last_err),
        };

        if check_for_paused {
            let mut is_paused = false;
            client
                .send_command("Debugger.enable", json!({}), |method, _| {
                    if method == "Debugger.paused" {
                        is_paused = true;
                    }
                })
                .await?;
            if is_paused {
                return Err(ProfilerError::RuntimePaused);
            }
        } else {
            client
                .send_command("Runtime.runIfWaitingForDebugger", json!({}), |_, _| {})
                .await?;
        }

        client
            .send_command("Profiler.enable", json!({}), |_, _| {})
            .await?;
        client
            .send_command(
                "Profiler.setSamplingInterval",
                json!({ "interval": DEFAULT_SAMPLING_INTERVAL_US }),
                |_, _| {},
            )
            .await?;
        client
            .send_command("Profiler.start", json!({}), |_, _| {})
            .await?;

        Ok(Self { client })
    }

    pub async fn stop(mut self) -> Result<V8Profile, ProfilerError> {
        let res = self
            .client
            .send_command("Profiler.stop", json!({}), |_, _| {})
            .await?;
        self.client.close().await;
        let profile_val = res
            .get("profile")
            .cloned()
            .ok_or_else(|| ProfilerError::Protocol("Profiler.stop reply missing profile".into()))?;
        V8Profile::from_value(profile_val)
    }
}

/// Blocking wrapper around [`InspectorSession`] using a private single-thread Tokio runtime,
/// safe to run inside non-Tokio executors such as GPUI's `background_spawn`.
pub struct BlockingSession {
    rt: tokio::runtime::Runtime,
    session: InspectorSession,
}

impl BlockingSession {
    pub fn start(host: &str, port: u16, check_for_paused: bool) -> Result<Self, ProfilerError> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let session = rt.block_on(InspectorSession::start(host, port, check_for_paused))?;
        Ok(Self { rt, session })
    }

    pub fn stop(self) -> Result<V8Profile, ProfilerError> {
        self.rt.block_on(self.session.stop())
    }
}

fn normalize_dir_prefix(dir: &Path) -> String {
    let mut s = dir.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        s = s.to_ascii_lowercase();
    }
    while s.ends_with('/') {
        s.pop();
    }
    s.push('/');
    s
}

fn decode_file_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file://")?;
    // Strip authority (usually empty in `file:///...` or `localhost`).
    let path = if let Some(p) = rest.strip_prefix('/') {
        p
    } else {
        let (_, p) = rest.split_once('/')?;
        p
    };
    let decoded = percent_decode(path);
    // On Windows `file:///C:/foo` -> `C:/foo`; on Unix keep leading `/`.
    if decoded.len() >= 2 && decoded.as_bytes()[0].is_ascii_alphabetic() && decoded.as_bytes()[1] == b':' {
        Some(decoded)
    } else {
        Some(format!("/{decoded}"))
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn normalize_frame_url(url: &str) -> Option<String> {
    if url.is_empty() {
        return None;
    }
    let path = if url.starts_with("file://") {
        decode_file_url(url)?.replace('\\', "/")
    } else if url.starts_with('/') || (url.len() >= 3 && url.as_bytes()[1] == b':') {
        url.replace('\\', "/")
    } else {
        return None;
    };
    Some(if cfg!(windows) {
        path.to_ascii_lowercase()
    } else {
        path
    })
}

fn match_extension<'a>(url: &str, normalized_exts: &'a [(String, &'a str)]) -> Option<&'a str> {
    let path = normalize_frame_url(url)?;
    let mut best: Option<(usize, &'a str)> = None;
    for (prefix, id) in normalized_exts {
        if path.starts_with(prefix.as_str()) {
            let len = prefix.len();
            if best.is_none_or(|(b_len, _)| len > b_len) {
                best = Some((len, *id));
            }
        }
    }
    best.map(|(_, id)| id)
}

/// Distills a raw V8 profile into extension-attributed segments (`extensionHostProfiler.ts:38-132`).
pub fn distill(profile: V8Profile, extensions: &[ExtensionLocation]) -> ExtensionHostProfile {
    let normalized_exts: Vec<(String, &str)> = extensions
        .iter()
        .map(|e| (normalize_dir_prefix(&e.dir), e.id.as_str()))
        .collect();

    let ids_to_nodes: HashMap<u32, &V8ProfileNode> =
        profile.nodes.iter().map(|n| (n.id, n)).collect();
    let mut ids_to_segment: HashMap<u32, Option<String>> = HashMap::with_capacity(profile.nodes.len());

    fn visit(
        node: &V8ProfileNode,
        mut segment_id: Option<String>,
        ids_to_nodes: &HashMap<u32, &V8ProfileNode>,
        ids_to_segment: &mut HashMap<u32, Option<String>>,
        normalized_exts: &[(String, &str)],
    ) {
        if segment_id.is_none() {
            match node.call_frame.function_name.as_str() {
                "(root)" => {}
                "(program)" => segment_id = Some("program".to_owned()),
                "(garbage collector)" => segment_id = Some("gc".to_owned()),
                _ => segment_id = Some("self".to_owned()),
            }
        } else if segment_id.as_deref() == Some("self") && !node.call_frame.url.is_empty()
            && let Some(ext_id) = match_extension(&node.call_frame.url, normalized_exts)
        {
            segment_id = Some(ext_id.to_owned());
        }

        ids_to_segment.insert(node.id, segment_id.clone());
        for &child_id in &node.children {
            if let Some(&child) = ids_to_nodes.get(&child_id) {
                visit(child, segment_id.clone(), ids_to_nodes, ids_to_segment, normalized_exts);
            }
        }
    }

    if let Some(root) = profile.nodes.first() {
        visit(root, None, &ids_to_nodes, &mut ids_to_segment, &normalized_exts);
    }

    let mut distilled_deltas = Vec::new();
    let mut distilled_ids = Vec::new();
    let mut curr_time: u64 = 0;
    let mut curr_id: Option<String> = None;

    for (i, &sample_id) in profile.samples.iter().enumerate() {
        let seg = ids_to_segment.get(&sample_id).and_then(Clone::clone);
        let delta = profile.time_deltas.get(i).copied().unwrap_or(0);
        if seg != curr_id {
            if let Some(prev) = curr_id.take() {
                distilled_ids.push(prev);
                distilled_deltas.push(curr_time);
            }
            curr_id = seg;
            curr_time = 0;
        }
        curr_time += delta;
    }
    if let Some(prev) = curr_id {
        distilled_ids.push(prev);
        distilled_deltas.push(curr_time);
    }

    ExtensionHostProfile {
        start_time: profile.start_time,
        end_time: profile.end_time,
        deltas: distilled_deltas,
        ids: distilled_ids,
        raw_data: profile.raw,
    }
}

/// Aggregates self-time by extension location (`profileAnalysisWorker.ts` + `extensionsAutoProfiler.ts`).
pub fn analyse_by_location(
    profile: &V8Profile,
    extensions: &[ExtensionLocation],
) -> Option<LocationAnalysis> {
    let normalized_exts: Vec<(String, &str)> = extensions
        .iter()
        .map(|e| (normalize_dir_prefix(&e.dir), e.id.as_str()))
        .collect();

    let mut self_times: HashMap<u32, u64> = HashMap::new();
    for (i, &sample_id) in profile.samples.iter().enumerate() {
        let delta = profile.time_deltas.get(i).copied().unwrap_or(0);
        *self_times.entry(sample_id).or_insert(0) += delta;
    }

    let mut by_category: HashMap<String, u64> = HashMap::new();
    for node in &profile.nodes {
        let self_time = self_times.get(&node.id).copied().unwrap_or(0);
        if self_time == 0 {
            continue;
        }
        let category = match_extension(&node.call_frame.url, &normalized_exts)
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| {
                if node.call_frame.function_name.is_empty() {
                    "(anonymous)".to_owned()
                } else {
                    node.call_frame.function_name.clone()
                }
            });
        *by_category.entry(category).or_insert(0) += self_time;
    }

    let mut total_us: u64 = 0;
    let mut top_category = String::new();
    let mut top_aggregated_us: u64 = 0;
    for (cat, time) in by_category {
        total_us += time;
        if time > top_aggregated_us {
            top_aggregated_us = time;
            top_category = cat;
        }
    }
    if total_us == 0 {
        return None;
    }
    let top_percentage = (top_aggregated_us as f64) / ((total_us as f64) / 100.0);
    Some(LocationAnalysis {
        top_category,
        top_aggregated_us,
        total_us,
        top_percentage,
    })
}

/// Rewrites absolute filesystem paths and URLs in `callFrame.url` (`profiling.ts:52-61`).
pub fn rewrite_absolute_paths(raw: &Value, replace: &str) -> Value {
    let mut out = raw.clone();
    if let Some(nodes) = out.get_mut("nodes").and_then(Value::as_array_mut) {
        for node in nodes {
            if let Some(url_val) = node
                .get_mut("callFrame")
                .and_then(|cf| cf.get_mut("url"))
                && let Some(url) = url_val.as_str()
                && is_absolute_or_uri(url)
            {
                let base = url
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(url);
                *url_val = Value::String(format!("{replace}/{base}"));
            }
        }
    }
    out
}

fn is_absolute_or_uri(url: &str) -> bool {
    if url.starts_with('/') || url.starts_with('\\') {
        return true;
    }
    if url.len() >= 3 && url.as_bytes()[0].is_ascii_alphabetic() && url.as_bytes()[1] == b':' {
        return true;
    }
    if let Some(idx) = url.find("://") {
        let scheme = &url[..idx];
        return !scheme.is_empty()
            && scheme.as_bytes()[0].is_ascii_alphabetic()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-'));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Minimal fake V8 inspector server speaking HTTP `/json` + RFC 6455 WebSocket + CDP.
    struct FakeInspector {
        port: u16,
        seen_methods: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        _task: tokio::task::JoinHandle<()>,
    }

    impl FakeInspector {
        async fn start(profile: Value, emit_paused: bool) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let seen_methods = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let seen_clone = seen_methods.clone();

            let task = tokio::spawn(async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    let profile = profile.clone();
                    let seen = seen_clone.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 4096];
                        let Ok(n) = stream.read(&mut buf).await else { return };
                        if n == 0 {
                            return;
                        }
                        let req = String::from_utf8_lossy(&buf[..n]);
                        if req.starts_with("GET /json") {
                            let body = json!([{
                                "description": "node.js instance",
                                "id": "fake-target-1",
                                "title": "bootstrap-fork.js",
                                "type": "node",
                                "url": "file:///bootstrap-fork.js",
                                "webSocketDebuggerUrl": format!("ws://127.0.0.1:{port}/fake-target-1")
                            }])
                            .to_string();
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes()).await;
                            // Like Node, leave closing to the client.
                            let _ = stream.read(&mut buf).await;
                            return;
                        }
                        if req.starts_with("GET /fake-target-1") {
                            let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n";
                            if stream.write_all(resp.as_bytes()).await.is_err() {
                                return;
                            }
                            while let Some(text) = read_ws_text_frame(&mut stream).await {
                                let Ok(msg) = serde_json::from_str::<Value>(&text) else { break };
                                let id = msg["id"].as_u64().unwrap_or(0);
                                let method = msg["method"].as_str().unwrap_or("").to_string();
                                seen.lock().unwrap().push(method.clone());

                                if method == "Debugger.enable" && emit_paused {
                                    let ev = json!({"method": "Debugger.paused", "params": {}}).to_string();
                                    let _ = write_ws_text_frame(&mut stream, &ev).await;
                                }
                                let reply = if method == "Profiler.stop" {
                                    json!({"id": id, "result": {"profile": profile}})
                                } else {
                                    json!({"id": id, "result": {}})
                                };
                                if write_ws_text_frame(&mut stream, &reply.to_string()).await.is_err() {
                                    break;
                                }
                            }
                        }
                    });
                }
            });

            Self {
                port,
                seen_methods,
                _task: task,
            }
        }
    }

    async fn read_ws_text_frame(stream: &mut tokio::net::TcpStream) -> Option<String> {
        let mut hdr = [0u8; 2];
        stream.read_exact(&mut hdr).await.ok()?;
        let opcode = hdr[0] & 0x0f;
        if opcode == 0x8 {
            return None;
        }
        let masked = (hdr[1] & 0x80) != 0;
        let mut len = (hdr[1] & 0x7f) as u64;
        if len == 126 {
            let mut ext = [0u8; 2];
            stream.read_exact(&mut ext).await.ok()?;
            len = u16::from_be_bytes(ext) as u64;
        } else if len == 127 {
            let mut ext = [0u8; 8];
            stream.read_exact(&mut ext).await.ok()?;
            len = u64::from_be_bytes(ext);
        }
        let mut mask = [0u8; 4];
        if masked {
            stream.read_exact(&mut mask).await.ok()?;
        }
        let mut payload = vec![0u8; len as usize];
        stream.read_exact(&mut payload).await.ok()?;
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        String::from_utf8(payload).ok()
    }

    async fn write_ws_text_frame(stream: &mut tokio::net::TcpStream, text: &str) -> std::io::Result<()> {
        let bytes = text.as_bytes();
        let mut frame = Vec::with_capacity(bytes.len() + 10);
        frame.push(0x81);
        if bytes.len() < 126 {
            frame.push(bytes.len() as u8);
        } else if bytes.len() <= u16::MAX as usize {
            frame.push(126);
            frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        } else {
            frame.push(127);
            frame.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
        }
        frame.extend_from_slice(bytes);
        stream.write_all(&frame).await
    }

    fn sample_v8_profile(ext_a_url: &str, ext_b_url: &str) -> Value {
        json!({
            "startTime": 1000,
            "endTime": 11000,
            "nodes": [
                { "id": 1, "callFrame": { "functionName": "(root)", "scriptId": "0", "url": "", "lineNumber": -1, "columnNumber": -1 }, "children": [2, 3, 4] },
                { "id": 2, "callFrame": { "functionName": "(program)", "scriptId": "0", "url": "", "lineNumber": -1, "columnNumber": -1 }, "children": [] },
                { "id": 3, "callFrame": { "functionName": "(garbage collector)", "scriptId": "0", "url": "", "lineNumber": -1, "columnNumber": -1 }, "children": [] },
                { "id": 4, "callFrame": { "functionName": "runHost", "scriptId": "1", "url": "file:///exthost/main.js", "lineNumber": 1, "columnNumber": 0 }, "children": [5, 7] },
                { "id": 5, "callFrame": { "functionName": "activate", "scriptId": "2", "url": ext_a_url, "lineNumber": 10, "columnNumber": 0 }, "children": [6] },
                { "id": 6, "callFrame": { "functionName": "helperInNode", "scriptId": "3", "url": "node:internal/fs", "lineNumber": 5, "columnNumber": 0 }, "children": [] },
                { "id": 7, "callFrame": { "functionName": "work", "scriptId": "4", "url": ext_b_url, "lineNumber": 20, "columnNumber": 0 }, "children": [] }
            ],
            "samples": [2, 4, 5, 6, 7, 3],
            "timeDeltas": [1000, 500, 2000, 1500, 4000, 1000]
        })
    }

    #[test]
    fn parses_inspector_url_from_node_stderr() {
        let stderr = "Debugger listening on ws://127.0.0.1:9229/1a2b3c4d-5678\nFor help, see: https://nodejs.org/en/docs/inspector\n";
        let info = parse_inspector_url(stderr).expect("should parse ws url");
        assert_eq!(info.host, "127.0.0.1");
        assert_eq!(info.port, 9229);
        assert_eq!(
            info.devtools_url.as_deref(),
            Some("devtools://devtools/bundled/js_app.html?v8only=true&ws=127.0.0.1:9229/1a2b3c4d-5678")
        );
    }

    #[test]
    fn inspector_url_is_only_read_from_a_whole_node_line() {
        // An extension logging some other websocket, or half of Node's line.
        assert_eq!(parse_inspector_url("connecting to ws://example.com:80/socket\n"), None);
        assert_eq!(parse_inspector_url("Debugger listening on ws://127.0.0.1:9229/1a2b"), None);
    }

    #[tokio::test]
    async fn inspector_session_runs_cdp_profiler_sequence() {
        let raw = sample_v8_profile("file:///C:/exts/acme.alpha/out/ext.js", "file:///C:/exts/acme.beta/out/ext.js");
        let fake = FakeInspector::start(raw.clone(), false).await;

        let session = InspectorSession::start("127.0.0.1", fake.port, true)
            .await
            .expect("should connect and start profiling");
        let profile = session.stop().await.expect("should stop and return profile");

        assert_eq!(profile.start_time, 1000);
        assert_eq!(profile.end_time, 11000);
        assert_eq!(profile.nodes.len(), 7);
        assert_eq!(profile.samples, vec![2, 4, 5, 6, 7, 3]);
        assert_eq!(
            *fake.seen_methods.lock().unwrap(),
            vec![
                "Debugger.enable",
                "Profiler.enable",
                "Profiler.setSamplingInterval",
                "Profiler.start",
                "Profiler.stop",
            ]
        );
    }

    #[tokio::test]
    async fn inspector_session_rejects_paused_runtime() {
        let raw = sample_v8_profile("file:///C:/exts/acme.alpha/out/ext.js", "file:///C:/exts/acme.beta/out/ext.js");
        let fake = FakeInspector::start(raw, true).await;

        let err = InspectorSession::start("127.0.0.1", fake.port, true)
            .await
            .err()
            .expect("should fail when runtime is paused");
        assert!(matches!(err, ProfilerError::RuntimePaused), "got {err:?}");
    }

    #[test]
    fn distill_attributes_samples_to_extensions_and_collapses_segments() {
        let raw = sample_v8_profile(
            "file:///C:/exts/acme.alpha/out/ext.js",
            "file:///C:/exts/acme.beta/out/ext.js",
        );
        let v8 = V8Profile::from_value(raw).unwrap();
        let exts = vec![
            ExtensionLocation { id: "acme.alpha".into(), dir: PathBuf::from(r"C:\exts\acme.alpha") },
            ExtensionLocation { id: "acme.beta".into(), dir: PathBuf::from(r"C:\exts\acme.beta") },
        ];
        let distilled = distill(v8, &exts);
        // Samples 5 and 6 both attribute to acme.alpha and collapse into one 3500us segment.
        assert_eq!(distilled.ids, vec!["program", "self", "acme.alpha", "acme.beta", "gc"]);
        assert_eq!(distilled.deltas, vec![1000, 500, 3500, 4000, 1000]);
        assert_eq!(distilled.time_for("acme.alpha"), 3500);
        assert_eq!(distilled.time_for("acme.beta"), 4000);
    }

    #[test]
    fn analyse_by_location_detects_unresponsive_culprit() {
        let v8 = V8Profile {
            start_time: 0,
            end_time: 5_200_000,
            nodes: vec![
                V8ProfileNode { id: 1, children: vec![2], call_frame: V8CallFrame { url: "".into(), script_id: "0".into(), function_name: "(root)".into(), line_number: -1, column_number: -1 } },
                V8ProfileNode { id: 2, children: vec![], call_frame: V8CallFrame { url: "file:///C:/exts/acme.slow/out/ext.js".into(), script_id: "2".into(), function_name: "spin".into(), line_number: 1, column_number: 0 } },
            ],
            samples: vec![2, 2],
            time_deltas: vec![2_600_000, 2_600_000],
            raw: Value::Null,
        };
        let exts = vec![ExtensionLocation {
            id: "acme.slow".into(),
            dir: PathBuf::from(r"C:\exts\acme.slow"),
        }];
        let analysis = analyse_by_location(&v8, &exts).expect("should find top category");
        assert_eq!(analysis.top_category, "acme.slow");
        assert_eq!(analysis.top_aggregated_us, 5_200_000);
        assert!(analysis.exceeds_blame_threshold());
    }

    #[test]
    fn rewrite_absolute_paths_strips_user_directories() {
        let raw = json!({
            "nodes": [
                { "id": 1, "callFrame": { "url": "file:///C:/Users/example/exts/a/index.js", "functionName": "f" } },
                { "id": 2, "callFrame": { "url": "relative/mod.js", "functionName": "g" } }
            ]
        });
        let rewritten = rewrite_absolute_paths(&raw, "piiRemoved");
        assert_eq!(rewritten["nodes"][0]["callFrame"]["url"], "piiRemoved/index.js");
        assert_eq!(rewritten["nodes"][1]["callFrame"]["url"], "relative/mod.js");
    }
}
