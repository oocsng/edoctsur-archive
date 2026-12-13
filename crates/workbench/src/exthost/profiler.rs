//! Extension host CPU profiler service and unresponsive-host auto-profiler.
//! Matches Code-OSS `extensionProfileService.ts`, `extensionsAutoProfiler.ts`,
//! `runtimeExtensionsEditor.ts`, and `debugExtensionHostAction.ts`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use edoctsur_exthost::profiler::{
    BlockingSession, ExtensionHostProfile, ExtensionLocation, InspectInfo, V8Profile,
    analyse_by_location, distill, rewrite_absolute_paths,
};
use gpui::{App, AppContext, ClipboardItem, Context, Window};

use super::{ExtHostGlobal, ExtHostService, HostState, code_extensions, output};
use crate::app::Workbench;
use crate::dialog::show_dialog;
use crate::notifications::{NotificationAction, Severity};

const DEFAULT_AUTO_PROFILE_WINDOW: Duration = Duration::from_secs(5);
const MAX_BLAMED_EXTENSIONS: usize = 3;
/// Code-OSS `enableInspectPort`: how long to wait for Node to report the inspector.
const ENABLE_INSPECT_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProfileSessionState {
    #[default]
    None,
    Starting,
    Running,
    Stopping,
}

pub struct ProfilerState {
    inspect: Option<InspectInfo>,
    /// Set by a restart for profiling or debugging (Code-OSS `--inspect-extensions=<port>`).
    fixed_port: Option<u16>,
    inspect_waiters: Vec<async_channel::Sender<()>>,
    state: ProfileSessionState,
    started_at: Option<Instant>,
    session: Option<BlockingSession>,
    last_profile: Option<ExtensionHostProfile>,
    last_profile_saved_to: Option<PathBuf>,
    unresponsive_profiles: HashMap<String, ExtensionHostProfile>,
    blamed_extensions: HashSet<String>,
    auto_cancel_tx: Option<async_channel::Sender<()>>,
    auto_profile_window: Duration,
    auto_save_dir: Option<PathBuf>,
    auto_saved_paths: Vec<PathBuf>,
    pending_start_after_restart: bool,
    _tick_task: Option<gpui::Task<()>>,
    _session_task: Option<gpui::Task<()>>,
    _auto_task: Option<gpui::Task<()>>,
}

impl Default for ProfilerState {
    fn default() -> Self {
        Self {
            inspect: None,
            fixed_port: None,
            inspect_waiters: Vec::new(),
            state: ProfileSessionState::None,
            started_at: None,
            session: None,
            last_profile: None,
            last_profile_saved_to: None,
            unresponsive_profiles: HashMap::new(),
            blamed_extensions: HashSet::new(),
            auto_cancel_tx: None,
            auto_profile_window: DEFAULT_AUTO_PROFILE_WINDOW,
            auto_save_dir: None,
            auto_saved_paths: Vec::new(),
            pending_start_after_restart: false,
            _tick_task: None,
            _session_task: None,
            _auto_task: None,
        }
    }
}

impl ProfilerState {
    pub fn state(&self) -> ProfileSessionState {
        self.state
    }

    pub fn is_running(&self) -> bool {
        self.state == ProfileSessionState::Running
    }

    /// The restart port, or another one while something still holds it (Code-OSS `_tryFindDebugPort`).
    pub(crate) fn claim_fixed_port(&mut self) -> Option<u16> {
        self.fixed_port = self.fixed_port.and_then(|p| free_port(p).or_else(|| free_port(0)));
        self.fixed_port
    }

    pub fn inspect_info(&self) -> Option<&InspectInfo> {
        self.inspect.as_ref()
    }

    pub fn last_profile(&self) -> Option<&ExtensionHostProfile> {
        self.last_profile.as_ref()
    }

    pub fn last_profile_saved_to(&self) -> Option<&Path> {
        self.last_profile_saved_to.as_deref()
    }

    pub fn is_unresponsive(&self, id: &str) -> bool {
        self.unresponsive_profiles.contains_key(&id.to_ascii_lowercase())
    }

    /// Status bar text matching `extensionProfileService.ts:91,100`.
    pub fn status_bar_text(&self) -> Option<String> {
        if self.state != ProfileSessionState::Running {
            return None;
        }
        let secs = self.started_at.map_or(0, |t| t.elapsed().as_secs());
        if secs == 0 {
            Some("Profiling Extension Host".to_owned())
        } else {
            Some(format!("Profiling Extension Host ({secs} sec)"))
        }
    }

    pub(crate) fn on_host_stopped(&mut self) {
        self.inspect = None;
        self.inspect_waiters.clear();
        self.state = ProfileSessionState::None;
        self.started_at = None;
        self.session = None;
        self.auto_cancel_tx = None;
        self._tick_task = None;
        self._session_task = None;
        self._auto_task = None;
    }

    fn set_last_profile(&mut self, profile: ExtensionHostProfile) {
        self.last_profile = Some(profile);
        self.last_profile_saved_to = None;
    }

    fn set_unresponsive_profile(&mut self, extension_id: &str, profile: ExtensionHostProfile) {
        self.unresponsive_profiles
            .insert(extension_id.to_ascii_lowercase(), profile.clone());
        self.set_last_profile(profile);
    }

    #[cfg(test)]
    pub(crate) fn set_auto_profile_config(&mut self, window: Duration, save_dir: PathBuf) {
        self.auto_profile_window = window;
        self.auto_save_dir = Some(save_dir);
    }

