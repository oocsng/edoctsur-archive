//! Lazy extension host service, request router, lifecycle actors, storage, and output channels.

pub mod commands;
pub mod configuration;
pub mod convert;
pub mod decorations;
pub mod diagnostics;
pub mod documents;
pub mod languages;
pub mod lifecycle;
pub mod messages;
pub mod output;
pub mod profiler;
pub mod quick_open;
pub mod router;
pub mod status;
pub mod storage;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use edoctsur_exthost::activation::{self, is_code_extension};
use edoctsur_exthost::host::{self, Call, HostConfig, HostEvent, HostHandle, StartError};
use edoctsur_exthost::init_data::{
    ExtDesc, InitParams, WorkspaceDesc, extensions_delta, init_data, workspace_dto,
};
use edoctsur_exthost::locate::locate_code_oss;
use gpui::{AnyWindowHandle, App, AppContext, Context, Entity, WeakEntity};
use serde_json::{Value, json};

use crate::app::{ContributionsGlobal, UserSettingsJson, Workbench};
use crate::notifications::{NotificationAction, Severity};
use crate::settings::{load_user_settings_json, parse_settings_json, user_settings_path};

pub use output::{ChannelGroup, ChannelId, ChannelSource, FileSource, OutputChannels, OutputChannelsGlobal};

const CRASH_WINDOW: Duration = Duration::from_secs(5 * 60);
const CRASH_LIMIT: usize = 3;
const AUTO_RESTART_STATUS_DURATION: Duration = Duration::from_secs(5);

pub struct ExtensionsGlobal(pub Vec<edoctsur_extensions::Extension>);
impl gpui::Global for ExtensionsGlobal {}

pub struct ExtHostGlobal(pub Entity<ExtHostService>);
impl gpui::Global for ExtHostGlobal {}

type Starter = Box<
    dyn Fn(HostConfig) -> Result<(HostHandle, async_channel::Receiver<HostEvent>), StartError>,
>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostState {
    Stopped,
    Starting,
    Running,
}

struct CrashTracker {
    crashes: VecDeque<Instant>,
}

impl CrashTracker {
    fn new() -> Self {
        Self {
            crashes: VecDeque::new(),
        }
    }

    fn prune(&mut self, now: Instant) {
        while let Some(&ts) = self.crashes.front() {
            if now.saturating_duration_since(ts) > CRASH_WINDOW {
                self.crashes.pop_front();
            } else {
                break;
            }
        }
    }

    fn register_crash(&mut self, now: Instant) {
        self.prune(now);
        self.crashes.push_back(now);
    }

    fn should_automatically_restart(&mut self, now: Instant) -> bool {
        self.prune(now);
        self.crashes.len() < CRASH_LIMIT
    }
}

/// Returns all scanned code extensions (have `main` and are not in `BUILTIN_COVERED`).
/// Test fixture: a temp extension folder that holds `out/ext.js`, so the extension counts as runnable.
#[cfg(test)]
pub(crate) fn fixture_ext_dir(id: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("edoctsur-wb-fixture-{}", std::process::id())).join(id);
    std::fs::create_dir_all(dir.join("out")).unwrap();
    std::fs::write(dir.join("out/ext.js"), "").unwrap();
    dir
}

pub fn code_extensions(cx: &App) -> Vec<ExtDesc> {
    let Some(g) = cx.try_global::<ExtensionsGlobal>() else {
        return Vec::new();
    };
    g.0.iter()
        .filter(|ext| is_code_extension(&ext.manifest, &ext.id) && activation::main_file_exists(&ext.manifest, &ext.dir))
        .map(|ext| ExtDesc {
            id: ext.id.clone(),
            dir: ext.dir.clone(),
            manifest: ext.manifest.clone(),
            builtin: ext.builtin,
        })
        .collect()
}

/// Stable FNV-1a 64-bit lowercase hex hash of the case-folded absolute folder path.
pub fn workspace_id(folder: &Path) -> String {
    let abs = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
    let folded = abs.to_string_lossy().to_lowercase();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in folded.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// This run's folder under `logs`, so Output never shows an earlier run's lines. Like Code-OSS
/// `logsDataCleaner.ts`, only the newest ten runs are kept.
fn session_logs(logs: &Path) -> PathBuf {
    static SESSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let session = SESSION.get_or_init(|| {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        since.map_or(0, |d| d.as_millis()).to_string()
    });
    let mut old: Vec<PathBuf> = std::fs::read_dir(logs)
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            p.is_dir() && name != session && !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit())
        })
        .collect();
    old.sort();
    for dir in old.iter().take(old.len().saturating_sub(9)) {
        let _ = std::fs::remove_dir_all(dir);
    }
    logs.join(session)
}

/// Base data directory under `%APPDATA%\edoctsur` (parent of `User`).
pub fn data_dir() -> PathBuf {
    user_settings_path()
        .and_then(|p| p.parent()?.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| std::env::temp_dir().join("edoctsur"))
}

fn default_starter(
    cfg: HostConfig,
) -> Result<(HostHandle, async_channel::Receiver<HostEvent>), StartError> {
    let env_dir = std::env::var_os("EDOCTSUR_CODE_OSS").map(PathBuf::from);
    let resources = crate::resources::resources_dir();
    let dev_cache = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.cache/code-oss");
    let Some(code_oss) = locate_code_oss(env_dir, &resources, &dev_cache) else {
        return Err(StartError::CodeOssNotFound);
    };
    host::start(HostConfig {
        node: cfg.node,
        code_oss,
        init_data: cfg.init_data,
        inspect_port: cfg.inspect_port,
    })
}

/// `$onDidActivateExtension`'s numbers, in milliseconds.
#[derive(Clone, Debug, Default)]
pub(crate) struct Activation {
    pub(crate) load: u64,
    pub(crate) call: u64,
    pub(crate) startup: bool,
    /// The activation event, and the extension it activated for.
    pub(crate) event: String,
    pub(crate) by: String,
}

impl Activation {
    pub(crate) fn total(&self) -> u64 {
        self.load + self.call
    }
}

pub struct ExtHostService {
    starter: Starter,
    data_dir: PathBuf,
    folder: Option<PathBuf>,
    state: HostState,
    handle: Option<HostHandle>,
    generation: u64,
    /// Every activation event fired, in order.
    requested: Vec<String>,
    /// What the running host was given, by lowercased id.
    host_extensions: HashMap<String, PathBuf>,
    activated: HashSet<String>,
    activation: HashMap<String, Activation>,
    runtime_errors: HashMap<String, Vec<String>>,
    delta_version: u64,
    crash_tracker: CrashTracker,
    missing_notified: bool,
    storage: storage::ExtensionStorage,
    commands: commands::CommandRegistry,
    documents: documents::DocSync,
    decorations: decorations::DecorationRegistry,
    diagnostics: diagnostics::DiagSync,
    providers: languages::Providers,
    status: status::StatusState,
    quick_open: quick_open::QuickOpenState,
    profiler: profiler::ProfilerState,
    last_configuration_data: Option<Value>,
    workbench: Option<(AnyWindowHandle, WeakEntity<Workbench>)>,
    _event_task: Option<gpui::Task<()>>,
}

