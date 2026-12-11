pub mod apply;
pub mod diagnostics;
pub mod output;

pub use diagnostics::Diagnostics;

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::task::Poll;
use std::time::{Duration, Instant};

use edoctsur_lsp::client::{Client, Incoming, RpcError, capabilities};
use edoctsur_lsp::servers::{ServerCommand, ServerSpec, for_language, resolve};
use edoctsur_lsp::uri::{normalize, path_to_uri};
use gpui::{Context, Entity, Task};
use lsp_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, DidSaveTextDocument, Exit,
    Initialized,
};
use lsp_types::request::{Initialize, Shutdown};
use lsp_types::{
    ClientInfo, DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DidSaveTextDocumentParams, InitializeParams, InitializedParams, ServerCapabilities,
    TextDocumentContentChangeEvent, TextDocumentIdentifier, TextDocumentItem,
    TextDocumentSyncCapability, TextDocumentSyncSaveOptions, Uri, VersionedTextDocumentIdentifier,
    WorkspaceFolder,
};
use serde_json::Value;

use self::output::OutputLog;

const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(60);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const CRASH_WINDOW: Duration = Duration::from_secs(180);
const MAX_CRASHES_IN_WINDOW: usize = 5;
const SERVER_EXITED_CODE: i64 = -32099;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DocId(u64);

#[derive(Clone)]
pub struct LanguageServersGlobal(pub Entity<LanguageServers>);

impl gpui::Global for LanguageServersGlobal {}

pub type ServerResolver = Box<dyn Fn(&ServerSpec) -> Option<ServerCommand>>;

type ServerKey = (&'static str, Uri);
type DocKey = (ServerKey, Uri);

struct DocState {
    uri: Uri,
    language_id: String,
    version: i32,
    text: String,
    pending_text: Option<String>,
    flush_scheduled: bool,
    sent_open: bool,
    ref_count: usize,
    server_key: ServerKey,
}

enum ServerStatus {
    Starting {
        client: Rc<Client>,
        incoming_rx: async_channel::Receiver<Incoming>,
        _init_task: Task<()>,
        _pump_task: Task<()>,
    },
    Ready {
        client: Rc<Client>,
        capabilities: Box<ServerCapabilities>,
        incoming_rx: async_channel::Receiver<Incoming>,
        _pump_task: Task<()>,
    },
    Failed,
}

struct ServerEntry {
    spec: &'static ServerSpec,
    root: PathBuf,
    root_uri: Uri,
    generation: u64,
    crashes: Vec<Instant>,
    status: ServerStatus,
}

pub struct LanguageServers {
    resolver: ServerResolver,
    settings: Value,
    folder: Option<PathBuf>,
    next_doc_id: u64,
    next_generation: u64,
    handles: HashMap<DocId, DocKey>,
    docs: HashMap<DocKey, DocState>,
    servers: HashMap<ServerKey, ServerEntry>,
    missing_logged: HashSet<&'static str>,
    output: OutputLog,
    diagnostics: Diagnostics,
    shutting_down: bool,
}

pub(crate) async fn race<A, B>(a: impl Future<Output = A>, b: impl Future<Output = B>) -> Result<A, B> {
    let mut a = std::pin::pin!(a);
    let mut b = std::pin::pin!(b);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(v) = a.as_mut().poll(cx) {
            return Poll::Ready(Ok(v));
        }
        if let Poll::Ready(v) = b.as_mut().poll(cx) {
            return Poll::Ready(Err(v));
        }
        Poll::Pending
    })
    .await
}

struct TimeoutGuard(Option<std::sync::mpsc::Sender<()>>);

impl Drop for TimeoutGuard {
    fn drop(&mut self) {
        self.0.take();
    }
}

fn timeout_channel(dur: Duration) -> (async_channel::Receiver<()>, TimeoutGuard) {
    let (done_tx, done_rx) = async_channel::bounded(1);
    let (cancel_tx, cancel_rx) = std::sync::mpsc::channel::<()>();
    let _ = std::thread::Builder::new()
        .name("lsp-shutdown-timeout".into())
        .spawn(move || {
            if cancel_rx.recv_timeout(dur) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                let _ = done_tx.send_blocking(());
            }
        });
    (done_rx, TimeoutGuard(Some(cancel_tx)))
}

fn send_did_open(client: &Client, doc: &mut DocState) {
    if let Some(pending) = doc.pending_text.take() {
        doc.text = pending;
        doc.version += 1;
        doc.flush_scheduled = false;
    }
    let _ = client.notify::<DidOpenTextDocument>(DidOpenTextDocumentParams {
        text_document: TextDocumentItem {
            uri: doc.uri.clone(),
            language_id: doc.language_id.clone(),
            version: doc.version,
            text: doc.text.clone(),
        },
    });
    doc.sent_open = true;
}

impl LanguageServers {
    pub fn new(settings: Value) -> Self {
        let resolve_settings = settings.clone();
        Self::new_with(
            Box::new(move |spec| {
                let path = std::env::var_os("PATH");
                let pathext = std::env::var_os("PATHEXT");
                resolve(spec, &resolve_settings, path.as_deref(), pathext.as_deref())
            }),
            settings,
        )
    }

    pub fn new_with(resolver: ServerResolver, settings: Value) -> Self {
        Self {
            resolver,
            settings,
            folder: None,
            next_doc_id: 1,
            next_generation: 1,
            handles: HashMap::new(),
            docs: HashMap::new(),
            servers: HashMap::new(),
            missing_logged: HashSet::new(),
            output: OutputLog::default(),
            diagnostics: Diagnostics::default(),
            shutting_down: false,
        }
    }