    #[cfg(test)]
    pub(crate) fn auto_saved_paths(&self) -> &[PathBuf] {
        &self.auto_saved_paths
    }
}

/// `port` if it can be listened on (`0`: any that can).
fn free_port(port: u16) -> Option<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).ok()?;
    Some(listener.local_addr().ok()?.port())
}

fn extension_locations(cx: &App) -> Vec<ExtensionLocation> {
    code_extensions(cx)
        .into_iter()
        .map(|e| ExtensionLocation { id: e.id, dir: e.dir })
        .collect()
}

fn extension_display_name(id: &str, cx: &App) -> String {
    let key = id.to_ascii_lowercase();
    code_extensions(cx)
        .into_iter()
        .find(|e| e.id.to_ascii_lowercase() == key)
        .and_then(|e| {
            e.manifest
                .get("displayName")
                .or_else(|| e.manifest.get("name"))
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| id.to_owned())
}

/// Formats `CPU-YYYYMMDDTHHMMSSZ.cpuprofile` matching `runtimeExtensionsEditor.ts:274`.
pub fn default_profile_filename() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (year, month, day, hour, min, sec) = unix_secs_to_utc(secs);
    format!("CPU-{year:04}{month:02}{day:02}T{hour:02}{min:02}{sec:02}Z.cpuprofile")
}

fn unix_secs_to_utc(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = (secs % 86_400) as u32;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = y + i64::from(m <= 2);
    (year, m, d, hour, min, sec)
}

fn auto_profile_filename() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!("exthost-{:06x}.cpuprofile", nanos & 0x00ff_ffff)
}

impl ExtHostService {
    pub fn profiler(&self) -> &ProfilerState {
        &self.profiler
    }

    pub fn profiler_mut(&mut self) -> &mut ProfilerState {
        &mut self.profiler
    }

    fn notify_ui(&self, cx: &mut App) {
        if let Some((win, weak_wb)) = self.workbench.clone() {
            let _ = win.update(cx, |_, _, cx| {
                let _ = weak_wb.update(cx, |_, cx| cx.notify());
            });
        }
    }

    pub(crate) fn on_inspect_port(&mut self, info: InspectInfo, cx: &mut Context<Self>) {
        let should_update = match &self.profiler.inspect {
            None => true,
            Some(prev) => prev.devtools_url.is_none() && info.devtools_url.is_some(),
        };
        if should_update {
            self.profiler.inspect = Some(info);
            self.notify_ui(cx);
        }
        for waiter in self.profiler.inspect_waiters.drain(..) {
            let _ = waiter.try_send(());
        }
        self.profile_after_restart(cx);
    }

    /// Where the host's inspector listens, opening it first when it is shut
    /// (Code-OSS `getInspectPorts(LocalProcess, true)`). It stays open until the host stops.
    pub(crate) fn enable_inspect_port(&mut self, cx: &mut Context<Self>) -> gpui::Task<Option<InspectInfo>> {
        if let Some(info) = &self.profiler.inspect {
            return gpui::Task::ready(Some(info.clone()));
        }
        let Some(handle) = &self.handle else {
            return gpui::Task::ready(None);
        };
        let (tx, rx) = async_channel::bounded(1);
        self.profiler.inspect_waiters.push(tx);
        handle.enable_inspect_port();
        let timeout = cx.background_executor().timer(ENABLE_INSPECT_TIMEOUT);
        cx.spawn(async move |this, cx| {
            futures_lite_race(timeout, rx.recv()).await;
            this.read_with(cx, |svc, _| svc.profiler.inspect.clone()).ok().flatten()
        })
    }

    pub(crate) fn profile_after_restart(&mut self, cx: &mut Context<Self>) {
        // Needs both: a fixed port is reported before Node listens on it, and `Ready` may lack a port.
        if self.state == HostState::Running
            && self.profiler.inspect.is_some()
            && std::mem::take(&mut self.profiler.pending_start_after_restart)
        {
            self.start_profiling(cx);
        }
    }

    /// Starts an extension host CPU profile (`extensionProfileService.ts:117-151`).
    /// Does nothing until the inspector is open ([`Self::enable_inspect_port`]).
    pub fn start_profiling(&mut self, cx: &mut Context<Self>) {
        if self.profiler.state != ProfileSessionState::None {
            return;
        }
        let Some(inspect) = self.profiler.inspect.clone() else {
            return;
        };

        self.profiler.state = ProfileSessionState::Starting;
        self.notify_ui(cx);

        self.profiler._session_task = Some(cx.spawn(async move |this, cx| {
            let started = cx
                .background_spawn(async move {
                    BlockingSession::start(&inspect.host, inspect.port, true)
                })
                .await;
            match started {
                Ok(session) => {
                    let _ = this.update(cx, |svc, cx| {
                        svc.profiler.session = Some(session);
                        svc.profiler.state = ProfileSessionState::Running;
                        svc.profiler.started_at = Some(Instant::now());
                        svc.profiler._tick_task = Some(cx.spawn(async move |this, cx| {
                            loop {
                                cx.background_executor().timer(Duration::from_secs(1)).await;
                                let keep = this
                                    .update(cx, |svc, cx| {
                                        if svc.profiler.state == ProfileSessionState::Running {
                                            svc.notify_ui(cx);
                                            true
                                        } else {
                                            false
                                        }
                                    })
                                    .unwrap_or(false);
                                if !keep {
                                    break;
                                }
                            }
                        }));
                        svc.notify_ui(cx);
                    });
                }
                Err(err) => {
                    let _ = this.update(cx, |svc, cx| {
                        output::append_exthost(cx, &format!("Failed to start extension host profile: {err}"));
                        svc.profiler.state = ProfileSessionState::None;
                        svc.notify_ui(cx);
                    });
                }
            }
        }));
    }

