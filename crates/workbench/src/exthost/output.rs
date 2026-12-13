//! Output channels for the Output panel and `MainThreadOutputService`.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use edoctsur_exthost::host::{Reply, Request};
use edoctsur_exthost::uri::uri_path;
use gpui::{App, Context, Entity};
use serde_json::{Value, json};

use crate::app::Workbench;
use crate::exthost::ExtHostGlobal;
use crate::exthost::router::Routed;
use crate::when::{ContextKeys, Expr};

pub const EXTENSION_HOST_CHANNEL: &str = "Extension Host";
/// Code-OSS `LogLevel.Info`.
pub const LOG_LEVEL_INFO: u64 = 3;
/// The extension host's own logger, which backs the built-in channel.
const EXTHOST_LOGGER_ID: &str = "exthost";
const LEVEL_NAMES: [&str; 6] = ["off", "trace", "debug", "info", "warning", "error"];

pub type ChannelId = String;

#[derive(Debug, Clone)]
pub enum ChannelSource {
    Memory,
    LogFile { path: PathBuf, read_to: u64 },
}

/// Where a channel is listed (Code-OSS `output.contribution.ts` switch output menu), in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChannelGroup {
    Extension,
    Core,
    User,
}

/// Code-OSS `ILoggerResource`.
#[derive(Debug, Clone)]
pub struct Logger {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub hidden: bool,
    pub when: Option<String>,
    pub donot_use_formatters: bool,
    pub extension_id: Option<String>,
    /// Id and name of the compound channel this logger is one source of.
    pub group: Option<(String, String)>,
    pub level: u64,
}

/// A file a channel tails.
#[derive(Debug, Clone)]
pub struct FileSource {
    pub path: PathBuf,
    /// Prefixed to each entry of a compound channel.
    pub name: String,
    read_to: u64,
}

impl FileSource {
    pub fn new(path: PathBuf, name: impl Into<String>) -> Self {
        Self { path, name: name.into(), read_to: 0 }
    }
}

struct Channel {
    id: ChannelId,
    name: String,
    group: ChannelGroup,
    log: bool,
    /// Merges its sources' entries by timestamp.
    compound: bool,
    files: Vec<FileSource>,
    lines: Vec<String>,
    /// The last line has no newline yet.
    open: bool,
}

impl Channel {
    fn new(id: impl Into<String>, name: impl Into<String>, group: ChannelGroup) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            group,
            log: false,
            compound: false,
            files: Vec::new(),
            lines: Vec::new(),
            open: false,
        }
    }

    /// Adds whole lines written by the workbench itself.
    fn append(&mut self, text: &str) {
        self.open = false;
        if text.is_empty() {
            self.lines.push(String::new());
        }
        push_stream(&mut self.lines, &mut self.open, text);
        self.open = false;
    }

    /// Reads what the files gained; a shorter file was truncated or rotated.
    fn poll(&mut self) -> bool {
        let mut changed = false;
        let compound = self.compound;
        let mut merged: Vec<(String, String)> = Vec::new();
        for file in &mut self.files {
            let Ok(len) = std::fs::metadata(&file.path).map(|m| m.len()) else {
                continue;
            };
            if len < file.read_to {
                file.read_to = 0;
                if !compound {
                    self.lines.clear();
                    self.open = false;
                }
                changed = true;
            }
            // A compound takes whole lines, so its files never interleave mid-line.
            let Some((text, consumed)) = read_from(&file.path, file.read_to, compound) else {
                continue;
            };
            if compound {
                entries(&text, &file.name, &mut merged);
            } else {
                push_stream(&mut self.lines, &mut self.open, &text);
            }
            changed |= consumed > 0;
            file.read_to += consumed;
        }
        merged.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, entry) in merged {
            self.append(&entry);
        }
        changed
    }
}

pub struct OutputChannelsGlobal(pub Entity<OutputChannels>);
impl gpui::Global for OutputChannelsGlobal {}

