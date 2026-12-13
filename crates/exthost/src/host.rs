//! Extension host process launch, named-pipe transport, handshake, and RPC loop.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};

use crate::frame::{Frame, FrameDecoder, FrameKind, encode_frame};
use crate::ids::Ids;
use crate::profiler::{InspectInfo, parse_inspector_url};
use crate::rpc::{self, Args, Message, MixedArg};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(60);
const EXIT_WAIT_TIMEOUT: Duration = Duration::from_secs(3);
const STDERR_DRAIN_TIMEOUT: Duration = Duration::from_millis(200);
const STDERR_TAIL_LIMIT: usize = 4096;
/// Code-OSS `RPCProtocol.UNRESPONSIVE_TIME` (3s).
const UNRESPONSIVE_TIME: Duration = Duration::from_secs(3);

const READY: u8 = 2;
const INITIALIZED: u8 = 1;
const TERMINATE: u8 = 3;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static PIPE_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub node: PathBuf,
    pub code_oss: PathBuf,
    pub init_data: Value,
    /// `Some(p)` starts Node with its inspector open on port `p`. `None` keeps it shut until
    /// [`HostHandle::enable_inspect_port`].
    pub inspect_port: Option<u16>,
}

#[derive(Debug)]
pub enum StartError {
    NodeNotFound,
    CodeOssNotFound,
    Io(std::io::Error),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NodeNotFound => write!(f, "node executable not found"),
            Self::CodeOssNotFound => write!(f, "Code-OSS extension host build not found"),
            Self::Io(e) => write!(f, "failed to start extension host: {e}"),
        }
    }
}

impl std::error::Error for StartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RpcError {
    Remote(String),
    EmptyError,
    UnknownActor(String),
    Closed,
    InvalidReply(String),
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Remote(msg) => write!(f, "remote error: {msg}"),
            Self::EmptyError => write!(f, "remote returned empty error"),
            Self::UnknownActor(name) => write!(f, "unknown ExtHost actor: {name}"),
            Self::Closed => write!(f, "extension host connection closed"),
            Self::InvalidReply(msg) => write!(f, "invalid rpc reply: {msg}"),
        }
    }
}

impl std::error::Error for RpcError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Json(Value),
    Buffer(Vec<u8>),
    Empty,
}

#[derive(Debug, Clone)]
pub struct Request {
    pub req: u32,
    pub actor: &'static str,
    pub method: String,
    pub args: Vec<Value>,
    pub buffers: Vec<Vec<u8>>,
}

#[derive(Debug)]
pub enum HostEvent {
    Ready,
    InspectPort(InspectInfo),
    ResponsiveStateChanged { responsive: bool },
    Request(Request),
    Cancel { req: u32 },
    Exited { code: Option<i32>, stderr_tail: String },
}

enum Cmd {
    Call {
        req: u32,
        actor: String,
        rpc_id: u8,
        method: String,
        args: Vec<Value>,
        cancellable: bool,
        tx: oneshot::Sender<Result<Reply, RpcError>>,
    },
    Cancel(u32),
    Reply {
        req: u32,
        res: Result<Reply, String>,
    },
    Terminate,
    EnableInspectPort,
}

/// Pending RPC call to an ExtHost actor. Dropping while pending sends `Cancel`.
pub struct Call {
    req: u32,
    cmd_tx: Option<mpsc::UnboundedSender<Cmd>>,
    rx: Option<oneshot::Receiver<Result<Reply, RpcError>>>,
    immediate: Option<Result<Reply, RpcError>>,
    done: bool,
}

impl Call {
    fn ready(res: Result<Reply, RpcError>) -> Self {
        Self {
            req: 0,
            cmd_tx: None,
            rx: None,
            immediate: Some(res),
            done: true,
        }
    }
}

impl Future for Call {
    type Output = Result<Reply, RpcError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if let Some(res) = self.immediate.take() {
            self.done = true;
            return Poll::Ready(res);
        }
        let Some(rx) = self.rx.as_mut() else {
            self.done = true;
            return Poll::Ready(Err(RpcError::Closed));
        };
        match Pin::new(rx).poll(cx) {
            Poll::Ready(Ok(res)) => {
                self.done = true;
                Poll::Ready(res)
            }
            Poll::Ready(Err(_)) => {
                self.done = true;
                Poll::Ready(Err(RpcError::Closed))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        if !self.done && self.req != 0
            && let Some(tx) = &self.cmd_tx
        {
            let _ = tx.send(Cmd::Cancel(self.req));
        }
    }
}

#[derive(Clone)]
pub struct HostHandle {
    cmd_tx: mpsc::UnboundedSender<Cmd>,
    next_req: Arc<AtomicU32>,
    pid: Option<u32>,
}

impl HostHandle {
    /// Sends an RPC request to an `ExtHost*` actor without a trailing `CancellationToken`.
    pub fn call(&self, actor: &str, method: &str, args: Vec<Value>) -> Call {
        self.call_inner(actor, method, args, false)
    }

    /// Sends an RPC request whose Code-OSS signature ends in a `CancellationToken`.
    /// The token argument is omitted from `args` as `rpcProtocol.ts` expects.
    pub fn call_cancellable(&self, actor: &str, method: &str, args: Vec<Value>) -> Call {
        self.call_inner(actor, method, args, true)
    }