impl ExtHostService {
    pub fn new() -> Self {
        let base = data_dir();
        let storage = storage::ExtensionStorage::new(base.join("globalStorage"), None);
        Self {
            starter: Box::new(default_starter),
            data_dir: base,
            folder: None,
            state: HostState::Stopped,
            handle: None,
            generation: 0,
            requested: Vec::new(),
            host_extensions: HashMap::new(),
            activated: HashSet::new(),
            activation: HashMap::new(),
            runtime_errors: HashMap::new(),
            delta_version: 1,
            crash_tracker: CrashTracker::new(),
            missing_notified: false,
            storage,
            commands: commands::CommandRegistry::new(),
            documents: documents::DocSync::new(),
            decorations: decorations::DecorationRegistry::new(),
            diagnostics: diagnostics::DiagSync::new(),
            providers: languages::Providers::new(),
            status: status::StatusState::default(),
            quick_open: quick_open::QuickOpenState::default(),
            profiler: profiler::ProfilerState::default(),
            last_configuration_data: None,
            workbench: None,
            _event_task: None,
        }
    }

    /// Test-only constructor injecting a custom host starter (never spawns Node).
    #[cfg(test)]
    pub fn with_starter(
        starter: impl Fn(HostConfig) -> Result<(HostHandle, async_channel::Receiver<HostEvent>), StartError>
            + 'static,
    ) -> Self {
        let base = std::env::temp_dir().join(format!(
            "edoctsur-exthost-svc-{}",
            std::process::id()
        ));
        let storage = storage::ExtensionStorage::new(base.join("globalStorage"), None);
        Self {
            starter: Box::new(starter),
            data_dir: base,
            folder: None,
            state: HostState::Stopped,
            handle: None,
            generation: 0,
            requested: Vec::new(),
            host_extensions: HashMap::new(),
            activated: HashSet::new(),
            activation: HashMap::new(),
            runtime_errors: HashMap::new(),
            delta_version: 1,
            crash_tracker: CrashTracker::new(),
            missing_notified: false,
            storage,
            commands: commands::CommandRegistry::new(),
            documents: documents::DocSync::new(),
            decorations: decorations::DecorationRegistry::new(),
            diagnostics: diagnostics::DiagSync::new(),
            providers: languages::Providers::new(),
            status: status::StatusState::default(),
            quick_open: quick_open::QuickOpenState::default(),
            profiler: profiler::ProfilerState::default(),
            last_configuration_data: None,
            workbench: None,
            _event_task: None,
        }
    }

    /// Where extension `id` keeps its global storage.
    pub(crate) fn global_storage(&self, id: &str) -> PathBuf {
        self.data_dir.join("globalStorage").join(id.to_lowercase())
    }

    #[cfg(test)]
    pub fn with_data_dir(mut self, dir: PathBuf) -> Self {
        self.set_data_dir(dir);
        self
    }

    #[cfg(test)]
    pub fn set_data_dir(&mut self, dir: PathBuf) {
        let ws_dir = self
            .folder
            .as_deref()
            .map(|f| dir.join("workspaceStorage").join(workspace_id(f)));
        self.storage = storage::ExtensionStorage::new(dir.join("globalStorage"), ws_dir);
        self.data_dir = dir;
    }

    pub fn attach_workbench(
        &mut self,
        window: AnyWindowHandle,
        wb: WeakEntity<Workbench>,
        folder: Option<PathBuf>,
    ) {
        self.workbench = Some((window, wb));
        self.set_folder(folder);
    }

    pub fn attach_workbench_if_unset(
        &mut self,
        window: AnyWindowHandle,
        wb: WeakEntity<Workbench>,
        folder: Option<PathBuf>,
    ) {
        if self.workbench.is_none() {
            self.attach_workbench(window, wb, folder);
        }
    }

    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    pub fn set_folder(&mut self, folder: Option<PathBuf>) {
        if self.folder == folder {
            return;
        }
        let ws_dir = folder
            .as_deref()
            .map(|f| self.data_dir.join("workspaceStorage").join(workspace_id(f)));
        self.storage.set_workspace_dir(ws_dir);
        self.folder = folder;
    }

    pub fn storage(&self) -> &storage::ExtensionStorage {
        &self.storage
    }

    pub fn storage_mut(&mut self) -> &mut storage::ExtensionStorage {
        &mut self.storage
    }

    pub fn documents(&self) -> &documents::DocSync {
        &self.documents
    }

    pub fn documents_mut(&mut self) -> &mut documents::DocSync {
        &mut self.documents
    }

    pub fn commands(&self) -> &commands::CommandRegistry {
        &self.commands
    }

    pub fn commands_mut(&mut self) -> &mut commands::CommandRegistry {
        &mut self.commands
    }

    pub fn decorations(&self) -> &decorations::DecorationRegistry {
        &self.decorations
    }

    pub fn decorations_mut(&mut self) -> &mut decorations::DecorationRegistry {
        &mut self.decorations
    }

    pub fn diagnostics(&self) -> &diagnostics::DiagSync {
        &self.diagnostics
    }

    pub fn diagnostics_mut(&mut self) -> &mut diagnostics::DiagSync {
        &mut self.diagnostics
    }

    pub fn providers(&self) -> &languages::Providers {
        &self.providers
    }

    pub fn providers_mut(&mut self) -> &mut languages::Providers {
        &mut self.providers
    }

    pub fn flush_pending_diagnostics(&mut self, cx: &mut Context<Self>) {
        let uris = self.diagnostics.take_pending();
        if !self.is_running() || uris.is_empty() {
            return;
        }
        let entries = diagnostics::build_markers_change_payload(
            &uris,
            self.diagnostics.active_owners(),
            cx,
        );
        if !entries.is_empty() {
            self.call_detached(
                "ExtHostDiagnostics",
                "$acceptMarkersChange",
                vec![Value::Array(entries)],
                cx,
            );
        }
    }

    fn clear_ext_diagnostics(&mut self, cx: &mut App) {
        let owners = self.diagnostics.reset_host_state();
        if owners.is_empty() {
            return;
        }
        if let Some(lsp) = cx
            .try_global::<crate::lsp::LanguageServersGlobal>()
            .map(|g| g.0.clone())
        {
            lsp.update(cx, |s, cx| {
                for owner in &owners {
                    s.clear_owner_diagnostics(owner, cx);
                }
            });
        }
    }

    pub fn status(&self) -> &status::StatusState {
        &self.status
    }

    pub fn status_mut(&mut self) -> &mut status::StatusState {
        &mut self.status
    }

    pub fn quick_open_mut(&mut self) -> &mut quick_open::QuickOpenState {
        &mut self.quick_open
    }

    pub fn host_handle(&self) -> Option<HostHandle> {
        self.handle.clone()
    }

    pub fn reply(&self, req: u32, res: Result<host::Reply, String>) {
        if let Some(handle) = &self.handle {
            handle.reply(req, res);
        }
    }

    pub fn schedule_storage_flush(&mut self, cx: &mut Context<Self>) {
        self.storage.schedule_flush(cx);
    }

    pub fn flush_storage(&mut self) {
        self.storage.flush_now();
    }

    pub fn is_running(&self) -> bool {
        self.state == HostState::Running
    }

    pub fn call(&self, actor: &str, method: &str, args: Vec<Value>) -> Option<Call> {
        if self.state != HostState::Running {
            return None;
        }
        self.handle
            .as_ref()
            .map(|h| h.call(actor, method, args))
    }

    pub fn call_cancellable(&self, actor: &str, method: &str, args: Vec<Value>) -> Option<Call> {
        if self.state != HostState::Running {
            return None;
        }
        self.handle
            .as_ref()
            .map(|h| h.call_cancellable(actor, method, args))
    }

    /// Sends a fire-and-forget RPC call without dropping `Call` (which would send `Cancel`).
    pub fn call_detached(
        &self,
        actor: &str,
        method: &str,
        args: Vec<Value>,
        cx: &App,
    ) {
        if let Some(call) = self.call(actor, method, args) {
            cx.background_spawn(async move {
                let _ = call.await;
            })
            .detach();
        }
    }

