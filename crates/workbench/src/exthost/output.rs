//! Output channels for the Output panel and `MainThreadOutputService`.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

use edoctsur_exthost::host::{Reply, Request};
use edoctsur_exthost::uri::uri_path;
use gpui::{App, Context, Entity};
use serde_json::{Value, json};

use crate::app::Workbench;
use crate::exthost::ExtHostGlobal;
use crate::exthost::router::Routed;
use crate::lsp::output::MAX_OUTPUT_LINES;

pub const EXTENSION_HOST_CHANNEL: &str = "Extension Host";

pub type ChannelId = String;

#[derive(Debug, Clone)]
pub enum ChannelSource {
    Memory,
    LogFile { path: PathBuf, read_to: u64 },
}

struct Channel {
    id: ChannelId,
    name: String,
    source: ChannelSource,
    lines: Vec<String>,
}

pub struct OutputChannelsGlobal(pub Entity<OutputChannels>);
impl gpui::Global for OutputChannelsGlobal {}

pub struct OutputChannels {
    channels: Vec<Channel>,
    active: ChannelId,
    rev: u64,
    lsp_synced_len: usize,
    ext_id_pool: HashMap<String, usize>,
}

impl Default for OutputChannels {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputChannels {
    pub fn new() -> Self {
        let mut this = Self {
            channels: Vec::new(),
            active: EXTENSION_HOST_CHANNEL.to_owned(),
            rev: 0,
            lsp_synced_len: 0,
            ext_id_pool: HashMap::new(),
        };
        this.channels.push(Channel {
            id: EXTENSION_HOST_CHANNEL.to_owned(),
            name: EXTENSION_HOST_CHANNEL.to_owned(),
            source: ChannelSource::Memory,
            lines: Vec::new(),
        });
        this
    }

    pub fn add(&mut self, name: impl Into<String>, source: ChannelSource) -> ChannelId {
        let name = name.into();
        let id = if self.channels.iter().any(|c| c.id == name) {
            let mut n = 2usize;
            loop {
                let candidate = format!("{name}#{n}");
                if !self.channels.iter().any(|c| c.id == candidate) {
                    break candidate;
                }
                n += 1;
            }
        } else {
            name.clone()
        };
        self.add_with_id(id, name, source)
    }

    pub fn add_with_id(
        &mut self,
        id: ChannelId,
        name: impl Into<String>,
        source: ChannelSource,
    ) -> ChannelId {
        let name = name.into();
        if let Some(existing) = self.channels.iter_mut().find(|c| c.id == id) {
            existing.name = name;
            existing.source = source;
        } else {
            self.channels.push(Channel {
                id: id.clone(),
                name,
                source,
                lines: Vec::new(),
            });
        }
        self.rev += 1;
        id
    }

    pub fn append(&mut self, id: &str, text: &str) {
        let Some(ch) = self.channels.iter_mut().find(|c| c.id == id) else {
            return;
        };
        push_lines(&mut ch.lines, text);
        self.rev += 1;
    }

    pub fn clear(&mut self, id: &str) {
        let Some(ch) = self.channels.iter_mut().find(|c| c.id == id) else {
            return;
        };
        ch.lines.clear();
        self.rev += 1;
    }

    pub fn reveal(&mut self, id: &str) {
        if self.channels.iter().any(|c| c.id == id) {
            self.active = id.to_owned();
            self.rev += 1;
        }
    }

    pub fn remove(&mut self, id: &str) {
        if id == EXTENSION_HOST_CHANNEL {
            return;
        }
        let before = self.channels.len();
        self.channels.retain(|c| c.id != id);
        if self.channels.len() != before {
            if self.active == id {
                self.active = EXTENSION_HOST_CHANNEL.to_owned();
            }
            self.rev += 1;
        }
    }

    pub fn lines(&self, id: &str) -> &[String] {
        self.channels
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.lines.as_slice())
            .unwrap_or(&[])
    }

    pub fn active_id(&self) -> &str {
        &self.active
    }

    pub fn active_name(&self) -> &str {
        self.channels
            .iter()
            .find(|c| c.id == self.active)
            .map(|c| c.name.as_str())
            .unwrap_or(EXTENSION_HOST_CHANNEL)
    }