    fn call_inner(&self, actor: &str, method: &str, args: Vec<Value>, cancellable: bool) -> Call {
        let Some(rpc_id) = Ids::ext_host(actor) else {
            return Call::ready(Err(RpcError::UnknownActor(actor.to_owned())));
        };
        let req = self.next_req.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(Cmd::Call {
                req,
                actor: actor.to_owned(),
                rpc_id,
                method: method.to_owned(),
                args,
                cancellable,
                tx,
            })
            .is_err()
        {
            return Call::ready(Err(RpcError::Closed));
        }
        Call {
            req,
            cmd_tx: Some(self.cmd_tx.clone()),
            rx: Some(rx),
            immediate: None,
            done: false,
        }
    }

    /// Replies to an incoming MainThread request, sending `Acknowledged` first.
    pub fn reply(&self, req: u32, r: Result<Reply, String>) {
        let _ = self.cmd_tx.send(Cmd::Reply { req, res: r });
    }

    /// Asks the extension host to terminate cleanly.
    pub fn terminate(&self) {
        let _ = self.cmd_tx.send(Cmd::Terminate);
    }

    /// Opens the Node inspector of the running host; its URL arrives as [`HostEvent::InspectPort`].
    pub fn enable_inspect_port(&self) {
        let _ = self.cmd_tx.send(Cmd::EnableInspectPort);
    }

    /// Returns the child process id, if known.
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Creates an in-memory host handle and fake peer for tests (never spawns Node).
    pub fn fake() -> (HostHandle, async_channel::Receiver<HostEvent>, FakeHost) {
        let (event_tx, event_rx) = async_channel::unbounded();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let handle = HostHandle {
            cmd_tx,
            next_req: Arc::new(AtomicU32::new(1)),
            pid: Some(0),
        };
        (handle, event_rx, FakeHost { event_tx, cmd_rx })
    }
}

/// Reply channel for a [`FakeHostCmd::Call`].
pub struct FakeReplyTx(oneshot::Sender<Result<Reply, RpcError>>);

impl FakeReplyTx {
    pub fn send(self, res: Result<Reply, RpcError>) {
        let _ = self.0.send(res);
    }
}

/// Command sent from the workbench to a [`FakeHost`].
pub enum FakeHostCmd {
    Call {
        req: u32,
        actor: String,
        method: String,
        args: Vec<Value>,
        cancellable: bool,
        reply: FakeReplyTx,
    },
    Cancel(u32),
    Reply {
        req: u32,
        res: Result<Reply, String>,
    },
    Terminate,
    EnableInspectPort,
}

/// Test peer paired with [`HostHandle::fake`].
pub struct FakeHost {
    event_tx: async_channel::Sender<HostEvent>,
    cmd_rx: mpsc::UnboundedReceiver<Cmd>,
}

impl FakeHost {
    pub fn send_event(&self, ev: HostEvent) {
        let _ = self.event_tx.try_send(ev);
    }

    pub fn try_recv(&mut self) -> Option<FakeHostCmd> {
        self.cmd_rx.try_recv().ok().map(Self::map_cmd)
    }

    fn map_cmd(cmd: Cmd) -> FakeHostCmd {
        match cmd {
            Cmd::Call {
                req,
                actor,
                method,
                args,
                cancellable,
                tx,
                ..
            } => FakeHostCmd::Call {
                req,
                actor,
                method,
                args,
                cancellable,
                reply: FakeReplyTx(tx),
            },
            Cmd::Cancel(req) => FakeHostCmd::Cancel(req),
            Cmd::Reply { req, res } => FakeHostCmd::Reply { req, res },
            Cmd::Terminate => FakeHostCmd::Terminate,
            Cmd::EnableInspectPort => FakeHostCmd::EnableInspectPort,
        }
    }
}

/// Spawns the extension host runtime thread, creates the named pipe, and launches Node.
/// Returns once the pipe server and child process exist; the handshake continues in the background.
pub fn start(
    cfg: HostConfig,
) -> Result<(HostHandle, async_channel::Receiver<HostEvent>), StartError> {
    let entry = cfg.code_oss.join("out").join("bootstrap-fork.js");
    if !entry.is_file() {
        return Err(StartError::CodeOssNotFound);
    }

    let (event_tx, event_rx) = async_channel::unbounded();
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (startup_tx, startup_rx) = std::sync::mpsc::sync_channel::<Result<Option<u32>, StartError>>(1);

    std::thread::Builder::new()
        .name("edoctsur-exthost".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = startup_tx.send(Err(StartError::Io(e)));
                    return;
                }
            };