    /// How long activating `id` took, while this host runs.
    pub(crate) fn activation(&self, id: &str) -> Option<&Activation> {
        self.activation.get(&id.to_lowercase())
    }

    pub(crate) fn set_activation(&mut self, id: &str, activation: Activation) {
        self.activation.insert(id.to_lowercase(), activation);
    }

    pub(crate) fn runtime_errors(&self, id: &str) -> &[String] {
        self.runtime_errors.get(&id.to_lowercase()).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn add_runtime_error(&mut self, id: &str, message: String) {
        self.runtime_errors.entry(id.to_lowercase()).or_default().push(message);
    }

    /// True when the running host has started activating `id`.
    pub(crate) fn has_started(&self, id: &str) -> bool {
        let id = id.to_lowercase();
        self.host_extensions.contains_key(&id) && (self.activated.contains(&id) || self.activation.contains_key(&id))
    }

    /// True when the running host was given `id`.
    pub(crate) fn hosts(&self, id: &str) -> bool {
        self.host_extensions.contains_key(&id.to_lowercase())
    }

    fn forget_activations(&mut self) {
        self.activated.clear();
        self.activation.clear();
        self.runtime_errors.clear();
    }

    /// The host has started activating `id`, so it can't be removed without a restart.
    pub fn mark_activated(&mut self, id: &str) {
        self.activated.insert(id.to_lowercase());
    }

    pub fn is_started(&self) -> bool {
        self.state != HostState::Stopped
    }

    /// True when the host runs a version of `id` that is disabled, uninstalled or replaced.
    pub fn needs_restart(&self, id: &str, cx: &App) -> bool {
        let id = id.to_lowercase();
        self.activated.contains(&id)
            && code_extensions(cx)
                .iter()
                .find(|e| e.id.to_lowercase() == id)
                .map(|e| &e.dir)
                != self.host_extensions.get(&id)
    }

    /// Code-OSS `_deltaExtensions`: tells the running host what was added and removed. What it has
    /// activated stays until a restart.
    pub fn sync_extensions(&mut self, cx: &mut Context<Self>) {
        let desired = code_extensions(cx);
        match self.state {
            // Sent once the host is ready.
            HostState::Starting => return,
            HostState::Stopped => {
                for event in self.requested.clone() {
                    self.fire(&event, cx);
                }
                self.check_workspace_contains(&desired, cx);
                return;
            }
            HostState::Running => {}
        }
        let wanted: HashMap<String, &ExtDesc> =
            desired.iter().map(|e| (e.id.to_lowercase(), e)).collect();
        let removed: Vec<String> = self
            .host_extensions
            .iter()
            .filter(|(id, dir)| {
                !self.activated.contains(*id) && wanted.get(*id).map(|e| &e.dir) != Some(*dir)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in &removed {
            self.host_extensions.remove(id);
        }
        let added: Vec<ExtDesc> = desired
            .iter()
            .filter(|e| !self.host_extensions.contains_key(&e.id.to_lowercase()))
            .cloned()
            .collect();
        if removed.is_empty() && added.is_empty() {
            return;
        }
        for ext in &added {
            self.host_extensions.insert(ext.id.to_lowercase(), ext.dir.clone());
        }
        self.delta_version += 1;
        let delta = extensions_delta(self.delta_version, &added, &removed);
        self.call_detached("ExtHostExtensionService", "$deltaExtensions", vec![delta], cx);

        // Code-OSS `_activateAddedExtensionIfNeeded`.
        let mut events: Vec<String> = Vec::new();
        for event in added.iter().flat_map(|e| activation::activation_events(&e.manifest)) {
            if (event == "*" || event == "onStartupFinished" || self.requested.contains(&event))
                && !events.contains(&event)
            {
                events.push(event);
            }
        }
        for event in events {
            self.send_activate_by_event(&event, cx);
        }
        self.check_workspace_contains(&added, cx);
    }

    /// Lists the folder's files when one of `exts` waits for a `workspaceContains:` match.
    fn check_workspace_contains(&mut self, exts: &[ExtDesc], cx: &mut Context<Self>) {
        let waits = exts.iter().any(|e| {
            activation::activation_events(&e.manifest)
                .iter()
                .any(|ev| ev.starts_with("workspaceContains:"))
        });
        if let Some(root) = self.folder.clone().filter(|_| waits) {
            self.scan_workspace_contains(root, cx);
        }
    }

    /// Matches `workspaceContains:` against the files of `root`, listed off the UI thread.
    pub(crate) fn scan_workspace_contains(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let files = cx
                .background_spawn(async move {
                    let cancel = std::sync::atomic::AtomicBool::new(false);
                    let mut list = edoctsur_search::list_files(
                        &root,
                        &edoctsur_search::SearchOptions::default(),
                        &cancel,
                    );
                    list.truncate(20_000);
                    list
                })
                .await;
            let _ = this.update(cx, |s, cx| s.fire_workspace_contains(&files, cx));
        })
        .detach();
    }

    /// Fires an activation event. Starts the host lazily if any code extension listens to it.
    pub fn fire(&mut self, event: &str, cx: &mut Context<Self>) {
        // Remembered for extensions added later and for the next host (Code-OSS
        // `_allRequestedActivateEvents`).
        if !self.requested.iter().any(|e| e == event) {
            self.requested.push(event.to_owned());
        }
        let exts = code_extensions(cx);
        if activation::matching(&exts, event).is_empty() {
            return;
        }
        match self.state {
            HostState::Running => self.send_activate_by_event(event, cx),
            // Sent once the host is ready.
            HostState::Starting => {}
            HostState::Stopped => self.start_host(cx),
        }
    }

    /// Evaluates `workspaceContains:` patterns against folder-relative file paths and fires matching events.
    pub fn fire_workspace_contains(&mut self, files: &[PathBuf], cx: &mut Context<Self>) {
        if files.is_empty() {
            return;
        }
        let exts = code_extensions(cx);
        let matched_ids = activation::workspace_contains(&exts, files);
        if matched_ids.is_empty() {
            return;
        }
        let mut events = Vec::new();
        for ext in &exts {
            if !matched_ids.contains(&ext.id) {
                continue;
            }
            for ev in activation::activation_events(&ext.manifest) {
                if ev.starts_with("workspaceContains:") && !events.contains(&ev) {
                    // Verify this specific pattern matched.
                    let probe = ExtDesc {
                        id: ext.id.clone(),
                        dir: ext.dir.clone(),
                        manifest: json!({
                            "main": "./x.js",
                            "activationEvents": [ev],
                        }),
                        builtin: ext.builtin,
                    };
                    if !activation::workspace_contains(&[probe], files).is_empty() {
                        events.push(ev);
                    }
                }
            }
        }
        for ev in events {
            self.fire(&ev, cx);
        }
    }

    pub fn on_window_focus_changed(&self, focused: bool, cx: &App) {
        self.call_detached(
            "ExtHostWindow",
            "$onDidChangeWindowFocus",
            vec![json!(focused)],
            cx,
        );
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.stop_current();
        self.clear_ext_diagnostics(cx);
        self.missing_notified = false;
        self.start_host(cx);
    }

    pub fn terminate(&mut self) {
        self.stop_current();
        self.storage.flush_now();
    }

    fn stop_current(&mut self) {
        self.generation += 1;
        self.state = HostState::Stopped;
        self.host_extensions.clear();
        self.forget_activations();
        self.last_configuration_data = None;
        self._event_task = None;
        self.documents.reset_host_state();
        self.commands.reset_host_state();
        self.decorations.clear();
        self.providers.clear();
        self.status.clear();
        self.quick_open.clear();
        self.profiler.on_host_stopped();
        if let Some(handle) = self.handle.take() {
            handle.terminate();
        }
    }

    fn current_configuration_data(&self, cx: &App) -> Value {
        let contribs = cx
            .try_global::<ContributionsGlobal>()
            .map(|g| g.0.clone())
            .unwrap_or_default();
        let user = cx
            .try_global::<UserSettingsJson>()
            .map(|g| Value::Object(g.0.clone()))
            .unwrap_or_else(load_user_settings_json);
        let workspace = self.folder.as_deref().and_then(|f| {
            let text = std::fs::read_to_string(f.join(".vscode").join("settings.json")).ok()?;
            Some(parse_settings_json(&text))
        });
        let policy = cx.try_global::<crate::policy::PolicyValues>().map(|p| p.as_json());
        configuration::init_data_with_policy(
            &contribs,
            &user,
            workspace.as_ref(),
            self.folder.as_deref(),
            policy.as_ref(),
        )
    }

    /// Recomputes configuration data and sends `$acceptConfigurationChanged` if anything changed.
    pub fn notify_configuration_changed(&mut self, cx: &mut Context<Self>) {
        if !self.is_running() {
            return;
        }
        let next = self.current_configuration_data(cx);
        let diff = match &self.last_configuration_data {
            Some(prev) => configuration::change(prev, &next),
            None => configuration::change(&json!({}), &next),
        };
        if configuration::is_empty_change(&diff) {
            return;
        }
        self.last_configuration_data = Some(next.clone());
        self.call_detached(
            "ExtHostConfiguration",
            "$acceptConfigurationChanged",
            vec![next, diff],
            cx,
        );
    }

    fn workspace_desc(&self) -> Option<WorkspaceDesc> {
        self.folder.as_ref().map(|folder| {
            let name = folder
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("workspace")
                .to_owned();
            WorkspaceDesc {
                id: workspace_id(folder),
                name,
                folder: folder.clone(),
            }
        })
    }

    fn start_host(&mut self, cx: &mut Context<Self>) {
        let exts = code_extensions(cx);
        let ws = self.workspace_desc();
        let global_storage = self.data_dir.join("globalStorage");
        let workspace_storage = ws
            .as_ref()
            .map(|w| self.data_dir.join("workspaceStorage").join(&w.id));
        let logs = session_logs(&self.data_dir.join("logs")).join("exthost");
        let _ = std::fs::create_dir_all(&global_storage);
        if let Some(ref ws_dir) = workspace_storage {
            let _ = std::fs::create_dir_all(ws_dir);
        }
        let _ = std::fs::create_dir_all(&logs);

        self.host_extensions = exts
            .iter()
            .map(|e| (e.id.to_lowercase(), e.dir.clone()))
            .collect();
        self.forget_activations();
        self.delta_version = 1;

        let data = init_data(&InitParams {
            extensions: exts,
            workspace: ws,
            global_storage,
            workspace_storage,
            logs,
            parent_pid: std::process::id(),
        });

        let cfg = HostConfig {
            node: PathBuf::from("node"),
            code_oss: PathBuf::new(),
            init_data: data,
            inspect_port: self.profiler.claim_fixed_port(),
        };

        match (self.starter)(cfg) {
            Ok((handle, rx)) => {
                self.generation += 1;
                let gen_id = self.generation;
                self.state = HostState::Starting;
                self.handle = Some(handle);
                self._event_task = Some(cx.spawn(async move |this, cx| {
                    while let Ok(ev) = rx.recv().await {
                        if let HostEvent::Request(req) = ev {
                            // Route outside `this.update` so MainThread services (storage, commands,
                            // output, etc.) can freely read/update `ExtHostService` without re-entrancy.
                            let info = this.read_with(cx, |svc, _| {
                                if svc.generation != gen_id {
                                    None
                                } else {
                                    Some((svc.handle.clone(), svc.workbench.clone()))
                                }
                            });
                            let Ok(Some((handle, workbench))) = info else {
                                break;
                            };
                            let req_id = req.req;
                            let routed = if let Some((win, weak_wb)) = workbench {
                                win.update(cx, |_, window, cx| {
                                    weak_wb
                                        .update(cx, |wb, cx| router::route(req, wb, window, cx))
                                        .ok()
                                })
                                .ok()
                                .flatten()
                                .unwrap_or_else(|| {
                                    router::Routed::Now(Err("workbench unavailable".to_owned()))
                                })
                            } else {
                                router::Routed::Now(Err("workbench unavailable".to_owned()))
                            };
                            if let (Some(handle), router::Routed::Now(res)) = (handle, routed) {
                                handle.reply(req_id, res);
                            }
                            continue;
                        }
                        let cont = this.update(cx, |svc, cx| {
                            if svc.generation != gen_id {
                                return false;
                            }
                            svc.handle_event(ev, cx);
                            svc.generation == gen_id
                        });
                        if !matches!(cont, Ok(true)) {
                            break;
                        }
                    }
                }));
            }
            Err(err) => {
                self.state = HostState::Stopped;
                self.handle_start_error(err, cx);
            }
        }
    }

    fn handle_start_error(&mut self, err: StartError, cx: &mut Context<Self>) {
        let msg = match err {
            StartError::NodeNotFound => {
                "Extensions that run code need Node.js on PATH. Install Node.js, then restart edoctsur."
                    .to_owned()
            }
            StartError::CodeOssNotFound => {
                "The extension host isn't built. Run tools/exthost/fetch-code-oss.sh, or set EDOCTSUR_CODE_OSS."
                    .to_owned()
            }
            StartError::Io(e) => format!("Failed to start extension host: {e}"),
        };
        output::append_exthost(cx, &msg);
        if !self.missing_notified {
            self.missing_notified = true;
            self.notify_workbench(Severity::Warning, msg, Vec::new(), cx);
        }
    }

    fn handle_event(&mut self, ev: HostEvent, cx: &mut Context<Self>) {
        match ev {
            HostEvent::Ready => {
                self.state = HostState::Running;
                self.run_startup_sequence(cx);
                self.profile_after_restart(cx);
            }
            HostEvent::InspectPort(info) => {
                self.on_inspect_port(info, cx);
            }
            HostEvent::ResponsiveStateChanged { responsive } => {
                self.on_responsive_state_changed(responsive, cx);
            }
            HostEvent::Request(_) | HostEvent::Cancel { .. } => {}
            HostEvent::Exited { code, stderr_tail } => {
                self.handle_exited(code, stderr_tail, cx);
            }
        }
    }

    fn run_startup_sequence(&mut self, cx: &mut Context<Self>) {
        let ws_val = self
            .workspace_desc()
            .as_ref()
            .map(workspace_dto)
            .unwrap_or(Value::Null);
        // 1. ExtHostWorkspace.$initializeWorkspace(workspace_dto(folder) | null, true)
        self.call_detached(
            "ExtHostWorkspace",
            "$initializeWorkspace",
            vec![ws_val, json!(true)],
            cx,
        );
        // 2. ExtHostConfiguration.$initializeConfiguration
        let cfg_data = self.current_configuration_data(cx);
        self.last_configuration_data = Some(cfg_data.clone());
        self.call_detached(
            "ExtHostConfiguration",
            "$initializeConfiguration",
            vec![cfg_data],
            cx,
        );
        // 3. ExtHostDocumentsAndEditors.$acceptDocumentsAndEditorsDelta
        let active_id = self
            .workbench
            .as_ref()
            .and_then(|(_, weak_wb)| weak_wb.upgrade())
            .and_then(|wb| wb.read(cx).area.active_view().map(documents::editor_id));
        let initial_delta = self.documents.build_initial_delta(active_id, cx);
        self.call_detached(
            "ExtHostDocumentsAndEditors",
            "$acceptDocumentsAndEditorsDelta",
            vec![initial_delta],
            cx,
        );
        // 4. What changed while the host was starting, so that nothing removed gets activated.
        self.sync_extensions(cx);
        // 5. The activation events so far, in order. `*` is left to the host, which activates it
        // itself (`autoStart`) as a startup activation; asking first would win that race.
        for ev in self.requested.iter().filter(|e| *e != "*") {
            self.send_activate_by_event(ev, cx);
        }
        // Forward any pre-existing non-exthost diagnostics (e.g. from LSP servers).
        let existing_uris = cx
            .try_global::<crate::lsp::LanguageServersGlobal>()
            .map(|g| {
                g.0.read(cx)
                    .diagnostics()
                    .uris_excluding_owners(self.diagnostics.active_owners())
            })
            .unwrap_or_default();
        if !existing_uris.is_empty() {
            let entries = diagnostics::build_markers_change_payload(
                &existing_uris,
                self.diagnostics.active_owners(),
                cx,
            );
            if !entries.is_empty() {
                self.call_detached(
                    "ExtHostDiagnostics",
                    "$acceptMarkersChange",
                    vec![Value::Array(entries)],
                    cx,
                );
            }
        }
    }

    fn send_activate_by_event(&self, event: &str, cx: &App) {
        // Code-OSS activates `workspaceContains:` matches with `startup: true`, which
        // `$activateByEvent` can't say.
        if event.starts_with("workspaceContains:") {
            for id in activation::matching(&code_extensions(cx), event) {
                let extension = json!({"value": id, "_lower": id.to_lowercase()});
                let reason = json!({"startup": true, "extensionId": extension, "activationEvent": event});
                self.call_detached("ExtHostExtensionService", "$activate", vec![extension, reason], cx);
            }
            return;
        }
        self.call_detached(
            "ExtHostExtensionService",
            "$activateByEvent",
            vec![json!(event), json!(0)],
            cx,
        );
    }

    fn handle_exited(&mut self, code: Option<i32>, stderr_tail: String, cx: &mut Context<Self>) {
        self.state = HostState::Stopped;
        self.handle = None;
        self.host_extensions.clear();
        self.forget_activations();
        self.last_configuration_data = None;
        self._event_task = None;
        self.documents.reset_host_state();
        self.commands.reset_host_state();
        self.decorations.clear();
        self.providers.clear();
        self.clear_ext_diagnostics(cx);
        if let Some((_, wb)) = self.workbench.clone() {
            let _ = wb.update(cx, |wb, cx| decorations::clear_editors(wb, cx));
        }
        self.status.clear();
        self.quick_open.clear();
        self.profiler.on_host_stopped();

        let code_str = code.map_or_else(|| "unknown".to_owned(), |c| c.to_string());
        output::append_exthost(
            cx,
            &format!("Extension host terminated unexpectedly. Code: {code_str}"),
        );
        let trimmed_stderr = stderr_tail.trim();
        if !trimmed_stderr.is_empty() {
            output::append_exthost(cx, trimmed_stderr);
        }

        if code == Some(55) {
            self.notify_workbench(
                Severity::Error,
                "Extension host cannot start: version mismatch.".to_owned(),
                Vec::new(),
                cx,
            );
            return;
        }

        let now = Instant::now();
        self.crash_tracker.register_crash(now);
        if self.crash_tracker.should_automatically_restart(now) {
            self.status_message_workbench(
                "The extension host terminated unexpectedly. Restarting...".to_owned(),
                AUTO_RESTART_STATUS_DURATION,
                cx,
            );
            self.start_host(cx);
        } else {
            let restart_action = NotificationAction {
                id: "workbench.action.restartExtensionHost",
                label: "Restart Extension Host".to_owned(),
                run: Rc::new(|wb, window, cx| {
                    wb.run_command("workbench.action.restartExtensionHost", window, cx);
                }),
            };
            let bisect_action = NotificationAction {
                id: "extension.bisect.start",
                label: "Start Extension Bisect".to_owned(),
                run: Rc::new(|wb, window, cx| wb.start_bisect(window, cx)),
            };
            self.notify_workbench(
                Severity::Error,
                "Extension host terminated unexpectedly 3 times within the last 5 minutes."
                    .to_owned(),
                vec![bisect_action, restart_action],
                cx,
            );
        }
    }

    fn notify_workbench(
        &self,
        severity: Severity,
        message: String,
        actions: Vec<NotificationAction>,
        cx: &mut App,
    ) {
        if let Some((win, weak_wb)) = self.workbench.clone() {
            let _ = win.update(cx, |_, window, cx| {
                let _ = weak_wb.update(cx, |wb, cx| {
                    wb.notify(severity, message, actions, window, cx);
                });
            });
        }
    }

/// Runs a command from outside the workbench (e.g. a code action's command), like the palette does.
    pub fn execute_command(this: &Entity<Self>, id: String, args: Vec<Value>, cx: &mut App) {
        if let Some((win, weak_wb)) = this.read(cx).workbench.clone() {
            let _ = win.update(cx, |_, window, cx| {
                let _ = weak_wb.update(cx, |wb, cx| {
                    commands::execute_and_notify(&id, args, wb, window, cx);
                });
            });
        }
    }

    fn status_message_workbench(&self, message: String, hide_after: Duration, cx: &mut App) {
        if let Some((win, weak_wb)) = self.workbench.clone() {
            let _ = win.update(cx, |_, _window, cx| {
                let _ = weak_wb.update(cx, |wb, cx| {
                    wb.status_message(message, hide_after, cx);
                });
            });
        }
    }
}

impl Default for ExtHostService {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::exthost::output::EXTENSION_HOST_CHANNEL;
    use crate::scale::UiScale;
    use edoctsur_exthost::host::{FakeHost, FakeHostCmd, Reply, Request};
    use edoctsur_exthost::uri::file_uri;
    use edoctsur_extensions::Extension;
    use edoctsur_theme::Theme;
    use gpui::{TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    fn load_dark_2026() -> Theme {
        Theme::load(
            &crate::resources::resources_dir()
                .join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap()
    }

    /// A temp folder holding the manifest's `main` file, so the extension counts as runnable.
    fn fixture_dir(id: &str, manifest: &Value) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("edoctsur-wb-ext-{}", std::process::id())).join(id);
        if let Some(main) = manifest.get("main").and_then(Value::as_str) {
            let file = dir.join(main);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "").unwrap();
        }
        dir
    }