    pub fn set_active(&mut self, id: &str) {
        if self.channels.iter().any(|c| c.id == id) && self.active != id {
            self.active = id.to_owned();
            self.rev += 1;
        }
    }

    pub fn channels(&self) -> Vec<(ChannelId, String)> {
        self.channels
            .iter()
            .map(|c| (c.id.clone(), c.name.clone()))
            .collect()
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// Mirrors new lines from the LSP `OutputLog` into one channel per server id.
    pub fn sync_lsp(&mut self, lsp_lines: &[(String, String)]) {
        if lsp_lines.len() < self.lsp_synced_len {
            self.lsp_synced_len = 0;
        }
        if self.lsp_synced_len == lsp_lines.len() {
            return;
        }
        for (server_id, text) in &lsp_lines[self.lsp_synced_len..] {
            if !self.channels.iter().any(|c| c.id == *server_id) {
                self.channels.push(Channel {
                    id: server_id.clone(),
                    name: server_id.clone(),
                    source: ChannelSource::Memory,
                    lines: Vec::new(),
                });
            }
            if let Some(ch) = self.channels.iter_mut().find(|c| c.id == *server_id) {
                push_lines(&mut ch.lines, text);
            }
        }
        self.lsp_synced_len = lsp_lines.len();
        self.rev += 1;
    }

    fn next_ext_channel_id(&mut self, extension_id: &str, label: &str) -> ChannelId {
        let counter = self.ext_id_pool.entry(extension_id.to_owned()).or_insert(0);
        *counter += 1;
        format!("extension-output-{extension_id}-#{counter}-{label}")
    }

    fn update_log_file(&mut self, id: &str, mode: u64, till: Option<u64>) {
        let Some(ch) = self.channels.iter_mut().find(|c| c.id == id) else {
            return;
        };
        let ChannelSource::LogFile { path, read_to } = &mut ch.source else {
            if mode == 3 {
                ch.lines.clear();
                self.rev += 1;
            }
            return;
        };

        match mode {
            // OutputChannelUpdateMode.Clear = 3
            3 => {
                ch.lines.clear();
                *read_to = till.unwrap_or_else(|| {
                    std::fs::metadata(&*path).map(|m| m.len()).unwrap_or(*read_to)
                });
                self.rev += 1;
            }
            // OutputChannelUpdateMode.Replace = 2
            2 => {
                ch.lines.clear();
                *read_to = 0;
                if let Some((text, new_pos)) = read_file_slice(path, 0, till) {
                    push_lines(&mut ch.lines, &text);
                    *read_to = new_pos;
                }
                self.rev += 1;
            }
            // OutputChannelUpdateMode.Append = 1 (default)
            _ => {
                if let Some((text, new_pos)) = read_file_slice(path, *read_to, till) {
                    if !text.is_empty() {
                        push_lines(&mut ch.lines, &text);
                    }
                    *read_to = new_pos;
                    self.rev += 1;
                }
            }
        }
    }
}

fn push_lines(dest: &mut Vec<String>, text: &str) {
    if text.contains('\n') {
        for line in text.split('\n') {
            let clean = line.strip_suffix('\r').unwrap_or(line);
            // Avoid pushing a trailing empty line from a terminating '\n'.
            if clean.is_empty() && text.ends_with('\n') {
                continue;
            }
            dest.push(clean.to_owned());
        }
    } else {
        dest.push(text.strip_suffix('\r').unwrap_or(text).to_owned());
    }
    if dest.len() > MAX_OUTPUT_LINES {
        let excess = dest.len() - MAX_OUTPUT_LINES;
        dest.drain(..excess);
    }
}

fn read_file_slice(path: &PathBuf, from: u64, till: Option<u64>) -> Option<(String, u64)> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = from.min(len);
    let end = till.map(|t| t.min(len)).unwrap_or(len);
    if end <= start {
        return Some((String::new(), end));
    }
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = vec![0u8; (end - start) as usize];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    Some((String::from_utf8_lossy(&buf).into_owned(), start + n as u64))
}