    pub fn set_folder(&mut self, folder: Option<PathBuf>) {
        self.folder = folder;
    }

    fn root_for(&self, path: &Path) -> PathBuf {
        self.folder
            .clone()
            .or_else(|| path.parent().map(PathBuf::from))
            .unwrap_or_else(|| path.to_path_buf())
    }

    pub fn open(
        &mut self,
        path: &Path,
        language_id: &str,
        text: String,
        cx: &mut Context<Self>,
    ) -> Option<DocId> {
        if self.shutting_down {
            return None;
        }
        let spec = for_language(language_id)?;
        let root = self.root_for(path);
        let root_uri = path_to_uri(&root);
        let server_key: ServerKey = (spec.id, root_uri.clone());

        if !self.servers.contains_key(&server_key) {
            let Some(cmd) = (self.resolver)(spec) else {
                if self.missing_logged.insert(spec.id) {
                    self.output
                        .push(spec.id, format!("{} not found on PATH", spec.program));
                    cx.notify();
                }
                return None;
            };
            self.start_server(spec, root, root_uri, cmd, Vec::new(), cx);
        }

        let uri = normalize(&path_to_uri(path));
        let doc_key: DocKey = (server_key.clone(), uri.clone());
        let doc_id = DocId(self.next_doc_id);
        self.next_doc_id += 1;
        self.handles.insert(doc_id, doc_key.clone());

        if let Some(existing) = self.docs.get_mut(&doc_key) {
            existing.ref_count += 1;
            return Some(doc_id);
        }

        let mut doc = DocState {
            uri,
            language_id: language_id.to_string(),
            version: 1,
            text,
            pending_text: None,
            flush_scheduled: false,
            sent_open: false,
            ref_count: 1,
            server_key: server_key.clone(),
        };

        if let Some(entry) = self.servers.get(&server_key)
            && let ServerStatus::Ready { client, .. } = &entry.status
        {
            send_did_open(client, &mut doc);
        }

        self.docs.insert(doc_key, doc);
        Some(doc_id)
    }

    pub fn changed(
        &mut self,
        doc: DocId,
        text: impl FnOnce() -> String,
        cx: &mut Context<Self>,
    ) {
        let Some(doc_key) = self.handles.get(&doc).cloned() else {
            return;
        };
        let Some(entry) = self.servers.get(&doc_key.0) else {
            return;
        };
        if matches!(entry.status, ServerStatus::Failed) {
            return;
        }
        let Some(state) = self.docs.get_mut(&doc_key) else {
            return;
        };
        state.pending_text = Some(text());
        if !state.flush_scheduled {
            state.flush_scheduled = true;
            let entity = cx.entity();
            cx.defer(move |cx| {
                entity.update(cx, |this, _| this.flush(doc));
            });
        }
    }

    pub fn flush(&mut self, doc: DocId) {
        let Some(doc_key) = self.handles.get(&doc).cloned() else {
            return;
        };
        let Some(state) = self.docs.get_mut(&doc_key) else {
            return;
        };
        state.flush_scheduled = false;
        let Some(new_text) = state.pending_text.take() else {
            return;
        };
        state.text = new_text;
        state.version += 1;

        if !state.sent_open {
            return;
        }
        let Some(entry) = self.servers.get(&state.server_key) else {
            return;
        };
        if let ServerStatus::Ready { client, .. } = &entry.status {
            // shortcut: full-text didChange; incremental sync needs Buffer to keep a change log alongside take_line_edits (owned by the syntax cache); upgrade when big files lag.
            let _ = client.notify::<DidChangeTextDocument>(DidChangeTextDocumentParams {
                text_document: VersionedTextDocumentIdentifier {
                    uri: state.uri.clone(),
                    version: state.version,
                },
                content_changes: vec![TextDocumentContentChangeEvent {
                    range: None,
                    range_length: None,
                    text: state.text.clone(),
                }],
            });
        }
    }

    pub fn saved(&mut self, doc: DocId) {
        self.flush(doc);
        let Some(doc_key) = self.handles.get(&doc).cloned() else {
            return;
        };
        let Some(state) = self.docs.get(&doc_key) else {
            return;
        };
        if !state.sent_open {
            return;
        }
        let Some(entry) = self.servers.get(&state.server_key) else {
            return;
        };
        if let ServerStatus::Ready {
            client,
            capabilities,
            ..
        } = &entry.status
        {
            let mut include_text = false;
            if let Some(TextDocumentSyncCapability::Options(opts)) =
                &capabilities.text_document_sync
            {
                match &opts.save {
                    Some(TextDocumentSyncSaveOptions::Supported(false)) => return,
                    Some(TextDocumentSyncSaveOptions::SaveOptions(save_opts)) => {
                        include_text = save_opts.include_text.unwrap_or(false);
                    }
                    _ => {}
                }
            }
            let _ = client.notify::<DidSaveTextDocument>(DidSaveTextDocumentParams {
                text_document: TextDocumentIdentifier {
                    uri: state.uri.clone(),
                },
                text: include_text.then(|| state.text.clone()),
            });
        }
    }