    fn ext(id: &str, manifest: Value) -> Extension {
        Extension {
            id: id.to_owned(),
            dir: fixture_dir(id, &manifest),
            builtin: false,
            manifest,
        }
    }

    fn code_ext(id: &str, events: &[&str]) -> Extension {
        ext(
            id,
            json!({
                "name": id,
                "publisher": "acme",
                "version": "1.0.0",
                "main": "./out/ext.js",
                "activationEvents": events,
            }),
        )
    }

    fn setup(
        cx: &mut TestAppContext,
        exts: Vec<Extension>,
        folder: Option<PathBuf>,
        svc: ExtHostService,
    ) -> (
        Entity<ExtHostService>,
        Entity<OutputChannels>,
        Entity<Workbench>,
        &mut VisualTestContext,
    ) {
        let oc = cx.new(|_| OutputChannels::new());
        let eh = cx.new(|_| svc);
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(load_dark_2026()));
            cx.set_global(UiScale(1.0));
            cx.set_global(ExtensionsGlobal(exts));
            cx.set_global(OutputChannelsGlobal(oc.clone()));
            cx.set_global(ExtHostGlobal(eh.clone()));
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(folder, window, cx));
        vcx.run_until_parked();
        (eh, oc, wb, vcx)
    }

    fn drain_calls(host: &mut FakeHost) -> Vec<(String, String, Vec<Value>)> {
        let mut out = Vec::new();
        while let Some(cmd) = host.try_recv() {
            if let FakeHostCmd::Call {
                actor,
                method,
                args,
                reply,
                ..
            } = cmd
            {
                reply.send(Ok(Reply::Empty));
                out.push((actor, method, args));
            }
        }
        out
    }

    #[gpui::test]
    fn no_code_extensions_never_starts(cx: &mut TestAppContext) {
        let starts = Arc::new(AtomicUsize::new(0));
        let starts_c = starts.clone();
        let svc = ExtHostService::with_starter(move |_| {
            starts_c.fetch_add(1, Ordering::SeqCst);
            let (h, rx, _fake) = HostHandle::fake();
            Ok((h, rx))
        });

        // A built-in copied for its grammar keeps `main` and `*` but ships no JS (Code-OSS git-base).
        let no_js = Extension {
            id: "acme.grammar-only".into(),
            dir: std::env::temp_dir().join("edoctsur-wb-ext-missing-main"),
            builtin: true,
            manifest: json!({ "name": "grammar-only", "publisher": "acme", "main": "./out/extension.js", "activationEvents": ["*"] }),
        };
        let declarative = vec![
            ext(
                "acme.theme",
                json!({
                    "name": "theme",
                    "publisher": "acme",
                    "contributes": { "themes": [{ "label": "Warm", "path": "./t.json" }] }
                }),
            ),
            no_js,
        ];

        let (eh, _, _, vcx) = setup(cx, declarative, None, svc);
        eh.update(vcx, |s, cx| {
            s.fire("*", cx);
            s.fire("onStartupFinished", cx);
            s.fire("onLanguage:rust", cx);
        });
        vcx.run_until_parked();
        assert_eq!(starts.load(Ordering::SeqCst), 0);
        assert!(!eh.read_with(vcx, |s, _| s.is_running()));
    }

    #[gpui::test]
    fn first_matching_event_starts_once(cx: &mut TestAppContext) {
        let starts = Arc::new(AtomicUsize::new(0));
        let starts_c = starts.clone();
        let fakes: Rc<RefCell<Vec<FakeHost>>> = Rc::new(RefCell::new(Vec::new()));
        let fakes_c = fakes.clone();
        let svc = ExtHostService::with_starter(move |_| {
            starts_c.fetch_add(1, Ordering::SeqCst);
            let (h, rx, fake) = HostHandle::fake();
            fakes_c.borrow_mut().push(fake);
            Ok((h, rx))
        });

        let exts = vec![
            code_ext("acme.one", &["onLanguage:rust"]),
            code_ext("acme.two", &["onCommand:acme.run"]),
        ];
        let (eh, _, _, vcx) = setup(cx, exts, None, svc);

        eh.update(vcx, |s, cx| {
            s.fire("onLanguage:rust", cx);
            s.fire("onCommand:acme.run", cx);
        });
        vcx.run_until_parked();
        assert_eq!(starts.load(Ordering::SeqCst), 1);

        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        assert!(eh.read_with(vcx, |s, _| s.is_running()));

        let calls = drain_calls(&mut fakes.borrow_mut()[0]);
        let activations: Vec<_> = calls
            .iter()
            .filter(|(a, m, _)| a == "ExtHostExtensionService" && m == "$activateByEvent")
            .map(|(_, _, args)| args.clone())
            .collect();
        assert_eq!(
            activations,
            vec![
                vec![json!("onLanguage:rust"), json!(0)],
                vec![json!("onCommand:acme.run"), json!(0)],
            ]
        );
    }

    #[gpui::test]
    fn startup_sequence(cx: &mut TestAppContext) {
        let fakes: Rc<RefCell<Vec<FakeHost>>> = Rc::new(RefCell::new(Vec::new()));
        let fakes_c = fakes.clone();
        let svc = ExtHostService::with_starter(move |_| {
            let (h, rx, fake) = HostHandle::fake();
            fakes_c.borrow_mut().push(fake);
            Ok((h, rx))
        });

        let folder = PathBuf::from("C:/fixture/demo");
        let exts = vec![code_ext("acme.eager", &["*"]), code_ext("acme.Has", &["workspaceContains:marker.txt"])];
        let (eh, _, _, vcx) = setup(cx, exts, Some(folder.clone()), svc);

        eh.update(vcx, |s, cx| {
            s.fire("*", cx);
            s.fire("workspaceContains:marker.txt", cx);
        });
        vcx.run_until_parked();
        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();

        let calls = drain_calls(&mut fakes.borrow_mut()[0]);
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0].0, "ExtHostWorkspace");
        assert_eq!(calls[0].1, "$initializeWorkspace");
        assert_eq!(calls[0].2[0]["name"], "demo");
        assert_eq!(calls[0].2[1], json!(true));

        assert_eq!(calls[1].0, "ExtHostConfiguration");
        assert_eq!(calls[1].1, "$initializeConfiguration");
        for key in [
            "defaults",
            "policy",
            "application",
            "userLocal",
            "userRemote",
            "workspace",
        ] {
            assert!(calls[1].2[0].get(key).is_some(), "missing config model {key}");
        }

        assert_eq!(calls[2].0, "ExtHostDocumentsAndEditors");
        assert_eq!(calls[2].1, "$acceptDocumentsAndEditorsDelta");

        // `*` is the host's own (`autoStart`), and `workspaceContains:` is a startup activation
        // there; `$activateByEvent` would report both as `startup: false`.
        assert_eq!(calls[3].0, "ExtHostExtensionService");
        assert_eq!(calls[3].1, "$activate");
        let id = json!({"value": "acme.Has", "_lower": "acme.has"});
        let reason = json!({"startup": true, "extensionId": id, "activationEvent": "workspaceContains:marker.txt"});
        assert_eq!(calls[3].2, vec![id, reason]);
    }

    #[gpui::test]
    fn unknown_actor_gets_not_implemented(cx: &mut TestAppContext) {
        let fakes: Rc<RefCell<Vec<FakeHost>>> = Rc::new(RefCell::new(Vec::new()));
        let fakes_c = fakes.clone();
        let svc = ExtHostService::with_starter(move |_| {
            let (h, rx, fake) = HostHandle::fake();
            fakes_c.borrow_mut().push(fake);
            Ok((h, rx))
        });

        let exts = vec![code_ext("acme.eager", &["*"])];
        let (eh, oc, _, vcx) = setup(cx, exts, None, svc);
        eh.update(vcx, |s, cx| s.fire("*", cx));
        vcx.run_until_parked();

        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        let _ = drain_calls(&mut fakes.borrow_mut()[0]);

        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 42,
            actor: "MainThreadTreeViews",
            method: "$registerTreeViewDataProvider".into(),
            args: vec![],
            buffers: vec![],
        }));
        vcx.run_until_parked();

        let expected = "not implemented: MainThreadTreeViews.$registerTreeViewDataProvider";
        let cmd = fakes.borrow_mut()[0]
            .try_recv()
            .expect("expected reply command");
        match cmd {
            FakeHostCmd::Reply { req, res } => {
                assert_eq!(req, 42);
                assert_eq!(res, Err(expected.to_owned()));
            }
            _ => panic!("expected FakeHostCmd::Reply"),
        }

        let lines = oc.read_with(vcx, |c, _| c.lines(EXTENSION_HOST_CHANNEL).to_vec());
        assert!(
            lines.iter().any(|l| l == expected),
            "expected {expected:?} in Extension Host channel, got {lines:?}"
        );
    }

    #[gpui::test]
    fn crash_auto_restarts_below_limit(cx: &mut TestAppContext) {
        let starts = Arc::new(AtomicUsize::new(0));
        let starts_c = starts.clone();
        let fakes: Rc<RefCell<Vec<FakeHost>>> = Rc::new(RefCell::new(Vec::new()));
        let fakes_c = fakes.clone();
        let svc = ExtHostService::with_starter(move |_| {
            starts_c.fetch_add(1, Ordering::SeqCst);
            let (h, rx, fake) = HostHandle::fake();
            fakes_c.borrow_mut().push(fake);
            Ok((h, rx))
        });

        let exts = vec![code_ext("acme.eager", &["*"])];
        let (eh, oc, wb, vcx) = setup(cx, exts, None, svc);
        eh.update(vcx, |s, cx| s.fire("*", cx));
        vcx.run_until_parked();
        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        let _ = drain_calls(&mut fakes.borrow_mut()[0]);

        // Crash 1 -> auto-restarts with 5s status message and no notification.
        fakes.borrow()[0].send_event(HostEvent::Exited {
            code: Some(1),
            stderr_tail: "fatal error line".into(),
        });
        vcx.run_until_parked();

        assert_eq!(starts.load(Ordering::SeqCst), 2);
        assert_eq!(
            wb.read_with(vcx, |wb, _| wb.status_message.clone()).as_deref(),
            Some("The extension host terminated unexpectedly. Restarting...")
        );
        assert!(wb.read_with(vcx, |wb, _| wb.notifications.items.is_empty()));

        // Extension Host output channel shows exit code and stderr tail.
        let lines = oc.read_with(vcx, |c, _| c.lines(EXTENSION_HOST_CHANNEL).to_vec());
        assert!(lines.iter().any(|l| l.contains('1')));
        assert!(lines.iter().any(|l| l.contains("fatal error line")));

        // Second host reaches Ready -> startup sequence runs again.
        fakes.borrow()[1].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        let calls = drain_calls(&mut fakes.borrow_mut()[1]);
        assert!(calls.len() >= 3);
        assert_eq!(calls[0].0, "ExtHostWorkspace");
        assert_eq!(calls[1].0, "ExtHostConfiguration");
        assert_eq!(calls[2].0, "ExtHostDocumentsAndEditors");

        // Status message clears after 5 s.
        vcx.background_executor.advance_clock(Duration::from_secs(5));
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.status_message.is_none()));
    }

    #[gpui::test]
    fn third_crash_in_5_minutes_prompts(cx: &mut TestAppContext) {
        let starts = Arc::new(AtomicUsize::new(0));
        let starts_c = starts.clone();
        let fakes: Rc<RefCell<Vec<FakeHost>>> = Rc::new(RefCell::new(Vec::new()));
        let fakes_c = fakes.clone();
        let svc = ExtHostService::with_starter(move |_| {
            starts_c.fetch_add(1, Ordering::SeqCst);
            let (h, rx, fake) = HostHandle::fake();
            fakes_c.borrow_mut().push(fake);
            Ok((h, rx))
        });

        let exts = vec![code_ext("acme.eager", &["*"])];
        let (eh, _, wb, vcx) = setup(cx, exts, None, svc);
        eh.update(vcx, |s, cx| s.fire("*", cx));
        vcx.run_until_parked();

        // Crash 1 & 2 auto-restart.
        for i in 0..2 {
            fakes.borrow()[i].send_event(HostEvent::Exited {
                code: Some(1),
                stderr_tail: String::new(),
            });
            vcx.run_until_parked();
        }
        assert_eq!(starts.load(Ordering::SeqCst), 3);
        assert!(wb.read_with(vcx, |wb, _| wb.notifications.items.is_empty()));

        // Crash 3 does NOT auto-restart and shows one Error notification with "Start Extension Bisect" and "Restart Extension Host".
        fakes.borrow()[2].send_event(HostEvent::Exited {
            code: Some(1),
            stderr_tail: String::new(),
        });
        vcx.run_until_parked();

        assert_eq!(starts.load(Ordering::SeqCst), 3);
        assert!(!eh.read_with(vcx, |s, _| s.is_running()));
        wb.read_with(vcx, |wb, _| {
            assert_eq!(wb.notifications.items.len(), 1);
            let n = &wb.notifications.items[0];
            assert_eq!(n.severity, Severity::Error);
            assert_eq!(
                n.message,
                "Extension host terminated unexpectedly 3 times within the last 5 minutes."
            );
            let labels: Vec<&str> = n.actions.iter().map(|a| a.label.as_str()).collect();
            assert_eq!(labels, ["Start Extension Bisect", "Restart Extension Host"]);
        });
    }

    #[gpui::test]
    fn missing_node_or_code_oss_notifies_once(cx: &mut TestAppContext) {
        // Case 1: NodeNotFound
        {
            let svc = ExtHostService::with_starter(|_| Err(StartError::NodeNotFound));
            let exts = vec![code_ext("acme.eager", &["*", "onStartupFinished"])];
            let (eh, _, wb, vcx) = setup(cx, exts, None, svc);

            eh.update(vcx, |s, cx| {
                s.fire("*", cx);
                s.fire("onStartupFinished", cx);
            });
            vcx.run_until_parked();

            wb.read_with(vcx, |wb, _| {
                assert_eq!(wb.notifications.items.len(), 1);
                let n = &wb.notifications.items[0];
                assert_eq!(n.severity, Severity::Warning);
                assert_eq!(
                    n.message,
                    "Extensions that run code need Node.js on PATH. Install Node.js, then restart edoctsur."
                );
            });
        }

        // Case 2: CodeOssNotFound
        {
            let svc = ExtHostService::with_starter(|_| Err(StartError::CodeOssNotFound));
            let exts = vec![code_ext("acme.eager", &["*", "onStartupFinished"])];
            let (eh, _, wb, vcx) = setup(cx, exts, None, svc);

            eh.update(vcx, |s, cx| {
                s.fire("*", cx);
                s.fire("onStartupFinished", cx);
            });
            vcx.run_until_parked();

            wb.read_with(vcx, |wb, _| {
                assert_eq!(wb.notifications.items.len(), 1);
                let n = &wb.notifications.items[0];
                assert_eq!(n.severity, Severity::Warning);
                assert_eq!(
                    n.message,
                    "The extension host isn't built. Run tools/exthost/fetch-code-oss.sh, or set EDOCTSUR_CODE_OSS."
                );
            });
        }
    }

    #[gpui::test]
    fn storage_roundtrip(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_path_buf();
        let folder = PathBuf::from("C:/fixture/ws-storage");
        let ws_id = workspace_id(&folder);

        let fakes: Rc<RefCell<Vec<FakeHost>>> = Rc::new(RefCell::new(Vec::new()));
        let fakes_c = fakes.clone();
        let svc = ExtHostService::with_starter(move |_| {
            let (h, rx, fake) = HostHandle::fake();
            fakes_c.borrow_mut().push(fake);
            Ok((h, rx))
        })
        .with_data_dir(data_dir.clone());

        let exts = vec![code_ext("acme.eager", &["*"])];
        let (eh, _, _, vcx) = setup(cx, exts, Some(folder), svc);
        eh.update(vcx, |s, cx| s.fire("*", cx));
        vcx.run_until_parked();
        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        let _ = drain_calls(&mut fakes.borrow_mut()[0]);

        // Set global (shared=true) and workspace (shared=false) values.
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 1,
            actor: "MainThreadStorage",
            method: "$setValue".into(),
            args: vec![json!(true), json!("a.b"), json!({"x": 1})],
            buffers: vec![],
        }));
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 2,
            actor: "MainThreadStorage",
            method: "$setValue".into(),
            args: vec![json!(false), json!("a.b"), json!({"w": 2})],
            buffers: vec![],
        }));
        vcx.run_until_parked();

        // Advance clock by 500ms debounce so atomic writes land on disk.
        vcx.background_executor
            .advance_clock(Duration::from_millis(500));
        vcx.run_until_parked();

        // Read back via $initializeExtensionStorage.
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 3,
            actor: "MainThreadStorage",
            method: "$initializeExtensionStorage".into(),
            args: vec![json!(true), json!("a.b")],
            buffers: vec![],
        }));
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 4,
            actor: "MainThreadStorage",
            method: "$initializeExtensionStorage".into(),
            args: vec![json!(false), json!("a.b")],
            buffers: vec![],
        }));
        vcx.run_until_parked();

        let mut replies = Vec::new();
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Reply { req, res } = cmd {
                replies.push((req, res));
            }
        }
        let r3 = replies.iter().find(|(r, _)| *r == 3).unwrap();
        let r4 = replies.iter().find(|(r, _)| *r == 4).unwrap();
        match &r3.1 {
            Ok(Reply::Json(Value::String(raw))) => {
                assert_eq!(serde_json::from_str::<Value>(raw).unwrap(), json!({"x": 1}));
            }
            other => panic!("unexpected global reply: {other:?}"),
        }
        match &r4.1 {
            Ok(Reply::Json(Value::String(raw))) => {
                assert_eq!(serde_json::from_str::<Value>(raw).unwrap(), json!({"w": 2}));
            }
            other => panic!("unexpected workspace reply: {other:?}"),
        }

        // Verify separate files on disk.
        let global_file = data_dir.join("globalStorage").join("state.json");
        let ws_file = data_dir
            .join("workspaceStorage")
            .join(&ws_id)
            .join("state.json");
        let global_json: Value =
            serde_json::from_str(&std::fs::read_to_string(&global_file).unwrap()).unwrap();
        let ws_json: Value =
            serde_json::from_str(&std::fs::read_to_string(&ws_file).unwrap()).unwrap();
        assert_eq!(global_json["a.b"], json!({"x": 1}));
        assert_eq!(ws_json["a.b"], json!({"w": 2}));
    }

    #[gpui::test]
    fn output_channel_and_lifecycle_actors(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("ext.log");
        std::fs::write(&log_path, "first line\nsecond line\n").unwrap();

        let captured_fakes: Arc<Mutex<Vec<FakeHost>>> = Arc::new(Mutex::new(Vec::new()));
        let fakes_c = captured_fakes.clone();
        let svc = ExtHostService::with_starter(move |_| {
            let (h, rx, fake) = HostHandle::fake();
            fakes_c.lock().unwrap().push(fake);
            Ok((h, rx))
        });

        let exts = vec![code_ext("acme.eager", &["*"])];
        let (eh, oc, wb, vcx) = setup(cx, exts, None, svc);
        eh.update(vcx, |s, cx| s.fire("*", cx));
        vcx.run_until_parked();
        captured_fakes.lock().unwrap()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        let _ = drain_calls(&mut captured_fakes.lock().unwrap()[0]);

        // 1. $getInitialState & $getTools & $onExtensionActivationError
        {
            let guard = captured_fakes.lock().unwrap();
            guard[0].send_event(HostEvent::Request(Request {
                req: 10,
                actor: "MainThreadWindow",
                method: "$getInitialState".into(),
                args: vec![],
                buffers: vec![],
            }));
            guard[0].send_event(HostEvent::Request(Request {
                req: 11,
                actor: "MainThreadChatSkills",
                method: "$getTools".into(),
                args: vec![],
                buffers: vec![],
            }));
            guard[0].send_event(HostEvent::Request(Request {
                req: 12,
                actor: "MainThreadExtensionService",
                method: "$onExtensionActivationError".into(),
                args: vec![
                    json!({"value": "acme.broken"}),
                    json!({"message": "boom"}),
                    Value::Null,
                ],
                buffers: vec![],
            }));
            guard[0].send_event(HostEvent::Request(Request {
                req: 13,
                actor: "MainThreadOutputService",
                method: "$register".into(),
                args: vec![
                    json!("My Ext"),
                    file_uri(&log_path),
                    Value::Null,
                    json!("acme.eager"),
                ],
                buffers: vec![],
            }));
        }
        vcx.run_until_parked();

        let mut ch_id = String::new();
        while let Some(cmd) = captured_fakes.lock().unwrap()[0].try_recv() {
            if let FakeHostCmd::Reply { req, res } = cmd {
                match req {
                    10 => {
                        let Ok(Reply::Json(v)) = res else {
                            panic!("expected json");
                        };
                        assert!(v.get("isFocused").is_some());
                        assert_eq!(v["isActive"], json!(true));
                    }
                    11 => assert_eq!(res, Ok(Reply::Json(json!([])))),
                    12 => assert_eq!(res, Ok(Reply::Empty)),
                    13 => {
                        let Ok(Reply::Json(Value::String(id))) = res else {
                            panic!("expected channel id");
                        };
                        ch_id = id;
                    }
                    _ => {}
                }
            }
        }
        assert!(!ch_id.is_empty());

        let eh_lines = oc.read_with(vcx, |c, _| c.lines(EXTENSION_HOST_CHANNEL).to_vec());
        assert!(
            eh_lines
                .iter()
                .any(|l| l == "Activating extension 'acme.broken' failed: boom")
        );

        // 2. $update (Append=1), $reveal, $close, $dispose
        {
            let guard = captured_fakes.lock().unwrap();
            guard[0].send_event(HostEvent::Request(Request {
                req: 14,
                actor: "MainThreadOutputService",
                method: "$update".into(),
                args: vec![json!(ch_id), json!(1)],
                buffers: vec![],
            }));
            guard[0].send_event(HostEvent::Request(Request {
                req: 15,
                actor: "MainThreadOutputService",
                method: "$reveal".into(),
                args: vec![json!(ch_id), json!(true)],
                buffers: vec![],
            }));
        }
        vcx.run_until_parked();

        assert_eq!(
            oc.read_with(vcx, |c, _| c.lines(&ch_id).to_vec()),
            vec!["first line", "second line"]
        );
        assert_eq!(oc.read_with(vcx, |c, _| c.active_id().to_owned()), ch_id);
        assert!(wb.read_with(vcx, |wb, _| wb.layout.panel_visible && wb.panel_tab == 1));

        // Append more to log file and re-update.
        std::fs::write(&log_path, "first line\nsecond line\nthird line\n").unwrap();
        captured_fakes.lock().unwrap()[0].send_event(HostEvent::Request(Request {
            req: 16,
            actor: "MainThreadOutputService",
            method: "$update".into(),
            args: vec![json!(ch_id), json!(1)],
            buffers: vec![],
        }));
        vcx.run_until_parked();
        assert_eq!(
            oc.read_with(vcx, |c, _| c.lines(&ch_id).to_vec()),
            vec!["first line", "second line", "third line"]
        );

        // $close hides panel; $dispose removes channel.
        {
            let guard = captured_fakes.lock().unwrap();
            guard[0].send_event(HostEvent::Request(Request {
                req: 17,
                actor: "MainThreadOutputService",
                method: "$close".into(),
                args: vec![json!(ch_id)],
                buffers: vec![],
            }));
            guard[0].send_event(HostEvent::Request(Request {
                req: 18,
                actor: "MainThreadOutputService",
                method: "$dispose".into(),
                args: vec![json!(ch_id)],
                buffers: vec![],
            }));
        }
        vcx.run_until_parked();
        assert!(!wb.read_with(vcx, |wb, _| wb.layout.panel_visible));
        assert_eq!(
            oc.read_with(vcx, |c, _| c.active_id().to_owned()),
            EXTENSION_HOST_CHANNEL
        );
    }
}