            rt.block_on(async move {
                let n = PIPE_COUNTER.fetch_add(1, Ordering::Relaxed);
                let pipe_name = format!(r"\\.\pipe\edoctsur-exthost-{}-{n}", std::process::id());
                let pipe = match ServerOptions::new()
                    .first_pipe_instance(true)
                    .create(&pipe_name)
                {
                    Ok(p) => p,
                    Err(e) => {
                        let _ = startup_tx.send(Err(StartError::Io(e)));
                        return;
                    }
                };

                let mut command = Command::new(&cfg.node);
                // Code-OSS `localProcessExtensionHost.ts:261-269`.
                match cfg.inspect_port {
                    Some(port) => {
                        command
                            .arg("--nolazy")
                            .arg(format!("--inspect=127.0.0.1:{port}"));
                    }
                    None => {
                        command.arg("--inspect-port=0");
                    }
                }
                command
                    .arg(entry)
                    .arg("--type=extensionHost")
                    .current_dir(&cfg.code_oss)
                    .env(
                        "VSCODE_ESM_ENTRYPOINT",
                        "vs/workbench/api/node/extensionHostProcess",
                    )
                    .env("VSCODE_HANDLES_UNCAUGHT_ERRORS", "true")
                    .env("VSCODE_EXTHOST_IPC_HOOK", &pipe_name)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
                #[cfg(windows)]
                command.creation_flags(CREATE_NO_WINDOW);

                let mut child = match command.spawn() {
                    Ok(c) => c,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        let _ = startup_tx.send(Err(StartError::NodeNotFound));
                        return;
                    }
                    Err(e) => {
                        let _ = startup_tx.send(Err(StartError::Io(e)));
                        return;
                    }
                };

                let pid = child.id();
                let stderr_buf = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_TAIL_LIMIT)));
                if let Some(stdout) = child.stdout.take() {
                    tokio::spawn(drain_discard(stdout));
                }
                let inspect_event_tx = event_tx.clone();
                if let Some(port) = cfg.inspect_port {
                    let _ = inspect_event_tx.try_send(HostEvent::InspectPort(InspectInfo {
                        host: "127.0.0.1".to_owned(),
                        port,
                        devtools_url: None,
                    }));
                }
                let stderr_task = child.stderr.take().map(|stderr| {
                    tokio::spawn(capture_tail(stderr, stderr_buf.clone(), inspect_event_tx))
                });

                let _ = startup_tx.send(Ok(pid));

                run_host(pipe, child, cfg, cmd_rx, event_tx, stderr_buf, stderr_task)
                    .await;
            });
        })
        .map_err(StartError::Io)?;

    let pid = startup_rx
        .recv()
        .map_err(|_| StartError::Io(std::io::Error::other("runtime thread exited during startup")))??;

    let handle = HostHandle {
        cmd_tx,
        next_req: Arc::new(AtomicU32::new(1)),
        pid,
    };
    Ok((handle, event_rx))
}