    /// Stops an active CPU profile (`extensionProfileService.ts:153-167`).
    pub fn stop_profiling(&mut self, cx: &mut Context<Self>) {
        if self.profiler.state != ProfileSessionState::Running {
            return;
        }
        let Some(session) = self.profiler.session.take() else {
            return;
        };
        self.profiler.state = ProfileSessionState::Stopping;
        self.profiler._tick_task = None;
        self.notify_ui(cx);

        self.profiler._session_task = Some(cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { session.stop() }).await;
            let _ = this.update(cx, |svc, cx| {
                match result {
                    Ok(v8_profile) => {
                        let exts = extension_locations(cx);
                        let distilled = distill(v8_profile, &exts);
                        svc.profiler.set_last_profile(distilled);
                    }
                    Err(err) => {
                        output::append_exthost(cx, &format!("Failed to stop extension host profile: {err}"));
                    }
                }
                svc.profiler.state = ProfileSessionState::None;
                svc.profiler.started_at = None;
                svc.notify_ui(cx);
            });
        }));
    }

    /// Saves the last recorded `.cpuprofile` to `path` (`runtimeExtensionsEditor.ts:285-303`).
    pub fn save_profile_to_path(&mut self, path: &Path, rewrite_pii: bool) -> std::io::Result<()> {
        let Some(profile) = self.profiler.last_profile.as_ref() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no extension host profile recorded",
            ));
        };
        let data = if rewrite_pii {
            rewrite_absolute_paths(&profile.raw_data, "piiRemoved")
        } else {
            profile.raw_data.clone()
        };
        let json = serde_json::to_string_pretty(&data)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        std::fs::write(path, json)?;
        self.profiler.last_profile_saved_to = Some(path.to_path_buf());
        Ok(())
    }

    /// Automatic profiling when the extension host becomes unresponsive (`extensionsAutoProfiler.ts`).
    pub(crate) fn on_responsive_state_changed(&mut self, responsive: bool, cx: &mut Context<Self>) {
        if responsive {
            if let Some(cancel_tx) = self.profiler.auto_cancel_tx.take() {
                let _ = cancel_tx.try_send(());
                output::append_exthost(
                    cx,
                    "UNRESPONSIVE extension host: received responsive event and cancelling profiling session",
                );
            }
            return;
        }

        if self.profiler.auto_cancel_tx.is_some() {
            return;
        }
        let port = self.enable_inspect_port(cx);

        let (cancel_tx, cancel_rx) = async_channel::bounded::<()>(1);
        self.profiler.auto_cancel_tx = Some(cancel_tx);
        let window_dur = self.profiler.auto_profile_window;

        self.profiler._auto_task = Some(cx.spawn(async move |this, cx| {
            // Fail silently if another party is already connected (`extensionsAutoProfiler.ts:104-110`).
            let started = match port.await {
                Some(inspect) => cx
                    .background_spawn(async move {
                        BlockingSession::start(&inspect.host, inspect.port, true).ok()
                    })
                    .await,
                None => None,
            };
            let Some(session) = started else {
                let _ = this.update(cx, |svc, _| {
                    svc.profiler.auto_cancel_tx = None;
                });
                return;
            };
            let _ = this.update(cx, |_, cx| {
                output::append_exthost(cx, "UNRESPONSIVE extension host: starting to profile NOW");
            });

            // Wait `window_dur` (5s) or until responsive again.
            let timer = cx.background_executor().timer(window_dur);
            let cancel = cancel_rx.recv();
            futures_lite_race(timer, cancel).await;

            let result = cx.background_spawn(async move { session.stop() }).await;
            let _ = this.update(cx, |svc, cx| {
                svc.profiler.auto_cancel_tx = None;
                if let Ok(v8_profile) = result {
                    svc.process_unresponsive_profile(v8_profile, cx);
                }
            });
        }));
    }

    fn process_unresponsive_profile(&mut self, v8_profile: V8Profile, cx: &mut Context<Self>) {
        let ext_locs = extension_locations(cx);
        let Some(analysis) = analyse_by_location(&v8_profile, &ext_locs) else {
            return;
        };
        let top_lower = analysis.top_category.to_ascii_lowercase();
        let is_known_ext = ext_locs
            .iter()
            .any(|e| e.id.to_ascii_lowercase() == top_lower);
        if !is_known_ext {
            return;
        }

        let distilled = distill(v8_profile, &ext_locs);
        let save_dir = self
            .profiler
            .auto_save_dir
            .clone()
            .unwrap_or_else(std::env::temp_dir);
        let save_path = save_dir.join(auto_profile_filename());
        if let Ok(json) = serde_json::to_string(&distilled.raw_data)
            && std::fs::write(&save_path, json).is_ok()
        {
            self.profiler.auto_saved_paths.push(save_path.clone());
            output::append_exthost(
                cx,
                &format!(
                    "UNRESPONSIVE extension host: '{}' took {:.1}% of {:.1}ms, saved PROFILE here: '{}'",
                    analysis.top_category,
                    analysis.top_percentage,
                    analysis.top_aggregated_us as f64 / 1000.0,
                    save_path.display(),
                ),
            );
        }

        self.profiler
            .set_unresponsive_profile(&top_lower, distilled);
        self.notify_ui(cx);

        if !analysis.exceeds_blame_threshold() {
            return;
        }
        if self.profiler.blamed_extensions.contains(&top_lower)
            || self.profiler.blamed_extensions.len() >= MAX_BLAMED_EXTENSIONS
        {
            return;
        }
        self.profiler.blamed_extensions.insert(top_lower.clone());

        let display_name = extension_display_name(&top_lower, cx);
        let show_action = NotificationAction {
            id: "workbench.action.showRuntimeExtensions",
            label: "Show Extensions".to_owned(),
            run: Rc::new(|wb, window, cx| {
                wb.open_running_extensions(window, cx);
            }),
        };
        self.notify_workbench(
            Severity::Warning,
            format!(
                "The extension '{display_name}' took a very long time to complete its last operation and it has prevented other extensions from running."
            ),
            vec![show_action],
            cx,
        );
    }
}