    pub fn closed(&mut self, doc: DocId) {
        let Some(doc_key) = self.handles.remove(&doc) else {
            return;
        };
        let remove = match self.docs.get_mut(&doc_key) {
            Some(state) => {
                state.ref_count = state.ref_count.saturating_sub(1);
                state.ref_count == 0
            }
            None => false,
        };
        if !remove {
            return;
        }
        let Some(state) = self.docs.remove(&doc_key) else {
            return;
        };
        if !state.sent_open {
            return;
        }
        if let Some(entry) = self.servers.get(&state.server_key)
            && let ServerStatus::Ready { client, .. } = &entry.status
        {
            let _ = client.notify::<DidCloseTextDocument>(DidCloseTextDocumentParams {
                text_document: TextDocumentIdentifier { uri: state.uri },
            });
        }
    }

    pub fn server_for(
        &self,
        doc: DocId,
    ) -> Option<(Rc<Client>, lsp_types::ServerCapabilities, i32)> {
        let doc_key = self.handles.get(&doc)?;
        let state = self.docs.get(doc_key)?;
        let entry = self.servers.get(&state.server_key)?;
        match &entry.status {
            ServerStatus::Ready {
                client,
                capabilities,
                ..
            } => Some((Rc::clone(client), (**capabilities).clone(), state.version)),
            _ => None,
        }
    }

    pub fn shutdown(&mut self) -> impl Future<Output = ()> + use<> {
        self.shutting_down = true;
        let running: Vec<(Rc<Client>, async_channel::Receiver<Incoming>)> = self
            .servers
            .drain()
            .filter_map(|(_, entry)| match entry.status {
                ServerStatus::Starting {
                    client,
                    incoming_rx,
                    ..
                }
                | ServerStatus::Ready {
                    client,
                    incoming_rx,
                    ..
                } => Some((client, incoming_rx)),
                ServerStatus::Failed => None,
            })
            .collect();

        async move {
            if running.is_empty() {
                return;
            }
            let (timeout_rx, _guard) = timeout_channel(SHUTDOWN_TIMEOUT);
            let pending: Vec<_> = running
                .into_iter()
                .map(|(client, rx)| {
                    let req = client.request::<Shutdown>(());
                    (client, req, rx)
                })
                .collect();

            for (client, req, rx) in pending {
                match race(req, timeout_rx.recv()).await {
                    Ok(Ok(())) => {
                        let _ = client.notify::<Exit>(());
                        let wait_exit = async {
                            while let Ok(msg) = rx.recv().await {
                                if matches!(msg, Incoming::Exited(_)) {
                                    break;
                                }
                            }
                        };
                        if race(wait_exit, timeout_rx.recv()).await.is_err() {
                            client.kill();
                        }
                    }
                    Ok(Err(_)) | Err(_) => {
                        client.kill();
                    }
                }
            }
        }
    }

    pub fn output_lines(&self) -> &[(String, String)] {
        self.output.lines()
    }

    pub(crate) fn output_rev(&self) -> u64 {
        self.output.rev()
    }

    pub fn diagnostics(&self) -> &Diagnostics {
        &self.diagnostics
    }

    pub fn set_owner_diagnostics(
        &mut self,
        owner: &str,
        uri: lsp_types::Uri,
        items: Vec<lsp_types::Diagnostic>,
        cx: &mut Context<Self>,
    ) {
        self.diagnostics.set_owner(owner, uri, items);
        cx.notify();
    }

    pub fn clear_owner_diagnostics(&mut self, owner: &str, cx: &mut Context<Self>) {
        self.diagnostics.clear_owner(owner);
        cx.notify();
    }

    pub(crate) fn log_output(
        &mut self,
        server_id: &str,
        line: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.output.push(server_id, line);
        cx.notify();
    }