pub struct OutputChannels {
    channels: Vec<Channel>,
    loggers: Vec<Logger>,
    last_context: ContextKeys,
    active: ChannelId,
    rev: u64,
    registrations: u64,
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
        Self {
            channels: vec![Channel::new(EXTENSION_HOST_CHANNEL, EXTENSION_HOST_CHANNEL, ChannelGroup::Core)],
            loggers: Vec::new(),
            last_context: ContextKeys::new(),
            active: EXTENSION_HOST_CHANNEL.to_owned(),
            rev: 0,
            registrations: 0,
            lsp_synced_len: 0,
            ext_id_pool: HashMap::new(),
        }
    }

    fn channel(&self, id: &str) -> Option<&Channel> {
        self.channels.iter().find(|c| c.id == id)
    }

    fn channel_mut(&mut self, id: &str) -> Option<&mut Channel> {
        self.channels.iter_mut().find(|c| c.id == id)
    }

    fn free_id(&self, name: &str) -> ChannelId {
        let mut id = name.to_owned();
        let mut n = 1;
        while self.channel(&id).is_some() {
            n += 1;
            id = format!("{name}#{n}");
        }
        id
    }

    pub fn add(&mut self, name: impl Into<String>, source: ChannelSource) -> ChannelId {
        let name = name.into();
        let id = self.free_id(&name);
        self.add_with_id(id, name, source)
    }

    pub fn add_with_id(&mut self, id: ChannelId, name: impl Into<String>, source: ChannelSource) -> ChannelId {
        let mut channel = Channel::new(id.clone(), name, ChannelGroup::Core);
        if let ChannelSource::LogFile { path, read_to } = source {
            channel.files.push(FileSource { read_to, ..FileSource::new(path, "") });
        }
        self.insert(channel);
        id
    }

    /// An extension's plain output channel (`MainThreadOutputService.$register`).
    fn add_extension_channel(&mut self, extension_id: &str, label: &str, path: Option<PathBuf>) -> ChannelId {
        let counter = self.ext_id_pool.entry(extension_id.to_owned()).or_insert(0);
        *counter += 1;
        let id = format!("extension-output-{extension_id}-#{counter}-{label}");
        let mut channel = Channel::new(id.clone(), label, ChannelGroup::Extension);
        channel.files.extend(path.map(|p| FileSource::new(p, "")));
        self.insert(channel);
        id
    }

    /// A channel the user made: an imported log, or a compound of others.
    pub fn add_user_channel(&mut self, name: &str, files: Vec<FileSource>, log: bool) -> ChannelId {
        let id = self.free_id(name);
        let mut channel = Channel::new(id.clone(), name, ChannelGroup::User);
        channel.log = log;
        channel.compound = files.len() > 1;
        channel.files = files;
        self.insert(channel);
        id
    }

    /// Like the Code-OSS registry, a taken id keeps its channel.
    fn insert(&mut self, channel: Channel) {
        if self.channel(&channel.id).is_none() {
            self.channels.push(channel);
            self.rev += 1;
        }
    }

    pub fn register_logger(&mut self, logger: Logger) {
        self.registrations += 1;
        if let Some(existing) = self.loggers.iter_mut().find(|l| l.path == logger.path) {
            let changed_when = existing.when != logger.when;
            existing.when = logger.when.clone();
            existing.donot_use_formatters |= logger.donot_use_formatters;
            let hidden = existing.hidden;
            if hidden != logger.hidden {
                self.set_visibility(&logger.path, !logger.hidden);
            } else if changed_when {
                let ctx = self.last_context.clone();
                self.sync_when(&ctx);
            }
            return;
        }
        if !logger.hidden && when_matches(logger.when.as_deref(), &self.last_context) {
            self.add_logger_channel(&logger);
        }
        self.loggers.push(logger);
    }

    /// Evaluates every logger's `when` clause against `ctx`, adding or removing its channel
    /// (Code-OSS `logs.contribution.ts` `onDidChangeContext`).
    pub fn sync_when(&mut self, ctx: &ContextKeys) -> bool {
        let before = self.rev;
        self.last_context = ctx.clone();
        let loggers: Vec<Logger> = self.loggers.iter().filter(|l| l.when.is_some()).cloned().collect();
        for logger in loggers {
            if !logger.hidden && when_matches(logger.when.as_deref(), ctx) {
                self.add_logger_channel(&logger);
            } else {
                self.remove_logger_channel(&logger);
            }
        }
        self.rev != before
    }

    pub fn deregister_logger(&mut self, path: &Path) {
        if let Some(i) = self.loggers.iter().position(|l| l.path == path) {
            let logger = self.loggers.remove(i);
            self.remove_logger_channel(&logger);
        }
    }

    pub fn set_visibility(&mut self, path: &Path, visible: bool) {
        let Some(logger) = self.loggers.iter_mut().find(|l| l.path == path) else {
            return;
        };
        if logger.hidden != visible {
            return;
        }
        logger.hidden = !visible;
        let logger = logger.clone();
        if visible && when_matches(logger.when.as_deref(), &self.last_context) {
            self.add_logger_channel(&logger);
        } else {
            self.remove_logger_channel(&logger);
        }
    }

    fn add_logger_channel(&mut self, logger: &Logger) {
        let source = FileSource::new(logger.path.clone(), logger.name.clone());
        if logger.id == EXTHOST_LOGGER_ID {
            if let Some(ch) = self.channel_mut(EXTENSION_HOST_CHANNEL) {
                ch.log = true;
                ch.files = vec![source];
                self.rev += 1;
            }
            return;
        }
        let group = if logger.extension_id.is_some() { ChannelGroup::Extension } else { ChannelGroup::Core };
        if let Some((id, name)) = &logger.group {
            if let Some(ch) = self.channel_mut(id) {
                if !ch.files.iter().any(|f| f.path == source.path) {
                    ch.files.push(source);
                    self.rev += 1;
                }
                return;
            }
            let mut channel = Channel::new(id.clone(), name.clone(), group);
            (channel.log, channel.compound, channel.files) = (true, true, vec![source]);
            return self.insert(channel);
        }
        let mut channel = Channel::new(logger.id.clone(), logger.name.clone(), group);
        (channel.log, channel.files) = (true, vec![source]);
        self.insert(channel);
    }

    fn remove_logger_channel(&mut self, logger: &Logger) {
        if logger.id == EXTHOST_LOGGER_ID {
            if let Some(ch) = self.channel_mut(EXTENSION_HOST_CHANNEL)
                && (ch.log || !ch.files.is_empty())
            {
                (ch.log, ch.files) = (false, Vec::new());
                self.rev += 1;
            }
        } else if let Some((id, _)) = &logger.group {
            if let Some(ch) = self.channel_mut(id) {
                let before = ch.files.len();
                ch.files.retain(|f| f.path != logger.path);
                if ch.files.len() != before {
                    self.rev += 1;
                }
            }
        } else {
            self.remove(&logger.id);
        }
    }

    /// `MainThreadLogger.$log`: formats entries like Code-OSS `FileLogger`, appends them to the
    /// logger's file, and polls its channel. Returns true when `path` is a known logger's file.
    pub fn log(&mut self, path: &Path, messages: &[(u64, &str)]) -> bool {
        let Some(logger) = self.loggers.iter().find(|l| l.path == path) else {
            return false;
        };
        let id = match &logger.group {
            _ if logger.id == EXTHOST_LOGGER_ID => EXTENSION_HOST_CHANNEL.to_owned(),
            Some((group, _)) => group.clone(),
            None => logger.id.clone(),
        };
        let raw = logger.donot_use_formatters;
        let mut formatted = String::new();
        for &(level, message) in messages {
            if raw {
                formatted.push_str(message);
            } else {
                let level_name = LEVEL_NAMES.get(level as usize).copied().unwrap_or("info");
                let ts = format_local_timestamp();
                formatted.push_str(&format!("{ts} [{level_name}] {message}\n"));
            }
        }
        if formatted.is_empty() {
            return true;
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let wrote = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut f| f.write_all(formatted.as_bytes()))
            .is_ok();
        if wrote {
            self.poll(&id);
        } else {
            self.append(&id, formatted.trim_end_matches('\n'));
        }
        true
    }

    /// The logger behind a log channel, for Set Log Level.
    pub fn logger_of(&self, id: &str) -> Option<&Logger> {
        let path = &self.channel(id).filter(|c| c.log && !c.compound)?.files.first()?.path;
        self.loggers.iter().find(|l| l.path == *path)
    }

    pub fn set_level(&mut self, path: &Path, level: u64) {
        if let Some(logger) = self.loggers.iter_mut().find(|l| l.path == path) {
            logger.level = level;
        }
    }

    pub fn append(&mut self, id: &str, text: &str) {
        let Some(ch) = self.channel_mut(id) else {
            return;
        };
        ch.append(text);
        self.rev += 1;
    }

    /// Drops the shown text; files are read on from where they were.
    pub fn clear(&mut self, id: &str) {
        let Some(ch) = self.channel_mut(id) else {
            return;
        };
        ch.lines.clear();
        ch.open = false;
        self.rev += 1;
    }

    /// Reads what channel `id`'s files gained.
    pub fn poll(&mut self, id: &str) -> bool {
        let changed = self.channel_mut(id).is_some_and(Channel::poll);
        if changed {
            self.rev += 1;
        }
        changed
    }

    pub fn reveal(&mut self, id: &str) {
        if self.channel(id).is_some() {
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
                self.active = self.channels().into_iter().next().map_or_else(|| EXTENSION_HOST_CHANNEL.to_owned(), |c| c.0);
            }
            self.rev += 1;
        }
    }

    pub fn lines(&self, id: &str) -> &[String] {
        self.channel(id).map_or(&[], |c| c.lines.as_slice())
    }

    pub fn active_id(&self) -> &str {
        &self.active
    }

    pub fn active_name(&self) -> &str {
        self.channel(&self.active).map_or(EXTENSION_HOST_CHANNEL, |c| c.name.as_str())
    }

    pub fn set_active(&mut self, id: &str) {
        if self.channel(id).is_some() && self.active != id {
            self.active = id.to_owned();
            self.rev += 1;
        }
    }

    fn sorted(&self) -> Vec<&Channel> {
        let mut sorted: Vec<&Channel> = self.channels.iter().collect();
        sorted.sort_by_cached_key(|c| (c.group, c.name.to_lowercase()));
        sorted
    }

    /// Id and label of every channel, in listing order.
    pub fn channels(&self) -> Vec<(ChannelId, String)> {
        self.sorted().into_iter().map(|c| (c.id.clone(), c.name.clone())).collect()
    }

    pub fn group(&self, id: &str) -> Option<ChannelGroup> {
        self.channel(id).map(|c| c.group)
    }

    pub fn is_log(&self, id: &str) -> bool {
        self.channel(id).is_some_and(|c| c.log)
    }

    /// The files behind a channel, named for a compound.
    pub fn files(&self, id: &str) -> &[FileSource] {
        self.channel(id).map_or(&[], |c| c.files.as_slice())
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// Grows with each logger registration, which a restarted extension host repeats.
    pub fn registrations(&self) -> u64 {
        self.registrations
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
            self.insert(Channel::new(server_id.clone(), server_id.clone(), ChannelGroup::Core));
            if let Some(ch) = self.channel_mut(server_id) {
                ch.append(text);
            }
        }
        self.lsp_synced_len = lsp_lines.len();
        self.rev += 1;
    }

    /// `MainThreadOutputService.$update`: Append = 1, Replace = 2, Clear = 3.
    fn update_log_file(&mut self, id: &str, mode: u64, till: Option<u64>) {
        let Some(ch) = self.channel_mut(id) else {
            return;
        };
        if mode != 1 {
            // Code-OSS drops a Clear or Replace without `till`.
            let Some(till) = till else {
                return;
            };
            ch.lines.clear();
            ch.open = false;
            if let Some(file) = ch.files.first_mut() {
                file.read_to = till;
            }
            self.rev += 1;
            if mode == 3 {
                return;
            }
        }
        self.poll(id);
    }
}