/// Opens the inspector of a running Node with its undocumented `process._debugProcess(pid)`, as Code-OSS
/// does (`utilityProcess.ts` `enableInspectPort`); a short-lived `node` makes the call for us.
fn debug_process(node: &Path, pid: u32) {
    let mut command = Command::new(node);
    command
        .args(["-e", "process._debugProcess(+process.argv[1])", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    // A failure shows up as no inspector URL, which the caller times out on.
    let _ = command.spawn();
}

async fn drain_discard(mut r: impl AsyncRead + Unpin) {
    let mut buf = [0u8; 4096];
    while let Ok(n) = r.read(&mut buf).await {
        if n == 0 {
            break;
        }
    }
}

async fn capture_tail(
    mut r: impl AsyncRead + Unpin,
    tail: Arc<Mutex<VecDeque<u8>>>,
    event_tx: async_channel::Sender<HostEvent>,
) {
    let mut buf = [0u8; 4096];
    let mut line_buf = String::new();
    let mut reported_inspect = false;
    while let Ok(n) = r.read(&mut buf).await {
        if n == 0 {
            break;
        }
        let slice = &buf[..n];
        if !reported_inspect {
            line_buf.push_str(&String::from_utf8_lossy(slice));
            if let Some(info) = parse_inspector_url(&line_buf) {
                reported_inspect = true;
                let _ = event_tx.send(HostEvent::InspectPort(info)).await;
                line_buf.clear();
            } else if line_buf.len() > 8192 {
                let keep = line_buf.floor_char_boundary(line_buf.len() - 2048);
                line_buf.drain(..keep);
            }
        }
        let mut guard = tail.lock().unwrap();
        if slice.len() >= STDERR_TAIL_LIMIT {
            guard.clear();
            guard.extend(&slice[slice.len() - STDERR_TAIL_LIMIT..]);
        } else {
            let overflow = (guard.len() + slice.len()).saturating_sub(STDERR_TAIL_LIMIT);
            if overflow > 0 {
                guard.drain(..overflow);
            }
            guard.extend(slice);
        }
    }
}

async fn finish_stderr(
    stderr_task: Option<tokio::task::JoinHandle<()>>,
    stderr_buf: &Mutex<VecDeque<u8>>,
) -> String {
    if let Some(task) = stderr_task {
        let _ = tokio::time::timeout(STDERR_DRAIN_TIMEOUT, task).await;
    }
    let guard = stderr_buf.lock().unwrap();
    let mut bytes: Vec<u8> = guard.iter().copied().collect();
    // If ring truncation split a leading UTF-8 codepoint, drop its continuation bytes.
    let skip = bytes
        .iter()
        .take_while(|&&b| (b & 0xC0) == 0x80)
        .count();
    if skip > 0 {
        bytes.drain(..skip);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

struct Conn {
    pipe: NamedPipeServer,
    decoder: FrameDecoder,
    queue: VecDeque<Frame>,
    next_out_id: u32,
    last_in_id: u32,
}

impl Conn {
    fn new(pipe: NamedPipeServer) -> Self {
        Self {
            pipe,
            decoder: FrameDecoder::new(),
            queue: VecDeque::new(),
            next_out_id: 0,
            last_in_id: 0,
        }
    }

    async fn send_regular(&mut self, data: Vec<u8>) -> std::io::Result<()> {
        self.next_out_id += 1;
        let frame = Frame {
            kind: FrameKind::Regular,
            id: self.next_out_id,
            ack: self.last_in_id,
            data,
        };
        self.pipe.write_all(&encode_frame(&frame)).await
    }

    async fn send_ack(&mut self) -> std::io::Result<()> {
        let ack = Frame {
            kind: FrameKind::Ack,
            id: 0,
            ack: self.last_in_id,
            data: Vec::new(),
        };
        self.pipe.write_all(&encode_frame(&ack)).await
    }
}

async fn run_host(
    pipe: NamedPipeServer,
    mut child: Child,
    cfg: HostConfig,
    mut cmd_rx: mpsc::UnboundedReceiver<Cmd>,
    event_tx: async_channel::Sender<HostEvent>,
    stderr_buf: Arc<Mutex<VecDeque<u8>>>,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
) {
    let mut pending_cmds: VecDeque<Cmd> = VecDeque::new();
    let mut exit_code: Option<i32> = None;

    // 1. Wait for the extension host to connect to the named pipe.
    let deadline = tokio::time::Instant::now() + HANDSHAKE_TIMEOUT;
    let connected = loop {
        tokio::select! {
            r = pipe.connect() => break r.is_ok(),
            s = child.wait() => {
                exit_code = s.ok().and_then(|st| st.code());
                break false;
            }
            cmd = cmd_rx.recv() => match cmd {
                Some(Cmd::Terminate) | None => {
                    let _ = child.start_kill();
                    break false;
                }
                Some(other) => pending_cmds.push_back(other),
            },
            _ = tokio::time::sleep_until(deadline) => {
                let _ = child.start_kill();
                break false;
            }
        }
    };

    if !connected {
        let code = match exit_code {
            Some(c) => Some(c),
            None => reap_exit(&mut child).await,
        };
        let stderr_tail = finish_stderr(stderr_task, &stderr_buf).await;
        let _ = event_tx.send(HostEvent::Exited { code, stderr_tail }).await;
        return;
    }

    let mut conn = Conn::new(pipe);
    let mut pending: HashMap<u32, oneshot::Sender<Result<Reply, RpcError>>> = HashMap::new();

    // 2. Handshake: Ready [2] -> init_data JSON -> Initialized [1].
    let handshake_ok = async {
        let ready = recv_handshake_payload(&mut conn, &mut child, &mut cmd_rx, &mut pending_cmds, &mut exit_code, deadline).await?;
        if ready != [READY] {
            return None;
        }
        let init_bytes = serde_json::to_vec(&cfg.init_data).ok()?;
        conn.send_regular(init_bytes).await.ok()?;
        let init = recv_handshake_payload(&mut conn, &mut child, &mut cmd_rx, &mut pending_cmds, &mut exit_code, deadline).await?;
        if init != [INITIALIZED] {
            return None;
        }
        Some(())
    }
    .await
    .is_some();

    if !handshake_ok {
        fail_pending_cmds(pending_cmds);
        let code = match exit_code {
            Some(c) => Some(c),
            None => reap_exit(&mut child).await,
        };
        let stderr_tail = finish_stderr(stderr_task, &stderr_buf).await;
        let _ = event_tx.send(HostEvent::Exited { code, stderr_tail }).await;
        return;
    }

    if event_tx.send(HostEvent::Ready).await.is_err() {
        let _ = conn.send_regular(vec![TERMINATE]).await;
        let _ = reap_exit(&mut child).await;
        return;
    }

    // Flush any commands queued while the handshake was running.
    let mut unack = UnresponsiveTracker::new();
    let mut alive = true;
    while let Some(cmd) = pending_cmds.pop_front() {
        if !handle_cmd(cmd, &mut conn, &mut pending, &mut unack, (&cfg.node, child.id())).await {
            alive = false;
            break;
        }
    }

    // 3. Main RPC loop.
    let mut read_buf = vec![0u8; 64 * 1024];
    while alive {
        while let Some(frame) = conn.queue.pop_front() {
            if !handle_frame(frame, &mut conn, &mut pending, &mut unack, &event_tx).await {
                alive = false;
                break;
            }
        }
        if !alive {
            break;
        }

        let unresponsive_deadline = unack.next_deadline();
        tokio::select! {
            r = conn.pipe.read(&mut read_buf) => match r {
                Ok(0) | Err(_) => break,
                Ok(n) => match conn.decoder.push(&read_buf[..n]) {
                    Ok(frames) => conn.queue.extend(frames),
                    Err(_) => {
                        let _ = child.start_kill();
                        break;
                    }
                },
            },
            cmd = cmd_rx.recv() => match cmd {
                Some(cmd) => {
                    if !handle_cmd(cmd, &mut conn, &mut pending, &mut unack, (&cfg.node, child.id())).await {
                        break;
                    }
                }
                None => {
                    let _ = conn.send_regular(vec![TERMINATE]).await;
                    break;
                }
            },
            s = child.wait() => {
                exit_code = s.ok().and_then(|st| st.code());
                break;
            }
            _ = async {
                match unresponsive_deadline {
                    Some(d) => tokio::time::sleep_until(d).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                if unack.mark_unresponsive() {
                    let _ = event_tx
                        .send(HostEvent::ResponsiveStateChanged { responsive: false })
                        .await;
                }
            }
        }
    }

    for (_, tx) in pending.drain() {
        let _ = tx.send(Err(RpcError::Closed));
    }

    let code = match exit_code {
        Some(c) => Some(c),
        None => reap_exit(&mut child).await,
    };
    let stderr_tail = finish_stderr(stderr_task, &stderr_buf).await;
    let _ = event_tx.send(HostEvent::Exited { code, stderr_tail }).await;
}

async fn recv_handshake_payload(
    conn: &mut Conn,
    child: &mut Child,
    cmd_rx: &mut mpsc::UnboundedReceiver<Cmd>,
    pending_cmds: &mut VecDeque<Cmd>,
    exit_code: &mut Option<i32>,
    deadline: tokio::time::Instant,
) -> Option<Vec<u8>> {
    let mut read_buf = vec![0u8; 64 * 1024];
    loop {
        while let Some(f) = conn.queue.pop_front() {
            match f.kind {
                FrameKind::Regular => {
                    if f.id > conn.last_in_id {
                        conn.last_in_id = f.id;
                    }
                    conn.send_ack().await.ok()?;
                    return Some(f.data);
                }
                FrameKind::Disconnect => return None,
                _ => {}
            }
        }

        tokio::select! {
            r = conn.pipe.read(&mut read_buf) => match r {
                Ok(0) | Err(_) => return None,
                Ok(n) => match conn.decoder.push(&read_buf[..n]) {
                    Ok(frames) => conn.queue.extend(frames),
                    Err(_) => {
                        let _ = child.start_kill();
                        return None;
                    }
                },
            },
            s = child.wait() => {
                *exit_code = s.ok().and_then(|st| st.code());
                return None;
            }
            cmd = cmd_rx.recv() => match cmd {
                Some(Cmd::Terminate) | None => {
                    let _ = child.start_kill();
                    return None;
                }
                Some(other) => pending_cmds.push_back(other),
            },
            _ = tokio::time::sleep_until(deadline) => {
                let _ = child.start_kill();
                return None;
            }
        }
    }
}

/// Tracks unacknowledged outgoing RPC requests (Code-OSS `rpcProtocol.ts:182-228`).
struct UnresponsiveTracker {
    unacknowledged: HashSet<u32>,
    deadline: Option<tokio::time::Instant>,
    responsive: bool,
}

impl UnresponsiveTracker {
    fn new() -> Self {
        Self {
            unacknowledged: HashSet::new(),
            deadline: None,
            responsive: true,
        }
    }

    fn on_send(&mut self, req: u32) {
        if self.unacknowledged.is_empty() {
            self.deadline = Some(tokio::time::Instant::now() + UNRESPONSIVE_TIME);
        }
        self.unacknowledged.insert(req);
    }

    fn on_cancel(&mut self, req: u32) {
        self.unacknowledged.remove(&req);
        if self.unacknowledged.is_empty() {
            self.deadline = None;
        }
    }

    /// Returns `true` if the host transitioned from unresponsive back to responsive.
    fn on_ack(&mut self, req: u32) -> bool {
        if !self.unacknowledged.remove(&req) {
            return false;
        }
        self.deadline = if self.unacknowledged.is_empty() {
            None
        } else {
            Some(tokio::time::Instant::now() + UNRESPONSIVE_TIME)
        };
        if !self.responsive {
            self.responsive = true;
            return true;
        }
        false
    }

    fn next_deadline(&self) -> Option<tokio::time::Instant> {
        self.responsive.then_some(self.deadline).flatten()
    }

    fn mark_unresponsive(&mut self) -> bool {
        if !self.unacknowledged.is_empty() && self.responsive {
            self.responsive = false;
            return true;
        }
        false
    }
}

async fn handle_cmd(
    cmd: Cmd,
    conn: &mut Conn,
    pending: &mut HashMap<u32, oneshot::Sender<Result<Reply, RpcError>>>,
    unack: &mut UnresponsiveTracker,
    (node, pid): (&Path, Option<u32>),
) -> bool {
    match cmd {
        Cmd::Call {
            req,
            rpc_id,
            method,
            args,
            cancellable,
            tx,
            ..
        } => {
            pending.insert(req, tx);
            unack.on_send(req);
            let json = serde_json::to_string(&args).unwrap_or_else(|_| "[]".to_owned());
            let payload = rpc::encode(&Message::Request {
                req,
                rpc_id,
                method,
                args: Args::Json(json),
                cancellable,
            });
            conn.send_regular(payload).await.is_ok()
        }
        Cmd::Cancel(req) => {
            pending.remove(&req);
            unack.on_cancel(req);
            let payload = rpc::encode(&Message::Cancel { req });
            conn.send_regular(payload).await.is_ok()
        }
        Cmd::Reply { req, res } => {
            let ack = rpc::encode(&Message::Acknowledged { req });
            if conn.send_regular(ack).await.is_err() {
                return false;
            }
            let reply_msg = match res {
                Ok(Reply::Empty) => Message::ReplyOkEmpty { req },
                Ok(Reply::Buffer(data)) => Message::ReplyOkBuffer { req, data },
                Ok(Reply::Json(val)) => Message::ReplyOkJson {
                    req,
                    json: val.to_string(),
                },
                Err(msg) => Message::ReplyErrError {
                    req,
                    json: json!({
                        "$isError": true,
                        "name": "Error",
                        // The host logs err.stack, not err.message; a JS stack starts with "Error: <message>".
                        "stack": format!("Error: {msg}"),
                        "message": msg,
                    })
                    .to_string(),
                },
            };
            conn.send_regular(rpc::encode(&reply_msg)).await.is_ok()
        }
        Cmd::Terminate => conn.send_regular(vec![TERMINATE]).await.is_ok(),
        Cmd::EnableInspectPort => {
            if let Some(pid) = pid {
                debug_process(node, pid);
            }
            true
        }
    }
}

async fn handle_frame(
    frame: Frame,
    conn: &mut Conn,
    pending: &mut HashMap<u32, oneshot::Sender<Result<Reply, RpcError>>>,
    unack: &mut UnresponsiveTracker,
    event_tx: &async_channel::Sender<HostEvent>,
) -> bool {
    match frame.kind {
        FrameKind::Regular => {
            if frame.id > conn.last_in_id {
                conn.last_in_id = frame.id;
            }
            if conn.send_ack().await.is_err() {
                return false;
            }
            let Ok(msg) = rpc::decode(&frame.data) else {
                return true;
            };
            match msg {
                Message::Request {
                    req,
                    rpc_id,
                    method,
                    args,
                    ..
                } => {
                    let Some(actor) = Ids::main_name(rpc_id) else {
                        let ack = rpc::encode(&Message::Acknowledged { req });
                        let err = rpc::encode(&Message::ReplyErrError {
                            req,
                            json: json!({
                                "$isError": true,
                                "name": "Error",
                                "message": format!("unknown main actor rpc_id {rpc_id}"),
                                "stack": format!("Error: unknown main actor rpc_id {rpc_id}"),
                            })
                            .to_string(),
                        });
                        return conn.send_regular(ack).await.is_ok()
                            && conn.send_regular(err).await.is_ok();
                    };
                    let (args, buffers) = flatten_args(args);
                    let _ = event_tx
                        .send(HostEvent::Request(Request {
                            req,
                            actor,
                            method,
                            args,
                            buffers,
                        }))
                        .await;
                }
                Message::Cancel { req } => {
                    let _ = event_tx.send(HostEvent::Cancel { req }).await;
                }
                Message::Acknowledged { req } => {
                    if unack.on_ack(req) {
                        let _ = event_tx
                            .send(HostEvent::ResponsiveStateChanged { responsive: true })
                            .await;
                    }
                }
                Message::ReplyOkEmpty { req } => {
                    if unack.on_ack(req) {
                        let _ = event_tx
                            .send(HostEvent::ResponsiveStateChanged { responsive: true })
                            .await;
                    }
                    if let Some(tx) = pending.remove(&req) {
                        let _ = tx.send(Ok(Reply::Empty));
                    }
                }
                Message::ReplyOkBuffer { req, data } => {
                    if unack.on_ack(req) {
                        let _ = event_tx
                            .send(HostEvent::ResponsiveStateChanged { responsive: true })
                            .await;
                    }
                    if let Some(tx) = pending.remove(&req) {
                        let _ = tx.send(Ok(Reply::Buffer(data)));
                    }
                }
                Message::ReplyOkJson { req, json } => {
                    if unack.on_ack(req) {
                        let _ = event_tx
                            .send(HostEvent::ResponsiveStateChanged { responsive: true })
                            .await;
                    }
                    if let Some(tx) = pending.remove(&req) {
                        let res = serde_json::from_str(&json)
                            .map(Reply::Json)
                            .map_err(|e| RpcError::InvalidReply(e.to_string()));
                        let _ = tx.send(res);
                    }
                }
                Message::ReplyOkJsonWithBuffers { req, json, .. } => {
                    if unack.on_ack(req) {
                        let _ = event_tx
                            .send(HostEvent::ResponsiveStateChanged { responsive: true })
                            .await;
                    }
                    if let Some(tx) = pending.remove(&req) {
                        let res = serde_json::from_str(&json)
                            .map(Reply::Json)
                            .map_err(|e| RpcError::InvalidReply(e.to_string()));
                        let _ = tx.send(res);
                    }
                }
                Message::ReplyErrError { req, json } => {
                    if unack.on_ack(req) {
                        let _ = event_tx
                            .send(HostEvent::ResponsiveStateChanged { responsive: true })
                            .await;
                    }
                    if let Some(tx) = pending.remove(&req) {
                        let _ = tx.send(Err(RpcError::Remote(extract_error_message(&json))));
                    }
                }
                Message::ReplyErrEmpty { req } => {
                    if unack.on_ack(req) {
                        let _ = event_tx
                            .send(HostEvent::ResponsiveStateChanged { responsive: true })
                            .await;
                    }
                    if let Some(tx) = pending.remove(&req) {
                        let _ = tx.send(Err(RpcError::EmptyError));
                    }
                }
            }
            true
        }
        FrameKind::Disconnect => false,
        _ => true,
    }
}

fn flatten_args(args: Args) -> (Vec<Value>, Vec<Vec<u8>>) {
    match args {
        Args::Json(s) => match serde_json::from_str::<Value>(&s) {
            Ok(Value::Array(arr)) => (arr, Vec::new()),
            Ok(v) => (vec![v], Vec::new()),
            Err(_) => (Vec::new(), Vec::new()),
        },
        Args::Mixed(items) => {
            let mut out = Vec::with_capacity(items.len());
            let mut buffers = Vec::new();
            for item in items {
                match item {
                    MixedArg::String(bytes) => {
                        let val = serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|_| {
                            Value::String(String::from_utf8_lossy(&bytes).into_owned())
                        });
                        out.push(val);
                    }
                    MixedArg::Buffer(bytes) => {
                        let idx = buffers.len();
                        buffers.push(bytes);
                        out.push(json!({ "$buffer": idx }));
                    }
                    MixedArg::SerializedObjectWithBuffers { json, buffers: bufs } => {
                        let val = serde_json::from_str::<Value>(&json).unwrap_or(Value::Null);
                        out.push(val);
                        buffers.extend(bufs);
                    }
                    MixedArg::Undefined => out.push(Value::Null),
                }
            }
            (out, buffers)
        }
    }
}

fn extract_error_message(json: &str) -> String {
    serde_json::from_str::<Value>(json)
        .ok()
        .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| json.to_owned())
}

fn fail_pending_cmds(mut cmds: VecDeque<Cmd>) {
    while let Some(cmd) = cmds.pop_front() {
        if let Cmd::Call { tx, .. } = cmd {
            let _ = tx.send(Err(RpcError::Closed));
        }
    }
}

async fn reap_exit(child: &mut Child) -> Option<i32> {
    if let Ok(Ok(status)) = tokio::time::timeout(EXIT_WAIT_TIMEOUT, child.wait()).await {
        return status.code();
    }
    let _ = child.start_kill();
    tokio::time::timeout(Duration::from_secs(1), child.wait())
        .await
        .ok()
        .and_then(|r| r.ok())
        .and_then(|s| s.code())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::init_data::{InitParams, init_data};
    use std::fs;

    fn node_available() -> bool {
        std::process::Command::new("node")
            .arg("-v")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    fn temp_code_oss(tag: &str, script: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "edoctsur-host-test-{}-{}-{tag}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("bootstrap-fork.js"), script).unwrap();
        dir
    }

    #[test]
    fn flatten_mixed_args_maps_string_buffer_and_undefined() {
        let (args, bufs) = flatten_args(Args::Mixed(vec![
            MixedArg::String(br#""hello""#.to_vec()),
            MixedArg::Buffer(vec![1, 2, 3]),
            MixedArg::Undefined,
            MixedArg::Buffer(vec![4, 5]),
        ]));
        assert_eq!(
            args,
            vec![json!("hello"), json!({"$buffer": 0}), Value::Null, json!({"$buffer": 1})]
        );
        assert_eq!(bufs, vec![vec![1, 2, 3], vec![4, 5]]);
    }

    #[test]
    fn unresponsive_tracker_transitions_on_deadline_and_ack() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let _guard = rt.enter();
        let mut tracker = UnresponsiveTracker::new();
        assert!(tracker.next_deadline().is_none());

        tracker.on_send(1);
        assert!(tracker.next_deadline().is_some());
        assert!(tracker.mark_unresponsive());
        assert!(!tracker.mark_unresponsive(), "already unresponsive");
        assert!(tracker.next_deadline().is_none(), "no deadline while unresponsive");

        assert!(tracker.on_ack(1), "ack should restore responsive state");
        assert!(tracker.next_deadline().is_none(), "no pending requests left");
    }

    #[test]
    fn missing_code_oss_returns_error() {
        let dir = std::env::temp_dir().join(format!("edoctsur-missing-{}", std::process::id()));
        let err = start(HostConfig {
            node: PathBuf::from("node"),
            code_oss: dir,
            init_data: json!({}),
            inspect_port: None,
        })
        .err()
        .expect("expected CodeOssNotFound");
        assert!(matches!(err, StartError::CodeOssNotFound));
    }

    fn recv_within(rx: &async_channel::Receiver<HostEvent>, dur: Duration) -> HostEvent {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async { tokio::time::timeout(dur, rx.recv()).await })
            .expect("timed out waiting for HostEvent")
            .expect("event channel closed")
    }

    #[test]
    fn early_exit_81_is_reported() {
        if !node_available() {
            eprintln!("skipped: no node");
            return;
        }
        let dir = temp_code_oss("exit81", "console.error('fake boom'); process.exit(81);\n");
        let (_handle, rx) = start(HostConfig {
            node: PathBuf::from("node"),
            code_oss: dir.clone(),
            init_data: json!({}),
            inspect_port: None,
        })
        .expect("start fake host");

        let ev = recv_within(&rx, Duration::from_secs(5));
        match ev {
            HostEvent::Exited { code, stderr_tail } => {
                assert_eq!(code, Some(81));
                assert!(
                    stderr_tail.contains("fake boom"),
                    "stderr_tail did not contain 'fake boom': {stderr_tail:?}"
                );
            }
            other => panic!("expected Exited, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn exit_55_after_connect_is_reported() {
        if !node_available() {
            eprintln!("skipped: no node");
            return;
        }
        let script = r#"
const net = require('net');
const s = net.createConnection(process.env.VSCODE_EXTHOST_IPC_HOOK, () => {
    console.error('fake boom');
    s.end(() => process.exit(55));
});
"#;
        let dir = temp_code_oss("exit55", script);
        let (_handle, rx) = start(HostConfig {
            node: PathBuf::from("node"),
            code_oss: dir.clone(),
            init_data: json!({}),
            inspect_port: None,
        })
        .expect("start fake host");

        let ev = recv_within(&rx, Duration::from_secs(5));
        match ev {
            HostEvent::Exited { code, stderr_tail } => {
                assert_eq!(code, Some(55));
                assert!(
                    stderr_tail.contains("fake boom"),
                    "stderr_tail did not contain 'fake boom': {stderr_tail:?}"
                );
            }
            other => panic!("expected Exited, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// The inspector stays shut until asked for: nothing on stderr, then Node's URL after `debug_process`.
    #[test]
    fn debug_process_opens_inspector() {
        if !node_available() {
            eprintln!("skipped: no node");
            return;
        }
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut child = Command::new("node")
                .args(["--inspect-port=0", "-e", "console.error('up'); setInterval(() => {}, 1000)"])
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let mut stderr = child.stderr.take().unwrap();
            let mut seen = String::new();
            let mut buf = [0u8; 1024];
            while !seen.contains("up") {
                let n = stderr.read(&mut buf).await.unwrap();
                assert!(n > 0, "node exited: {seen}");
                seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            assert!(!seen.contains("ws://"), "inspector open at startup: {seen}");

            debug_process(Path::new("node"), child.id().unwrap());
            let info = tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let n = stderr.read(&mut buf).await.unwrap();
                    assert!(n > 0, "node exited: {seen}");
                    seen.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if let Some(info) = parse_inspector_url(&seen) {
                        break info;
                    }
                }
            })
            .await
            .expect("no inspector URL after debug_process");
            assert_eq!(info.host, "127.0.0.1");
            assert_ne!(info.port, 0);

            // The profiler's own client against a real Node, not only the fake inspector.
            tokio::time::timeout(Duration::from_secs(20), async {
                let session = crate::profiler::InspectorSession::start(&info.host, info.port, true)
                    .await
                    .expect("attach");
                tokio::time::sleep(Duration::from_millis(100)).await;
                let profile = session.stop().await.expect("profile");
                assert!(!profile.samples.is_empty());
            })
            .await
            .expect("the profiler client hung on a real inspector");
        });
    }

    #[test]
    #[ignore]
    fn real_host_reaches_ready() {
        let code_oss = PathBuf::from(
            std::env::var("EDOCTSUR_CODE_OSS")
                .expect("EDOCTSUR_CODE_OSS must be set for ignored test"),
        );
        let root = std::env::temp_dir().join(format!(
            "edoctsur-real-host-test-{}",
            std::process::id()
        ));
        let global_storage = root.join("globalStorage");
        let logs = root.join("logs");
        fs::create_dir_all(&global_storage).unwrap();
        fs::create_dir_all(&logs).unwrap();

        let data = init_data(&InitParams {
            extensions: Vec::new(),
            workspace: None,
            global_storage,
            workspace_storage: None,
            logs,
            parent_pid: std::process::id(),
        });

        let (handle, rx) = start(HostConfig {
            node: PathBuf::from("node"),
            code_oss,
            init_data: data,
            inspect_port: None,
        })
        .expect("start real extension host");

        let ev = recv_within(&rx, Duration::from_secs(10));
        assert!(
            matches!(ev, HostEvent::Ready),
            "expected HostEvent::Ready, got {ev:?}"
        );

        handle.enable_inspect_port();
        let info = loop {
            if let HostEvent::InspectPort(info) = recv_within(&rx, Duration::from_secs(10)) {
                break info;
            }
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let session = crate::profiler::InspectorSession::start(&info.host, info.port, true)
                .await
                .expect("attach to the real host");
            tokio::time::sleep(Duration::from_millis(100)).await;
            let profile = session.stop().await.expect("profile the real host");
            assert!(!profile.samples.is_empty());
        });

        handle.terminate();
        let _ = fs::remove_dir_all(&root);
    }
}