/// Appends a line (or lines) to the built-in "Extension Host" channel.
pub fn append_exthost(cx: &mut App, text: &str) {
    if let Some(g) = cx.try_global::<OutputChannelsGlobal>() {
        let entity = g.0.clone();
        entity.update(cx, |channels, cx| {
            channels.append(EXTENSION_HOST_CHANNEL, text);
            cx.notify();
        });
    }
}

/// Notifies `ExtHostOutputService.$setVisibleChannel` when the visible Output channel changes.
pub fn notify_visible_channel(channel_id: Option<&str>, cx: &mut App) {
    if let Some(g) = cx.try_global::<ExtHostGlobal>() {
        let svc = g.0.clone();
        let arg = channel_id.map_or(Value::Null, |id| json!(id));
        svc.update(cx, |s, cx| {
            s.call_detached("ExtHostOutputService", "$setVisibleChannel", vec![arg], cx);
        });
    }
}

/// Handles `MainThreadOutputService.*` requests.
pub fn handle(req: &Request, wb: &mut Workbench, cx: &mut Context<Workbench>) -> Routed {
    match req.method.as_str() {
        "$register" => {
            let label = req
                .args
                .first()
                .and_then(Value::as_str)
                .unwrap_or("Extension")
                .to_owned();
            let path = req.args.get(1).and_then(uri_path);
            let ext_id = req
                .args
                .get(3)
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned();
            let source = match path {
                Some(p) => ChannelSource::LogFile {
                    path: p,
                    read_to: 0,
                },
                None => ChannelSource::Memory,
            };
            let id = if let Some(g) = cx.try_global::<OutputChannelsGlobal>() {
                let entity = g.0.clone();
                entity.update(cx, |channels, cx| {
                    let id = channels.next_ext_channel_id(&ext_id, &label);
                    channels.add_with_id(id.clone(), label, source);
                    cx.notify();
                    id
                })
            } else {
                format!("extension-output-{ext_id}-#1-{label}")
            };
            Routed::Now(Ok(Reply::Json(Value::String(id))))
        }
        "$update" => {
            let id = req.args.first().and_then(Value::as_str).unwrap_or("");
            let mode = req.args.get(1).and_then(Value::as_u64).unwrap_or(1);
            let till = req.args.get(2).and_then(Value::as_u64);
            if let Some(g) = cx.try_global::<OutputChannelsGlobal>() {
                let entity = g.0.clone();
                entity.update(cx, |channels, cx| {
                    channels.update_log_file(id, mode, till);
                    cx.notify();
                });
            }
            Routed::Now(Ok(Reply::Empty))
        }
        "$reveal" => {
            let id = req.args.first().and_then(Value::as_str).unwrap_or("").to_owned();
            if let Some(g) = cx.try_global::<OutputChannelsGlobal>() {
                let entity = g.0.clone();
                entity.update(cx, |channels, cx| {
                    channels.reveal(&id);
                    cx.notify();
                });
            }
            wb.layout.panel_visible = true;
            wb.panel_tab = 1;
            cx.notify();
            notify_visible_channel(Some(&id), cx);
            Routed::Now(Ok(Reply::Empty))
        }
        "$close" => {
            let id = req.args.first().and_then(Value::as_str).unwrap_or("");
            let is_active = cx
                .try_global::<OutputChannelsGlobal>()
                .is_some_and(|g| g.0.read(cx).active_id() == id);
            if wb.layout.panel_visible && wb.panel_tab == 1 && is_active {
                wb.layout.panel_visible = false;
                cx.notify();
                notify_visible_channel(None, cx);
            }
            Routed::Now(Ok(Reply::Empty))
        }
        "$dispose" => {
            let id = req.args.first().and_then(Value::as_str).unwrap_or("").to_owned();
            if let Some(g) = cx.try_global::<OutputChannelsGlobal>() {
                let entity = g.0.clone();
                entity.update(cx, |channels, cx| {
                    channels.remove(&id);
                    cx.notify();
                });
            }
            Routed::Now(Ok(Reply::Empty))
        }
        _ => {
            let msg = format!("not implemented: {}.{}", req.actor, req.method);
            append_exthost(cx, &msg);
            Routed::Now(Err(msg))
        }
    }
}