/// Appends a chunk of a stream: its first part continues an open last line.
fn push_stream(lines: &mut Vec<String>, open: &mut bool, text: &str) {
    for part in text.split_inclusive('\n') {
        let done = part.ends_with('\n');
        let body = part.strip_suffix('\n').unwrap_or(part);
        match lines.last_mut() {
            Some(last) if *open => last.push_str(body),
            _ => lines.push(body.to_owned()),
        }
        if done && let Some(last) = lines.last_mut() && last.ends_with('\r') {
            last.pop();
        }
        *open = !done;
    }
}

fn when_matches(when: Option<&str>, ctx: &ContextKeys) -> bool {
    when.is_none_or(|expr| Expr::parse(expr).map_or(true, |e| e.eval(ctx)))
}

/// Local timestamp matching Code-OSS `fileLog.ts` `getCurrentTimestamp`: `YYYY-MM-DD HH:MM:SS.mmm`.
fn format_local_timestamp() -> String {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTime {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }
        unsafe extern "system" {
            fn GetLocalTime(st: *mut SystemTime);
        }
        let mut st = SystemTime {
            year: 0,
            month: 0,
            day_of_week: 0,
            day: 0,
            hour: 0,
            minute: 0,
            second: 0,
            milliseconds: 0,
        };
        // SAFETY: `st` is a valid mutable pointer to `SystemTime` matching Win32 `SYSTEMTIME`.
        unsafe { GetLocalTime(&mut st) };
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
            st.year, st.month, st.day, st.hour, st.minute, st.second, st.milliseconds
        )
    }
    #[cfg(not(windows))]
    {
        let dur = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let secs = dur.as_secs();
        let ms = dur.subsec_millis();
        let days = (secs / 86_400) as i64;
        let rem = secs % 86_400;
        let (h, m, s) = (rem / 3_600, (rem % 3_600) / 60, rem % 60);
        // Howard Hinnant's civil-from-days algorithm.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe as i64 + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let mo = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = y + i64::from(mo <= 2);
        format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}:{s:02}.{ms:03}")
    }
}