/// Polls two futures and completes as soon as either finishes.
async fn futures_lite_race<A: std::future::Future, B: std::future::Future>(a: A, b: B) {
    let mut a = std::pin::pin!(a);
    let mut b = std::pin::pin!(b);
    std::future::poll_fn(|cx| {
        if a.as_mut().poll(cx).is_ready() || b.as_mut().poll(cx).is_ready() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
}

impl Workbench {
    fn prompt_restart_for_inspector(
        &mut self,
        svc: gpui::Entity<ExtHostService>,
        message: &'static str,
        detail: &'static str,
        start_profile_after: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answer = show_dialog(
            self,
            Severity::Info,
            message.to_owned(),
            Some(detail.to_owned()),
            vec!["Restart".into(), "Cancel".into()],
            window,
            cx,
        );
        cx.spawn(async move |_, cx| {
            if answer.await == Some(0) {
                // Code-OSS relaunches with a random port; asking the OS gives one that is free.
                let port = free_port(0);
                svc.update(cx, |s, cx| {
                    s.profiler.fixed_port = port;
                    s.profiler.pending_start_after_restart = start_profile_after;
                    s.restart(cx);
                });
            }
        })
        .detach();
    }

    pub(crate) fn start_extension_host_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(svc) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) else {
            return;
        };
        if svc.read(cx).profiler().state() != ProfileSessionState::None {
            return;
        }
        let port = svc.update(cx, |s, cx| s.enable_inspect_port(cx));
        cx.spawn_in(window, async move |this, cx| {
            if port.await.is_some() {
                svc.update(cx, |s, cx| s.start_profiling(cx));
                return;
            }
            let _ = this.update_in(cx, |wb, window, cx| {
                wb.prompt_restart_for_inspector(
                    svc,
                    "Profile Extensions",
                    "In order to profile extensions a restart is required. Do you want to restart 'edoctsur' now?",
                    true,
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    pub(crate) fn stop_extension_host_profile(&mut self, cx: &mut Context<Self>) {
        if let Some(svc) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
            svc.update(cx, |s, cx| s.stop_profiling(cx));
        }
    }

    pub(crate) fn stop_extension_host_profile_and_show(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stop_extension_host_profile(cx);
        self.open_running_extensions(window, cx);
    }

    pub(crate) fn save_extension_host_profile(&mut self, cx: &mut Context<Self>) {
        let Some(svc) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) else {
            return;
        };
        if svc.read(cx).profiler().last_profile().is_none() {
            return;
        }
        let dir = self.folder.clone().unwrap_or_else(std::env::temp_dir);
        let default_name = default_profile_filename();
        let picked = cx.prompt_for_new_path(&dir, Some(&default_name));
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            svc.update(cx, |s, cx| {
                if let Err(err) = s.save_profile_to_path(&path, false) {
                    output::append_exthost(cx, &format!("Failed to save extension host profile: {err}"));
                }
            });
        })
        .detach();
    }

    /// "Debug Extension Host In New Window" (`debugExtensionHostAction.ts:113-146`). Like Code-OSS it
    /// does not open a shut inspector itself; it offers a restart with one.
    pub(crate) fn debug_extension_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(svc) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) else {
            return;
        };
        let inspect = svc.read(cx).profiler().inspect_info().cloned();
        let Some(inspect) = inspect else {
            self.prompt_restart_for_inspector(
                svc,
                "Debug Extensions",
                "In order to debug extensions a restart is required. Do you want to restart 'edoctsur' now?",
                false,
                window,
                cx,
            );
            return;
        };
        let url = inspect
            .devtools_url
            .clone()
            .unwrap_or_else(|| format!("ws://{}:{}", inspect.host, inspect.port));
        output::append_exthost(cx, &format!("Extension Host inspector listening on {url}"));
        let copy_url = url.clone();
        let copy_action = NotificationAction {
            id: "workbench.extensions.action.copyInspectorUrl",
            label: "Copy Inspector URL".to_owned(),
            run: Rc::new(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_url.clone()));
            }),
        };
        self.notify(
            Severity::Info,
            format!("Extension Host inspector listening on {}:{}", inspect.host, inspect.port),
            vec![copy_action],
            window,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::exthost::{Activation, ExtensionsGlobal, fixture_ext_dir};
    use crate::scale::UiScale;
    use edoctsur_exthost::host::{FakeHost, FakeHostCmd, HostEvent, HostHandle};
    use edoctsur_extensions::Extension;
    use edoctsur_theme::Theme;
    use gpui::{AppContext, TestAppContext, VisualTestContext};
    use serde_json::{Value, json};
    use std::cell::RefCell;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn load_dark_2026() -> Theme {
        Theme::load(
            &crate::resources::resources_dir()
                .join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap()
    }

    struct FakeInspectorServer {
        port: u16,
        stop: Arc<AtomicBool>,
    }

    impl Drop for FakeInspectorServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        }
    }

    impl FakeInspectorServer {
        fn start(profile: Value) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_flag = stop.clone();

            std::thread::spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    let Ok((mut stream, _)) = listener.accept() else { break };
                    if stop_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    let profile = profile.clone();
                    std::thread::spawn(move || {
                        let mut buf = [0u8; 4096];
                        let Ok(n) = stream.read(&mut buf) else { return };
                        if n == 0 {
                            return;
                        }
                        let req = String::from_utf8_lossy(&buf[..n]);
                        if req.starts_with("GET /json") {
                            let body = json!([{
                                "id": "target-1",
                                "type": "node",
                                "url": "file:///bootstrap-fork.js",
                                "webSocketDebuggerUrl": format!("ws://127.0.0.1:{port}/target-1")
                            }])
                            .to_string();
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            return;
                        }
                        if req.starts_with("GET /target-1") {
                            let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n";
                            if stream.write_all(resp.as_bytes()).is_err() {
                                return;
                            }
                            while let Some(text) = read_ws_frame(&mut stream) {
                                let Ok(msg) = serde_json::from_str::<Value>(&text) else { break };
                                let id = msg["id"].as_u64().unwrap_or(0);
                                let method = msg["method"].as_str().unwrap_or("");
                                let reply = if method == "Profiler.stop" {
                                    json!({"id": id, "result": {"profile": profile}})
                                } else {
                                    json!({"id": id, "result": {}})
                                };
                                if write_ws_frame(&mut stream, &reply.to_string()).is_err() {
                                    break;
                                }
                            }
                        }
                    });
                }
            });

            Self { port, stop }
        }
    }

    fn read_ws_frame(stream: &mut std::net::TcpStream) -> Option<String> {
        let mut hdr = [0u8; 2];
        stream.read_exact(&mut hdr).ok()?;
        if (hdr[0] & 0x0f) == 0x8 {
            return None;
        }
        let masked = (hdr[1] & 0x80) != 0;
        let mut len = (hdr[1] & 0x7f) as u64;
        if len == 126 {
            let mut ext = [0u8; 2];
            stream.read_exact(&mut ext).ok()?;
            len = u16::from_be_bytes(ext) as u64;
        } else if len == 127 {
            let mut ext = [0u8; 8];
            stream.read_exact(&mut ext).ok()?;
            len = u64::from_be_bytes(ext);
        }
        let mut mask = [0u8; 4];
        if masked {
            stream.read_exact(&mut mask).ok()?;
        }
        let mut payload = vec![0u8; len as usize];
        stream.read_exact(&mut payload).ok()?;
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        String::from_utf8(payload).ok()
    }

    fn write_ws_frame(stream: &mut std::net::TcpStream, text: &str) -> std::io::Result<()> {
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
        stream.write_all(&frame)
    }

    fn path_to_file_url(p: &Path) -> String {
        let s = p.to_string_lossy().replace('\\', "/");
        if s.starts_with('/') {
            format!("file://{s}")
        } else {
            format!("file:///{s}")
        }
    }

    type TestWorkbench<'a> = (
        gpui::Entity<Workbench>,
        &'a mut VisualTestContext,
        gpui::Entity<ExtHostService>,
        Rc<RefCell<Vec<FakeHost>>>,
    );

    thread_local! {
        /// `HostConfig::inspect_port` of every host started by this test.
        static STARTED_PORTS: RefCell<Vec<Option<u16>>> = const { RefCell::new(Vec::new()) };
    }

    fn enable_requests(fake: &mut FakeHost) -> usize {
        std::iter::from_fn(|| fake.try_recv())
            .filter(|c| matches!(c, FakeHostCmd::EnableInspectPort))
            .count()
    }

    fn inspect_port(port: u16) -> HostEvent {
        HostEvent::InspectPort(InspectInfo { host: "127.0.0.1".into(), port, devtools_url: None })
    }

    fn setup_workbench(cx: &mut TestAppContext, exts: Vec<Extension>) -> TestWorkbench<'_> {
        let fakes: Rc<RefCell<Vec<FakeHost>>> = Rc::new(RefCell::new(Vec::new()));
        let fakes_clone = fakes.clone();
        let svc = cx.update(|cx| {
            cx.set_global(ThemeGlobal(load_dark_2026()));
            cx.set_global(UiScale(1.0));
            cx.set_global(ExtensionsGlobal(exts));
            let svc = cx.new(|_| {
                ExtHostService::with_starter(move |cfg| {
                    STARTED_PORTS.with(|p| p.borrow_mut().push(cfg.inspect_port));
                    let (handle, rx, fake) = HostHandle::fake();
                    fakes_clone.borrow_mut().push(fake);
                    Ok((handle, rx))
                })
            });
            cx.set_global(ExtHostGlobal(svc.clone()));
            svc
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();
        (wb, vcx, svc, fakes)
    }

    fn make_ext(id: &str, display_name: &str) -> Extension {
        let dir = fixture_ext_dir(id);
        Extension {
            id: id.to_owned(),
            dir,
            manifest: json!({
                "name": id,
                "displayName": display_name,
                "version": "1.0.0",
                "main": "./out/ext.js",
                "activationEvents": ["*"],
            }),
            builtin: false,
        }
    }

    fn wait_until(vcx: &mut VisualTestContext, mut pred: impl FnMut(&mut VisualTestContext) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            vcx.run_until_parked();
            if pred(vcx) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for condition");
    }

    #[gpui::test]
    fn start_stop_and_save_extension_host_profile(cx: &mut TestAppContext) {
        let alpha = make_ext("acme.alpha", "Acme Alpha");
        let beta = make_ext("acme.beta", "Acme Beta");
        let alpha_url = path_to_file_url(&alpha.dir.join("out/ext.js"));
        let beta_url = path_to_file_url(&beta.dir.join("out/ext.js"));

        let raw_profile = json!({
            "startTime": 0,
            "endTime": 5500,
            "nodes": [
                { "id": 1, "callFrame": { "functionName": "(root)", "scriptId": "0", "url": "", "lineNumber": -1, "columnNumber": -1 }, "children": [2] },
                { "id": 2, "callFrame": { "functionName": "host", "scriptId": "1", "url": "file:///exthost/main.js", "lineNumber": 1, "columnNumber": 0 }, "children": [3, 4] },
                { "id": 3, "callFrame": { "functionName": "alphaWork", "scriptId": "2", "url": alpha_url, "lineNumber": 1, "columnNumber": 0 }, "children": [] },
                { "id": 4, "callFrame": { "functionName": "betaWork", "scriptId": "3", "url": beta_url, "lineNumber": 1, "columnNumber": 0 }, "children": [] }
            ],
            "samples": [3, 4],
            "timeDeltas": [1500, 4000]
        });
        let inspector = FakeInspectorServer::start(raw_profile);
        let (wb, vcx, svc, fakes) = setup_workbench(cx, vec![alpha, beta]);

        svc.update(vcx, |s, cx| s.fire("*", cx));
        fakes.borrow()[0].send_event(HostEvent::Ready);
        fakes.borrow()[0].send_event(HostEvent::InspectPort(InspectInfo {
            host: "127.0.0.1".into(),
            port: inspector.port,
            devtools_url: Some(format!(
                "devtools://devtools/bundled/js_app.html?v8only=true&ws=127.0.0.1:{}/target-1",
                inspector.port
            )),
        }));
        vcx.run_until_parked();

        svc.update(vcx, |s, _| {
            s.mark_activated("acme.alpha");
            s.set_activation("acme.alpha", Activation { load: 40, call: 10, startup: true, event: "*".into(), by: "acme.alpha".into() });
            s.mark_activated("acme.beta");
            s.set_activation("acme.beta", Activation { load: 5, call: 5, startup: true, event: "*".into(), by: "acme.beta".into() });
        });

        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.extensions.action.extensionHostProfile", window, cx);
        });
        wait_until(vcx, |vcx| {
            svc.read_with(vcx, |s, _| s.profiler().state() == ProfileSessionState::Running)
        });

        assert!(vcx.debug_bounds("status-bar-profiler").is_some(), "status bar profiler item should render");

        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.extensions.action.stopExtensionHostProfile", window, cx);
        });
        wait_until(vcx, |vcx| {
            svc.read_with(vcx, |s, _| {
                s.profiler().state() == ProfileSessionState::None
                    && s.profiler().last_profile().is_some()
            })
        });

        assert!(vcx.debug_bounds("status-bar-profiler").is_none(), "status bar item should hide after stop");

        // Open Running Extensions and verify profile column + sorting by profile time.
        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.action.showRuntimeExtensions", window, cx);
        });
        vcx.run_until_parked();

        let rows = wb.read_with(vcx, |wb, cx| {
            wb.running_extensions(cx)
                .into_iter()
                .map(|r| (r.id, r.profile_time))
                .collect::<Vec<_>>()
        });
        assert_eq!(
            rows,
            vec![
                ("acme.beta".to_string(), Some("Profile: 4.00ms".to_string())),
                ("acme.alpha".to_string(), Some("Profile: 1.50ms".to_string())),
            ]
        );
        // Code-OSS shows the profile actions in the editor title, not in the modal editor's title.
        assert!(vcx.debug_bounds("running-action-save-profile").is_none());
        wb.update_in(vcx, |wb, window, cx| {
            if wb.modal.is_some() {
                wb.move_modal_to_editor(window, cx);
            }
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("running-action-save-profile").is_some());
        assert!(vcx.debug_bounds("running-profile:acme.beta").is_some());

        // Save .cpuprofile to disk and verify valid JSON.
        let out_path = std::env::temp_dir().join(format!("edoctsur-test-{}.cpuprofile", std::process::id()));
        svc.update(vcx, |s, _| {
            s.save_profile_to_path(&out_path, false).unwrap();
        });
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&out_path).unwrap()).unwrap();
        assert_eq!(saved["samples"], json!([3, 4]));
        assert_eq!(
            svc.read_with(vcx, |s, _| s.profiler().last_profile_saved_to().map(Path::to_path_buf)),
            Some(out_path.clone())
        );
        let _ = std::fs::remove_file(&out_path);
    }

    #[gpui::test]
    fn status_bar_stop_command_stops_and_opens_running_extensions(cx: &mut TestAppContext) {
        let alpha = make_ext("acme.alpha", "Acme Alpha");
        let raw_profile = json!({
            "startTime": 0,
            "endTime": 1000,
            "nodes": [
                { "id": 1, "callFrame": { "functionName": "(root)", "scriptId": "0", "url": "", "lineNumber": -1, "columnNumber": -1 }, "children": [2] },
                { "id": 2, "callFrame": { "functionName": "(program)", "scriptId": "0", "url": "", "lineNumber": -1, "columnNumber": -1 }, "children": [] }
            ],
            "samples": [2],
            "timeDeltas": [1000]
        });
        let inspector = FakeInspectorServer::start(raw_profile);
        let (wb, vcx, svc, fakes) = setup_workbench(cx, vec![alpha]);

        svc.update(vcx, |s, cx| s.fire("*", cx));
        fakes.borrow()[0].send_event(HostEvent::Ready);
        fakes.borrow()[0].send_event(HostEvent::InspectPort(InspectInfo {
            host: "127.0.0.1".into(),
            port: inspector.port,
            devtools_url: None,
        }));
        vcx.run_until_parked();

        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.extensions.action.extensionHostProfile", window, cx);
        });
        wait_until(vcx, |vcx| {
            svc.read_with(vcx, |s, _| s.profiler().state() == ProfileSessionState::Running)
        });

        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.action.extensionHostProfiler.stop", window, cx);
        });
        wait_until(vcx, |vcx| {
            svc.read_with(vcx, |s, _| s.profiler().state() == ProfileSessionState::None)
        });
        assert!(vcx.debug_bounds("modal-editor").is_some(), "Running Extensions modal should open");
    }

    #[gpui::test]
    fn start_profile_without_inspect_port_prompts_restart(cx: &mut TestAppContext) {
        let (wb, vcx, _svc, _fakes) = setup_workbench(cx, Vec::new());

        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.extensions.action.extensionHostProfile", window, cx);
        });
        vcx.run_until_parked();

        let dialog_msg = wb.read_with(vcx, |wb, _| wb.dialog.as_ref().map(|d| d.message.clone()));
        assert_eq!(dialog_msg.as_deref(), Some("Profile Extensions"));
    }

    #[gpui::test]
    fn auto_profiler_blames_unresponsive_extension_and_notifies(cx: &mut TestAppContext) {
        let slow = make_ext("acme.slow", "Acme Slow");
        let slow_url = path_to_file_url(&slow.dir.join("out/ext.js"));

        let raw_profile = json!({
            "startTime": 0,
            "endTime": 5_500_000,
            "nodes": [
                { "id": 1, "callFrame": { "functionName": "(root)", "scriptId": "0", "url": "", "lineNumber": -1, "columnNumber": -1 }, "children": [2] },
                { "id": 2, "callFrame": { "functionName": "busyLoop", "scriptId": "1", "url": slow_url, "lineNumber": 1, "columnNumber": 0 }, "children": [] }
            ],
            "samples": [2, 2],
            "timeDeltas": [2_750_000, 2_750_000]
        });
        let inspector = FakeInspectorServer::start(raw_profile);
        let save_dir = std::env::temp_dir().join(format!("edoctsur-autoprof-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&save_dir);

        let (wb, vcx, svc, fakes) = setup_workbench(cx, vec![slow]);
        svc.update(vcx, |s, cx| {
            s.profiler_mut().set_auto_profile_config(Duration::from_millis(50), save_dir.clone());
            s.fire("*", cx);
        });
        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        assert_eq!(enable_requests(&mut fakes.borrow_mut()[0]), 0);

        fakes.borrow()[0].send_event(HostEvent::ResponsiveStateChanged { responsive: false });
        vcx.run_until_parked();
        assert_eq!(enable_requests(&mut fakes.borrow_mut()[0]), 1);
        fakes.borrow()[0].send_event(inspect_port(inspector.port));
        vcx.run_until_parked();
        vcx.executor().advance_clock(Duration::from_millis(60));
        vcx.run_until_parked();
        assert!(svc.read_with(vcx, |s, _| s.profiler().is_unresponsive("acme.slow")));

        let saved_paths = svc.read_with(vcx, |s, _| s.profiler().auto_saved_paths().to_vec());
        assert_eq!(saved_paths.len(), 1);
        assert!(saved_paths[0].is_file(), "auto-saved cpuprofile should exist on disk");

        let notifs: Vec<(String, Vec<String>)> = wb.read_with(vcx, |wb, _| {
            wb.notifications
                .items
                .iter()
                .map(|n| (n.message.clone(), n.actions.iter().map(|a| a.label.clone()).collect()))
                .collect()
        });
        assert_eq!(notifs.len(), 1);
        assert_eq!(
            notifs[0].0,
            "The extension 'Acme Slow' took a very long time to complete its last operation and it has prevented other extensions from running."
        );
        assert_eq!(notifs[0].1, vec!["Show Extensions"]);

        // Second unresponsive event for the same extension does not duplicate the notification.
        fakes.borrow()[0].send_event(HostEvent::ResponsiveStateChanged { responsive: false });
        vcx.run_until_parked();
        vcx.executor().advance_clock(Duration::from_millis(60));
        vcx.run_until_parked();
        assert_eq!(svc.read_with(vcx, |s, _| s.profiler().auto_saved_paths().len()), 2);
        let notif_count = wb.read_with(vcx, |wb, _| wb.notifications.items.len());
        assert_eq!(notif_count, 1, "each extension is blamed at most once");

        let _ = std::fs::remove_dir_all(&save_dir);
    }

    #[gpui::test]
    fn debug_extension_host_reports_inspector_port_or_prompts_restart(cx: &mut TestAppContext) {
        let alpha = make_ext("acme.alpha", "Acme Alpha");
        let (wb, vcx, svc, fakes) = setup_workbench(cx, vec![alpha]);

        // Without inspect port -> restart dialog.
        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.extensions.action.debugExtensionHost", window, cx);
        });
        vcx.run_until_parked();
        assert_eq!(
            wb.read_with(vcx, |wb, _| wb.dialog.as_ref().map(|d| d.message.clone())).as_deref(),
            Some("Debug Extensions")
        );
        wb.update(vcx, |wb, cx| {
            wb.dialog = None;
            cx.notify();
        });

        // With inspect port -> notification with inspector port.
        svc.update(vcx, |s, cx| s.fire("*", cx));
        fakes.borrow()[0].send_event(HostEvent::Ready);
        fakes.borrow()[0].send_event(HostEvent::InspectPort(InspectInfo {
            host: "127.0.0.1".into(),
            port: 9229,
            devtools_url: Some("devtools://devtools/bundled/js_app.html?v8only=true&ws=127.0.0.1:9229/abc".into()),
        }));
        vcx.run_until_parked();

        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.extensions.action.debugExtensionHost", window, cx);
        });
        vcx.run_until_parked();
        assert_eq!(enable_requests(&mut fakes.borrow_mut()[0]), 0);

        let messages: Vec<String> = wb.read_with(vcx, |wb, _| {
            wb.notifications.items.iter().map(|n| n.message.clone()).collect()
        });
        assert!(
            messages.iter().any(|m| m.contains("127.0.0.1:9229")),
            "expected inspector notification, got {messages:?}"
        );
    }

    #[gpui::test]
    fn profile_opens_the_inspector_on_demand(cx: &mut TestAppContext) {
        let raw_profile = json!({
            "startTime": 0,
            "endTime": 1000,
            "nodes": [{ "id": 1, "callFrame": { "functionName": "(root)", "scriptId": "0", "url": "", "lineNumber": -1, "columnNumber": -1 } }],
            "samples": [1],
            "timeDeltas": [1000]
        });
        let inspector = FakeInspectorServer::start(raw_profile);
        let (wb, vcx, svc, fakes) = setup_workbench(cx, vec![make_ext("acme.alpha", "Acme Alpha")]);
        svc.update(vcx, |s, cx| s.fire("*", cx));
        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        assert_eq!(STARTED_PORTS.with(|p| p.borrow().clone()), [None], "no inspector at startup");
        assert_eq!(enable_requests(&mut fakes.borrow_mut()[0]), 0);

        for round in 0..2 {
            wb.update_in(vcx, |wb, window, cx| {
                wb.run_command("workbench.extensions.action.extensionHostProfile", window, cx);
            });
            vcx.run_until_parked();
            // Code-OSS never closes the inspector, so only the first profile has to open it.
            assert_eq!(enable_requests(&mut fakes.borrow_mut()[0]), usize::from(round == 0));
            if round == 0 {
                fakes.borrow()[0].send_event(inspect_port(inspector.port));
            }
            wait_until(vcx, |vcx| svc.read_with(vcx, |s, _| s.profiler().is_running()));
            wb.update_in(vcx, |wb, window, cx| {
                wb.run_command("workbench.extensions.action.stopExtensionHostProfile", window, cx);
            });
            wait_until(vcx, |vcx| {
                svc.read_with(vcx, |s, _| s.profiler().state() == ProfileSessionState::None)
            });
        }
        assert!(wb.read_with(vcx, |wb, _| wb.dialog.is_none()));
    }

    #[gpui::test]
    fn inspector_that_never_opens_prompts_restart_with_a_fixed_port(cx: &mut TestAppContext) {
        let (wb, vcx, svc, fakes) = setup_workbench(cx, vec![make_ext("acme.alpha", "Acme Alpha")]);
        svc.update(vcx, |s, cx| s.fire("*", cx));
        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();

        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.extensions.action.extensionHostProfile", window, cx);
        });
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.dialog.is_none()), "waits for the inspector URL first");
        vcx.executor().advance_clock(Duration::from_millis(1100));
        vcx.run_until_parked();
        assert_eq!(
            wb.read_with(vcx, |wb, _| wb.dialog.as_ref().map(|d| d.message.clone())).as_deref(),
            Some("Profile Extensions")
        );

        let restart = vcx.debug_bounds("dialog-button:0").unwrap().center();
        vcx.simulate_click(restart, gpui::Modifiers::default());
        vcx.run_until_parked();
        let ports = STARTED_PORTS.with(|p| p.borrow().clone());
        assert_eq!(ports.len(), 2);
        assert!(ports[1].is_some_and(|p| p != 0), "restarted with --inspect: {ports:?}");

        // The profile that was asked for starts once the new host is up, whichever event comes first.
        let inspector = FakeInspectorServer::start(json!({ "nodes": [] }));
        fakes.borrow()[1].send_event(HostEvent::Ready);
        fakes.borrow()[1].send_event(inspect_port(inspector.port));
        wait_until(vcx, |vcx| svc.read_with(vcx, |s, _| s.profiler().is_running()));

        // A later restart moves off the port if something (the old host) still holds it.
        let _held = TcpListener::bind(("127.0.0.1", ports[1].unwrap())).unwrap();
        svc.update(vcx, |s, cx| s.restart(cx));
        let ports = STARTED_PORTS.with(|p| p.borrow().clone());
        assert!(ports[2].is_some_and(|p| p != 0) && ports[2] != ports[1], "{ports:?}");
    }
}