    pub(crate) fn server_id_for(&self, doc: DocId) -> Option<&'static str> {
        let doc_key = self.handles.get(&doc)?;
        Some(doc_key.0.0)
    }

    pub(crate) fn version_for_uri(&self, uri: &Uri) -> Option<i32> {
        let norm = normalize(uri);
        self.docs
            .values()
            .find(|d| d.uri == norm)
            .map(|d| d.version)
    }

    fn client_for_key(&self, key: &ServerKey, generation: u64) -> Option<Rc<Client>> {
        if self.shutting_down {
            return None;
        }
        let entry = self.servers.get(key)?;
        if entry.generation != generation {
            return None;
        }
        match &entry.status {
            ServerStatus::Starting { client, .. } | ServerStatus::Ready { client, .. } => {
                Some(Rc::clone(client))
            }
            ServerStatus::Failed => None,
        }
    }

    fn start_server(
        &mut self,
        spec: &'static ServerSpec,
        root: PathBuf,
        root_uri: Uri,
        cmd: ServerCommand,
        crashes: Vec<Instant>,
        cx: &mut Context<Self>,
    ) {
        let key: ServerKey = (spec.id, root_uri.clone());
        let generation = self.next_generation;
        self.next_generation += 1;

        let (client, incoming_rx) = match Client::spawn(&cmd, self.settings.clone()) {
            Ok(pair) => pair,
            Err(e) => {
                self.output
                    .push(spec.id, format!("failed to start {}: {e}", cmd.program.display()));
                self.servers.insert(
                    key,
                    ServerEntry {
                        spec,
                        root,
                        root_uri,
                        generation,
                        crashes,
                        status: ServerStatus::Failed,
                    },
                );
                cx.notify();
                return;
            }
        };

        let client = Rc::new(client);
        let root_name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| root.to_string_lossy().into_owned());

        #[allow(deprecated)]
        let init_params = InitializeParams {
            process_id: Some(std::process::id()),
            root_uri: Some(root_uri.clone()),
            workspace_folders: Some(vec![WorkspaceFolder {
                uri: root_uri.clone(),
                name: root_name,
            }]),
            capabilities: capabilities(),
            initialization_options: (spec.initialization_options)(),
            client_info: Some(ClientInfo {
                name: "edoctsur".to_string(),
                version: None,
            }),
            ..Default::default()
        };

        let init_req = client.request::<Initialize>(init_params);
        let init_key = key.clone();
        let init_task = cx.spawn(async move |this, cx| {
            let timer = cx.background_executor().timer(INITIALIZE_TIMEOUT);
            match race(init_req, timer).await {
                Ok(Ok(res)) => {
                    let _ = this.update(cx, |s, cx| {
                        s.on_initialized(&init_key, generation, res.capabilities, cx);
                    });
                }
                Ok(Err(err)) => {
                    let _ = this.update(cx, |s, cx| {
                        s.on_initialize_error(&init_key, generation, err, cx);
                    });
                }
                Err(()) => {
                    let _ = this.update(cx, |s, cx| {
                        s.on_initialize_timeout(&init_key, generation, cx);
                    });
                }
            }
        });

        let pump_rx = incoming_rx.clone();
        let pump_key = key.clone();
        let pump_task = cx.spawn(async move |this, cx| {
            while let Ok(msg) = pump_rx.recv().await {
                if let Incoming::ApplyEdit { id, params } = msg {
                    // Release the borrow on LanguageServers before apply_workspace_edit opens or edits views.
                    let client = this
                        .read_with(cx, |s, _| s.client_for_key(&pump_key, generation))
                        .ok()
                        .flatten();
                    let Some(client) = client else {
                        break;
                    };
                    let outcome = cx.update(|cx| apply::apply_workspace_edit(params.edit, cx));
                    let resp = match outcome {
                        Ok(()) => lsp_types::ApplyWorkspaceEditResponse {
                            applied: true,
                            failure_reason: None,
                            failed_change: None,
                        },
                        Err(reason) => {
                            let _ = this.update(cx, |s, cx| {
                                s.log_output(
                                    pump_key.0,
                                    format!("workspace/applyEdit rejected: {reason}"),
                                    cx,
                                );
                            });
                            lsp_types::ApplyWorkspaceEditResponse {
                                applied: false,
                                failure_reason: Some(reason),
                                failed_change: None,
                            }
                        }
                    };
                    if let Ok(val) = serde_json::to_value(resp) {
                        let _ = client.respond(id, Ok(val));
                    }
                    continue;
                }
                let keep_going = this
                    .update(cx, |s, cx| s.on_incoming(&pump_key, generation, msg, cx))
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        });

        self.servers.insert(
            key,
            ServerEntry {
                spec,
                root,
                root_uri,
                generation,
                crashes,
                status: ServerStatus::Starting {
                    client,
                    incoming_rx,
                    _init_task: init_task,
                    _pump_task: pump_task,
                },
            },
        );
    }

    fn on_initialized(
        &mut self,
        key: &ServerKey,
        generation: u64,
        server_caps: ServerCapabilities,
        cx: &mut Context<Self>,
    ) {
        if self.shutting_down {
            return;
        }
        let Some(entry) = self.servers.get_mut(key) else {
            return;
        };
        if entry.generation != generation {
            return;
        }
        let prev = std::mem::replace(&mut entry.status, ServerStatus::Failed);
        let ServerStatus::Starting {
            client,
            incoming_rx,
            _pump_task,
            ..
        } = prev
        else {
            entry.status = prev;
            return;
        };

        let _ = client.notify::<Initialized>(InitializedParams {});

        for doc in self.docs.values_mut() {
            if &doc.server_key == key && !doc.sent_open {
                send_did_open(&client, doc);
            }
        }

        entry.status = ServerStatus::Ready {
            client,
            capabilities: Box::new(server_caps),
            incoming_rx,
            _pump_task,
        };
        cx.notify();
    }

    fn on_initialize_error(
        &mut self,
        key: &ServerKey,
        generation: u64,
        err: RpcError,
        cx: &mut Context<Self>,
    ) {
        if self.shutting_down || err.code == SERVER_EXITED_CODE {
            return;
        }
        let Some(entry) = self.servers.get_mut(key) else {
            return;
        };
        if entry.generation != generation {
            return;
        }
        let spec_id = entry.spec.id;
        let prev = std::mem::replace(&mut entry.status, ServerStatus::Failed);
        if let ServerStatus::Starting { client, .. } | ServerStatus::Ready { client, .. } = prev {
            client.kill();
        }
        self.output
            .push(spec_id, format!("initialize failed: {err}"));
        cx.notify();
    }

    fn on_initialize_timeout(
        &mut self,
        key: &ServerKey,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if self.shutting_down {
            return;
        }
        let Some(entry) = self.servers.get_mut(key) else {
            return;
        };
        if entry.generation != generation {
            return;
        }
        let spec_id = entry.spec.id;
        let prev = std::mem::replace(&mut entry.status, ServerStatus::Failed);
        if let ServerStatus::Starting { client, .. } | ServerStatus::Ready { client, .. } = prev {
            client.kill();
        }
        self.output
            .push(spec_id, "initialize timed out after 60s");
        cx.notify();
    }

    fn on_incoming(
        &mut self,
        key: &ServerKey,
        generation: u64,
        msg: Incoming,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.shutting_down {
            return false;
        }
        let Some(entry) = self.servers.get(key) else {
            return false;
        };
        if entry.generation != generation {
            return false;
        }
        let spec_id = entry.spec.id;

        match msg {
            Incoming::Stderr(line) => {
                self.output.push(spec_id, line);
                cx.notify();
                true
            }
            Incoming::Notification { method, params } => {
                if method == "textDocument/publishDiagnostics" {
                    if let Ok(p) =
                        serde_json::from_value::<lsp_types::PublishDiagnosticsParams>(params)
                    {
                        let uri = p.uri.clone();
                        self.diagnostics.set_owner(spec_id, p.uri, p.diagnostics);
                        crate::exthost::diagnostics::notify_diagnostics_changed(&uri, cx);
                        cx.notify();
                    }
                } else if (method == "window/logMessage" || method == "window/showMessage")
                    && let Some(text) = params.get("message").and_then(|v| v.as_str())
                {
                    if text.contains('\n') {
                        for line in text.lines() {
                            self.output.push(spec_id, line);
                        }
                    } else {
                        self.output.push(spec_id, text);
                    }
                    cx.notify();
                }
                true
            }
            Incoming::ApplyEdit { .. } => true,
            Incoming::Exited(_code) => {
                if matches!(entry.status, ServerStatus::Failed) {
                    return false;
                }
                self.handle_crash(key, generation, cx);
                false
            }
        }
    }

    fn handle_crash(&mut self, key: &ServerKey, generation: u64, cx: &mut Context<Self>) {
        let Some(entry) = self.servers.get_mut(key) else {
            return;
        };
        if entry.generation != generation || matches!(entry.status, ServerStatus::Failed) {
            return;
        }
        let now = Instant::now();
        entry
            .crashes
            .retain(|t| now.duration_since(*t) <= CRASH_WINDOW);
        entry.crashes.push(now);

        let spec = entry.spec;
        if entry.crashes.len() >= MAX_CRASHES_IN_WINDOW {
            entry.status = ServerStatus::Failed;
            self.output.push(
                spec.id,
                format!(
                    "{} crashed {} times in the last 3 minutes; not restarting",
                    spec.id, MAX_CRASHES_IN_WINDOW
                ),
            );
            cx.notify();
            return;
        }

        let root = entry.root.clone();
        let root_uri = entry.root_uri.clone();
        let crashes = std::mem::take(&mut entry.crashes);

        for doc in self.docs.values_mut() {
            if &doc.server_key == key {
                doc.sent_open = false;
            }
        }

        match (self.resolver)(spec) {
            Some(cmd) => {
                self.start_server(spec, root, root_uri, cmd, crashes, cx);
            }
            None => {
                if let Some(entry) = self.servers.get_mut(key) {
                    entry.status = ServerStatus::Failed;
                }
                if self.missing_logged.insert(spec.id) {
                    self.output
                        .push(spec.id, format!("{} not found on PATH", spec.program));
                    cx.notify();
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use crate::colors::ThemeGlobal;
    use crate::editor_view::{Syntax, SyntaxGlobal};
    use edoctsur_lsp::servers::ServerCommand;
    use gpui::TestAppContext;
    use serde_json::Value;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, OnceLock};
    use std::time::{Duration, Instant};

    pub(crate) fn fake_lsp_bin() -> PathBuf {
        static BIN: OnceLock<PathBuf> = OnceLock::new();
        BIN.get_or_init(|| {
            let exe = std::env::current_exe().expect("current_exe");
            let bin_name = format!("fake-lsp{}", std::env::consts::EXE_SUFFIX);

            // Walk ancestors first: handles both target/<profile>/deps/ and target/<profile>/build/<pkg>/<hash>/out/.
            if let Some(found) = exe
                .ancestors()
                .map(|dir| dir.join(&bin_name))
                .find(|p| p.is_file())
            {
                return found;
            }

            let profile_dir = exe
                .ancestors()
                .find_map(|p| {
                    let name = p.file_name()?.to_str()?;
                    (name == "deps" || name == "build").then(|| p.parent()).flatten()
                })
                .or_else(|| exe.parent())
                .expect("target profile dir");

            let mut cmd = std::process::Command::new(env!("CARGO"));
            cmd.args(["build", "--offline", "-p", "edoctsur-lsp", "--bin", "fake-lsp"]);
            if profile_dir.file_name().is_some_and(|n| n == "release") {
                cmd.arg("--release");
            }
            let status = cmd.status().expect("build fake-lsp");
            assert!(status.success(), "building fake-lsp failed");

            let bin = profile_dir.join(&bin_name);
            assert!(bin.is_file(), "fake-lsp not found at {}", bin.display());
            bin
        })
        .clone()
    }

    pub(crate) fn write_script(dir: &Path, name: &str, steps: Value) -> (ServerCommand, PathBuf) {
        let script = dir.join(name);
        fs::write(&script, serde_json::to_vec(&steps).unwrap()).unwrap();
        let mut log_os = script.clone().into_os_string();
        log_os.push(".log");
        let log = PathBuf::from(log_os);
        let cmd = ServerCommand {
            program: fake_lsp_bin(),
            args: vec![script.to_string_lossy().into_owned()],
        };
        (cmd, log)
    }

    pub(crate) fn read_log(path: &Path) -> Vec<Value> {
        let Ok(text) = fs::read_to_string(path) else {
            return Vec::new();
        };
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    pub(crate) fn wait_until(cx: &mut TestAppContext, mut pred: impl FnMut(&mut TestAppContext) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            cx.run_until_parked();
            if pred(cx) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for condition");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(crate) fn wait_until_vcx(
        vcx: &mut gpui::VisualTestContext,
        mut pred: impl FnMut(&mut gpui::VisualTestContext) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            vcx.run_until_parked();
            if pred(vcx) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for condition");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(crate) fn count_method(log: &Path, method: &str) -> usize {
        read_log(log)
            .iter()
            .filter(|m| m.get("method").and_then(|v| v.as_str()) == Some(method))
            .count()
    }

    pub(crate) fn with_syntax(cx: &mut TestAppContext) {
        let res = crate::resources::resources_dir();
        let theme = edoctsur_theme::Theme::load(
            &res.join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap();
        let (exts, _) = edoctsur_extensions::scan(&[(res.join("extensions"), true)]);
        let syntax = Syntax::new(&edoctsur_extensions::contributions(&exts), &theme);
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(theme));
            cx.set_global(SyntaxGlobal(Arc::new(syntax)));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::editor_view::EditorView;
    use edoctsur_editor::{Command, EditorState};
    use edoctsur_lsp::uri::path_to_uri;
    use gpui::{AppContext, TestAppContext};
    use serde_json::json;
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[gpui::test]
    fn opening_a_rust_file_starts_one_server_and_sends_did_open(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "fn main() {}\n").unwrap();
        let (cmd, log) = write_script(
            dir.path(),
            "s1.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"hoverProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );
        let spawns = Arc::new(AtomicUsize::new(0));
        let spawns_r = Arc::clone(&spawns);
        let servers = cx.new(|_| {
            LanguageServers::new_with(
                Box::new(move |_| {
                    spawns_r.fetch_add(1, Ordering::SeqCst);
                    Some(cmd.clone())
                }),
                json!({}),
            )
        });

        let doc = servers
            .update(cx, |s, cx| s.open(&file, "rust", "fn main() {}\n".into(), cx))
            .expect("rust file opens a DocId");

        wait_until(cx, |cx| {
            servers.read_with(cx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        assert_eq!(spawns.load(Ordering::SeqCst), 1);
        let (_, caps, ver) = servers.read_with(cx, |s, _| s.server_for(doc).unwrap());
        assert!(caps.hover_provider.is_some());
        assert_eq!(ver, 1);

        let msgs = read_log(&log);
        let init = msgs
            .iter()
            .find(|m| m["method"] == "initialize")
            .expect("initialize logged");
        assert_eq!(init["params"]["clientInfo"]["name"], "edoctsur");
        assert!(init["params"]["processId"].is_u64());
        assert_eq!(init["params"]["rootUri"], path_to_uri(dir.path()).as_str());

        let open = msgs
            .iter()
            .find(|m| m["method"] == "textDocument/didOpen")
            .expect("didOpen logged");
        assert_eq!(open["params"]["textDocument"]["uri"], path_to_uri(&file).as_str());
        assert_eq!(open["params"]["textDocument"]["languageId"], "rust");
        assert_eq!(open["params"]["textDocument"]["version"], 1);
        assert_eq!(open["params"]["textDocument"]["text"], "fn main() {}\n");

        let fut = servers.update(cx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn two_files_of_one_server_share_it_and_a_second_folder_gets_its_own(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let root = tempfile::tempdir().unwrap();
        let dir1 = root.path().join("one");
        let dir2 = root.path().join("two");
        fs::create_dir_all(&dir1).unwrap();
        fs::create_dir_all(&dir2).unwrap();
        let a = dir1.join("a.rs");
        let b = dir1.join("b.rs");
        let c = dir2.join("c.rs");
        fs::write(&a, "fn a() {}\n").unwrap();
        fs::write(&b, "fn b() {}\n").unwrap();
        fs::write(&c, "fn c() {}\n").unwrap();

        let (cmd1, log1) = write_script(
            root.path(),
            "s1.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/didOpen"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );
        let (cmd2, log2) = write_script(
            root.path(),
            "s2.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let spawns = Arc::new(AtomicUsize::new(0));
        let spawns_r = Arc::clone(&spawns);
        let cmds = [cmd1, cmd2];
        let servers = cx.new(|_| {
            LanguageServers::new_with(
                Box::new(move |_| {
                    let idx = spawns_r.fetch_add(1, Ordering::SeqCst);
                    cmds.get(idx).cloned()
                }),
                json!({}),
            )
        });

        let doc_a = servers
            .update(cx, |s, cx| s.open(&a, "rust", "fn a() {}\n".into(), cx))
            .unwrap();
        let doc_b = servers
            .update(cx, |s, cx| s.open(&b, "rust", "fn b() {}\n".into(), cx))
            .unwrap();

        wait_until(cx, |cx| {
            servers.read_with(cx, |s, _| {
                s.server_for(doc_a).is_some() && s.server_for(doc_b).is_some()
            }) && count_method(&log1, "textDocument/didOpen") == 2
        });
        assert_eq!(spawns.load(Ordering::SeqCst), 1);

        let doc_c = servers
            .update(cx, |s, cx| s.open(&c, "rust", "fn c() {}\n".into(), cx))
            .unwrap();
        wait_until(cx, |cx| {
            servers.read_with(cx, |s, _| s.server_for(doc_c).is_some())
                && count_method(&log2, "textDocument/didOpen") == 1
        });
        assert_eq!(spawns.load(Ordering::SeqCst), 2);

        servers.read_with(cx, |s, _| {
            let ca = s.server_for(doc_a).unwrap().0;
            let cb = s.server_for(doc_b).unwrap().0;
            let cc = s.server_for(doc_c).unwrap().0;
            assert!(Rc::ptr_eq(&ca, &cb), "same folder must share server");
            assert!(!Rc::ptr_eq(&ca, &cc), "second folder must get its own server");
        });

        let fut = servers.update(cx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn typing_three_keys_in_one_frame_sends_one_full_did_change_with_increasing_versions(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "").unwrap();
        let (cmd, log) = write_script(
            dir.path(),
            "s.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/didChange"},
                {"expect": "textDocument/didChange"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        let doc = servers
            .update(cx, |s, cx| s.open(&file, "rust", String::new(), cx))
            .unwrap();

        wait_until(cx, |cx| {
            servers.read_with(cx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        servers.update(cx, |s, cx| {
            s.changed(doc, || "a".into(), cx);
            s.changed(doc, || "ab".into(), cx);
            s.changed(doc, || "abc".into(), cx);
        });
        wait_until(cx, |_| count_method(&log, "textDocument/didChange") == 1);

        servers.update(cx, |s, cx| {
            s.changed(doc, || "abcd".into(), cx);
        });
        wait_until(cx, |_| count_method(&log, "textDocument/didChange") == 2);

        let changes: Vec<Value> = read_log(&log)
            .into_iter()
            .filter(|m| m["method"] == "textDocument/didChange")
            .collect();
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0]["params"]["textDocument"]["version"], 2);
        assert_eq!(changes[0]["params"]["contentChanges"], json!([{"text": "abc"}]));
        assert_eq!(changes[1]["params"]["textDocument"]["version"], 3);
        assert_eq!(changes[1]["params"]["contentChanges"], json!([{"text": "abcd"}]));

        let fut = servers.update(cx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn undo_still_increases_the_lsp_version(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "fn main() {}\n").unwrap();
        let (cmd, log) = write_script(
            dir.path(),
            "s.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/didChange"},
                {"expect": "textDocument/didChange"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/didOpen") == 1);

        view.update(vcx, |v, cx| v.run(Command::Type("x".into()), cx));
        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/didChange") == 1);
        assert_eq!(view.read_with(vcx, |v, _| v.state.buffer.version()), 1);

        view.update(vcx, |v, cx| v.run(Command::Undo, cx));
        assert_eq!(view.read_with(vcx, |v, _| v.state.buffer.version()), 0);
        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/didChange") == 2);

        let changes: Vec<Value> = read_log(&log)
            .into_iter()
            .filter(|m| m["method"] == "textDocument/didChange")
            .collect();
        assert_eq!(changes[0]["params"]["textDocument"]["version"], 2);
        assert_eq!(changes[1]["params"]["textDocument"]["version"], 3);
        assert_eq!(changes[1]["params"]["contentChanges"][0]["text"], "fn main() {}\n");

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn save_sends_did_save_and_closing_the_last_tab_sends_did_close(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "fn main() {}\n").unwrap();
        let (cmd, log) = write_script(
            dir.path(),
            "s.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/didSave"},
                {"expect": "textDocument/didClose"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        let doc1 = servers
            .update(cx, |s, cx| s.open(&file, "rust", "fn main() {}\n".into(), cx))
            .unwrap();
        let doc2 = servers
            .update(cx, |s, cx| s.open(&file, "rust", "fn main() {}\n".into(), cx))
            .unwrap();

        wait_until(cx, |cx| {
            servers.read_with(cx, |s, _| s.server_for(doc1).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        servers.update(cx, |s, _| s.saved(doc1));
        wait_until(cx, |_| count_method(&log, "textDocument/didSave") == 1);

        servers.update(cx, |s, _| s.closed(doc1));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(count_method(&log, "textDocument/didClose"), 0);

        servers.update(cx, |s, _| s.closed(doc2));
        wait_until(cx, |_| count_method(&log, "textDocument/didClose") == 1);

        let msgs = read_log(&log);
        let save = msgs.iter().find(|m| m["method"] == "textDocument/didSave").unwrap();
        let close = msgs.iter().find(|m| m["method"] == "textDocument/didClose").unwrap();
        assert_eq!(save["params"]["textDocument"]["uri"], path_to_uri(&file).as_str());
        assert_eq!(close["params"]["textDocument"]["uri"], path_to_uri(&file).as_str());

        let fut = servers.update(cx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn missing_server_logs_once_and_editing_works(cx: &mut TestAppContext) {
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.rs");
        let b = dir.path().join("b.rs");
        fs::write(&a, "fn a() {}\n").unwrap();
        fs::write(&b, "fn b() {}\n").unwrap();

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let buffer = edoctsur_text::load(&a).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(a.clone()), cx));
        view.update(vcx, |v, cx| v.run(Command::Type("// hi\n".into()), cx));
        vcx.run_until_parked();
        assert_eq!(view.read_with(vcx, |v, _| v.state.buffer.line(0)), "// hi");

        let second = servers.update(vcx, |s, cx| s.open(&b, "rust", "fn b() {}\n".into(), cx));
        assert!(second.is_none());

        let lines = servers.read_with(vcx, |s, _| s.output_lines().to_vec());
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].0, "rust-analyzer");
    }

    #[gpui::test]
    fn crash_restarts_and_reopens_documents_until_five_in_three_minutes(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "fn main() {}\n").unwrap();

        let mut cmds = Vec::new();
        let mut logs = Vec::new();
        for i in 0..6 {
            let (cmd, log) = write_script(
                dir.path(),
                &format!("crash_{i}.json"),
                json!([
                    {"expect": "initialize"},
                    {"reply": {"capabilities": {}}},
                    {"expect": "initialized"},
                    {"expect": "textDocument/didOpen"},
                    {"exit": 1}
                ]),
            );
            cmds.push(cmd);
            logs.push(log);
        }

        let spawns = Arc::new(AtomicUsize::new(0));
        let spawns_r = Arc::clone(&spawns);
        let servers = cx.new(|_| {
            LanguageServers::new_with(
                Box::new(move |_| {
                    let idx = spawns_r.fetch_add(1, Ordering::SeqCst);
                    cmds.get(idx).cloned()
                }),
                json!({}),
            )
        });

        let doc = servers
            .update(cx, |s, cx| s.open(&file, "rust", "fn main() {}\n".into(), cx))
            .unwrap();

        wait_until(cx, |cx| {
            spawns.load(Ordering::SeqCst) == 5
                && servers.read_with(cx, |s, _| {
                    s.server_for(doc).is_none() && !s.output_lines().is_empty()
                })
        });

        std::thread::sleep(Duration::from_millis(50));
        cx.run_until_parked();
        assert_eq!(
            spawns.load(Ordering::SeqCst),
            5,
            "must not restart after 5 crashes in 3 minutes"
        );

        for (i, log) in logs.iter().take(5).enumerate() {
            assert_eq!(
                count_method(log, "textDocument/didOpen"),
                1,
                "run {i} must reopen the document"
            );
        }
        let lines = servers.read_with(cx, |s, _| s.output_lines().to_vec());
        assert_eq!(lines.len(), 1, "expected one give-up message, got {lines:?}");
    }

    #[gpui::test]
    fn no_initialize_reply_in_time_marks_the_server_failed(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.rs");
        let b = dir.path().join("b.rs");
        fs::write(&a, "fn a() {}\n").unwrap();
        fs::write(&b, "fn b() {}\n").unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "hang.json",
            json!([
                {"expect": "initialize"},
                {"expect": "never_sent"}
            ]),
        );

        let spawns = Arc::new(AtomicUsize::new(0));
        let spawns_r = Arc::clone(&spawns);
        let servers = cx.new(|_| {
            LanguageServers::new_with(
                Box::new(move |_| {
                    spawns_r.fetch_add(1, Ordering::SeqCst);
                    Some(cmd.clone())
                }),
                json!({}),
            )
        });

        let doc = servers
            .update(cx, |s, cx| s.open(&a, "rust", "fn a() {}\n".into(), cx))
            .unwrap();
        wait_until(cx, |_| count_method(&log, "initialize") == 1);

        cx.background_executor.advance_clock(Duration::from_secs(61));
        wait_until(cx, |cx| {
            servers.read_with(cx, |s, _| !s.output_lines().is_empty())
        });

        assert_eq!(spawns.load(Ordering::SeqCst), 1);
        assert!(servers.read_with(cx, |s, _| s.server_for(doc).is_none()));

        let _ = servers.update(cx, |s, cx| s.open(&b, "rust", "fn b() {}\n".into(), cx));
        cx.run_until_parked();
        assert_eq!(spawns.load(Ordering::SeqCst), 1);
    }

    #[gpui::test]
    fn stderr_and_log_message_reach_the_output_lines(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "fn main() {}\n").unwrap();
        let (cmd, _log) = write_script(
            dir.path(),
            "out.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {}}},
                {"expect": "initialized"},
                {"stderr": "stderr hello"},
                {"send": {"jsonrpc": "2.0", "method": "window/logMessage", "params": {"type": 3, "message": "log hello"}}},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        let _doc = servers
            .update(cx, |s, cx| s.open(&file, "rust", "fn main() {}\n".into(), cx))
            .unwrap();

        wait_until(cx, |cx| {
            servers.read_with(cx, |s, _| {
                let lines = s.output_lines();
                lines.iter().any(|(id, t)| id == "rust-analyzer" && t == "stderr hello")
                    && lines.iter().any(|(id, t)| id == "rust-analyzer" && t == "log hello")
            })
        });

        let fut = servers.update(cx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn quit_sends_shutdown_then_exit(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "fn main() {}\n").unwrap();
        let (cmd, log) = write_script(
            dir.path(),
            "quit.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        let doc = servers
            .update(cx, |s, cx| s.open(&file, "rust", "fn main() {}\n".into(), cx))
            .unwrap();
        wait_until(cx, |cx| {
            servers.read_with(cx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        let fut = servers.update(cx, |s, _| s.shutdown());
        futures::executor::block_on(fut);

        let msgs = read_log(&log);
        let shutdown_idx = msgs
            .iter()
            .position(|m| m["method"] == "shutdown")
            .expect("shutdown sent");
        let exit_idx = msgs
            .iter()
            .position(|m| m["method"] == "exit")
            .expect("exit sent");
        assert!(shutdown_idx < exit_idx, "shutdown must precede exit");
        assert!(servers.read_with(cx, |s, _| s.server_for(doc).is_none()));
    }
}