/// `text`'s log entries keyed by timestamp, each tagged with `[name]` after its level.
fn entries(text: &str, name: &str, out: &mut Vec<(String, String)>) {
    let first = out.len();
    for line in text.lines() {
        match line.find("] ").filter(|_| line.starts_with(|c: char| c.is_ascii_digit())) {
            Some(end) => {
                let timestamp = line.get(..23).unwrap_or(line).to_owned();
                out.push((timestamp, format!("{} [{name}]{}", &line[..=end], &line[end + 1..])));
            }
            None => match out[first..].last_mut() {
                Some((_, entry)) => {
                    entry.push('\n');
                    entry.push_str(line);
                }
                None => out.push((String::new(), line.to_owned())),
            },
        }
    }
}

/// The text of `path` from byte `from` and the bytes it took: short of a character still being
/// written, or of a line when `whole_lines`.
fn read_from(path: &Path, from: u64, whole_lines: bool) -> Option<(String, u64)> {
    let mut file = File::open(path).ok()?;
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).ok()?;
    if whole_lines {
        buf.truncate(buf.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1));
    } else if let Some(tail) = buf.utf8_chunks().last().map(|c| c.invalid())
        && !tail.is_empty()
        && std::str::from_utf8(tail).is_err_and(|e| e.error_len().is_none())
    {
        buf.truncate(buf.len() - tail.len());
    }
    let consumed = buf.len() as u64;
    Some((String::from_utf8_lossy(&buf).into_owned(), consumed))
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

#[cfg(test)]
#[path = "output_tests.rs"]
mod tests;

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
            let id = if let Some(g) = cx.try_global::<OutputChannelsGlobal>() {
                let entity = g.0.clone();
                entity.update(cx, |channels, cx| {
                    let id = channels.add_extension_channel(&ext_id, &label, path);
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
