//! Terminal view: PTY lifecycle, keyboard/IME input, mouse selection and scrollback.
use super::element::{LEFT_PADDING, SCROLLBAR_WIDTH, resolve_color};
use super::find::{FindHistory, TerminalFindWidget};
use super::shell_ui::{
    DECORATION_DEFAULT_DIMENSION, compute_sticky_scroll, decoration_scale, decoration_style,
    decoration_tooltip, navigate_command_scroll_offset,
};
use super::should_skip_shell;
use super::suggest::{
    LOADING_DELAY_MS, SuggestWidgetState, TerminalCompletionModel, acceptance_bytes,
};
use crate::app::ChordPending;
use crate::colors::{ThemeGlobal, color, color_or, hsla};
use crate::find_widget::{tooltip, tooltip_text};
use crate::icons::icon;
use crate::scale::ui_scale;
use crate::settings::{RightClick, TerminalSettings};
use edoctsur_terminal::completions::{
    Completion, CompletionRequest, complete_for_shell, shell_globals::SuggestShell,
};
use edoctsur_terminal::{
    Color, KeyMods, MouseEncoding, MouseProtocol, MouseReport, MouseReportAction,
    MouseReportButton, Profile, PromptInputModel, PromptInputState, Pty, PtyEvent, Screen,
    ShellTitleTracker, encode_key, encode_mouse, encode_paste, inject_shell_integration,
};
use gpui::{
    AnyElement, App, AsyncApp, Bounds, BoxShadow, ClipboardItem, Context, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Hsla, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    Render, ScrollDelta, ScrollEvent, Styled, UTF16Selection, WeakEntity, Window, canvas, deferred, div,
    point, prelude::*, px, size,
};
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Threshold for classifying a non-zero exit as a launch failure (`terminalProcessManager.ts:54`).
const ERROR_LAUNCH_THRESHOLD_MS: u64 = 500;

/// xterm.js `addon-webgl/src/CursorBlinkStateManager.ts:13`.
pub(super) const CURSOR_BLINK_INTERVAL: Duration = Duration::from_millis(600);
/// xterm.js `browser/renderer/shared/Constants.ts:12` (5 minutes).
pub(super) const CURSOR_BLINK_IDLE_TIMEOUT: Duration = Duration::from_millis(5 * 60 * 1000);

/// Cursor blink phase and idle-pause state (xterm.js `CursorBlinkStateManager.ts`).
#[derive(Clone, Copy, Debug)]
pub(super) struct CursorBlinkState {
    pub(super) restarted_at: Instant,
    pub(super) focused: bool,
}

impl CursorBlinkState {
    pub(super) fn new(now: Instant) -> Self {
        Self { restarted_at: now, focused: false }
    }

    pub(super) fn restart(&mut self, now: Instant) {
        self.restarted_at = now;
    }

    pub(super) fn set_focused(&mut self, focused: bool, now: Instant) {
        if focused && !self.focused {
            self.restarted_at = now;
        }
        self.focused = focused;
    }

    /// True while cursor should be painted (solid when disabled, unfocused, or after 5 min idle).
    pub(super) fn is_visible(&self, now: Instant, enabled: bool) -> bool {
        if !enabled || !self.focused {
            return true;
        }
        let elapsed = now.saturating_duration_since(self.restarted_at);
        if elapsed >= CURSOR_BLINK_IDLE_TIMEOUT {
            return true;
        }
        let interval = CURSOR_BLINK_INTERVAL.as_millis() as u64;
        ((elapsed.as_millis() as u64) / interval).is_multiple_of(2)
    }

    /// Time until the next blink toggle, or `None` if steady/unfocused/idle-stopped.
    pub(super) fn next_toggle(&self, now: Instant, enabled: bool) -> Option<Duration> {
        if !enabled || !self.focused {
            return None;
        }
        let elapsed = now.saturating_duration_since(self.restarted_at);
        if elapsed >= CURSOR_BLINK_IDLE_TIMEOUT {
            return None;
        }
        let interval = CURSOR_BLINK_INTERVAL.as_millis() as u64;
        let rem = interval - (elapsed.as_millis() as u64 % interval);
        Some(Duration::from_millis(rem.max(1)))
    }
}

pub(super) type ContrastCacheKey = ((u8, u8, u8), (u8, u8, u8), bool);

/// Events emitted by a `TerminalView` to its owning `Workbench`.
#[derive(Clone, Debug, PartialEq)]
pub enum TerminalEvent {
    Closed {
        id: u64,
        exit_message: Option<String>,
        failed_during_launch: bool,
        last_input_was_ctrl_d: bool,
    },
    Focused(u64),
    ShowCommandMenu {
        id: u64,
        command_index: usize,
        right_click: bool,
        position: Point<Pixels>,
    },
    WriteSetting {
        key: &'static str,
        value: serde_json::Value,
    },
    OpenSettings {
        query: &'static str,
    },
    ShowInitialHintMenu {
        id: u64,
        position: Point<Pixels>,
    },
    TaskOutputExited {
        id: u64,
        exit_code: Option<u32>,
    },
    TaskDiagnostics {
        id: u64,
        owner: String,
        diagnostics: HashMap<lsp_types::Uri, Vec<lsp_types::Diagnostic>>,
    },
    TaskCloseRequested(u64),
    StopVoice,
}

/// Parameters for launching or reusing a terminal for a workbench task.
pub struct TaskTerminalLaunch {
    pub title: String,
    pub icon: String,
    pub profile: Profile,
    pub cwd: PathBuf,
    pub command_line_display: String,
    pub echo_text: Option<String>,
    pub wait_on_exit: Option<String>,
    pub clear_on_reuse: bool,
    pub task_key: String,
    pub panel_kind: crate::tasks::PanelKind,
    pub collectors: Vec<crate::tasks::ProblemCollector>,
}

/// Code-OSS `src/vs/platform/terminal/common/terminalStrings.ts:21-34` (`formatMessageForTerminal`).
pub fn format_task_message(message: &str, exclude_leading_newline: bool) -> String {
    let mut out = String::new();
    if !exclude_leading_newline {
        out.push_str("\r\n");
    }
    out.push_str("\x1b[0m\x1b[7m * \x1b[0m ");
    out.push_str(message);
    out.push_str(" \x1b[0m\r\n");
    out
}

/// Returns the byte length of leading ANSI CSI/OSC sequences (e.g. ConPTY's initial clear-screen).
fn leading_csi_osc_len(bytes: &[u8]) -> usize {
    let mut i = 0;
    while i < bytes.len() && bytes[i] == 0x1b {
        if i + 1 >= bytes.len() {
            break;
        }
        match bytes[i + 1] {
            b'[' => {
                let mut j = i + 2;
                while j < bytes.len() && !(0x40..=0x7e).contains(&bytes[j]) {
                    j += 1;
                }
                if j >= bytes.len() {
                    break;
                }
                i = j + 1;
            }
            b']' => {
                let mut j = i + 2;
                let mut found = false;
                while j < bytes.len() {
                    if bytes[j] == 0x07 {
                        i = j + 1;
                        found = true;
                        break;
                    }
                    if bytes[j] == 0x1b && j + 1 < bytes.len() && bytes[j + 1] == b'\\' {
                        i = j + 2;
                        found = true;
                        break;
                    }
                    j += 1;
                }
                if !found {
                    break;
                }
            }
            _ => break,
        }
    }
    i
}

/// Code-OSS `terminalGroup.ts:24-25`: minimum split pane width and resize step in cells.
pub const SPLIT_PANE_MIN_SIZE: f32 = 80.0;
pub const RESIZE_PANE_CELL_COUNT: f32 = 4.0;
/// Code-OSS `terminalTabsList.ts:57-64` (`TerminalTabsListSizes`).
pub const TERMINAL_TABS_TAB_HEIGHT: f32 = 22.0;
pub const TERMINAL_TABS_NARROW_WIDTH: f32 = 46.0;
pub const TERMINAL_TABS_MIN_WIDE_WIDTH: f32 = 80.0;
pub const TERMINAL_TABS_DEFAULT_WIDTH: f32 = 120.0;
pub const TERMINAL_TABS_MIDPOINT_WIDTH: f32 = (TERMINAL_TABS_NARROW_WIDTH + TERMINAL_TABS_MIN_WIDE_WIDTH) / 2.0;
pub const TERMINAL_TABS_ACTIONBAR_MIN_WIDTH: f32 = 105.0;
pub const TERMINAL_TABS_MAX_WIDTH: f32 = 500.0;

/// One terminal instance: its screen buffer and optional live ConPTY process.
pub struct TerminalInstance {
    pub id: u64,
    pub title: String,
    pub icon: String,
    pub cwd: PathBuf,
    pub screen: Screen,
    pub pty: Option<Pty>,
}

/// One terminal group containing one or more side-by-side split panes.
pub struct TerminalGroup {
    pub panes: Vec<Entity<TerminalView>>,
    /// Relative widths of each pane, summing to 1.0.
    pub sizes: Vec<f32>,
    pub active_pane: usize,
}

impl TerminalGroup {
    pub fn single(view: Entity<TerminalView>) -> Self {
        Self { panes: vec![view], sizes: vec![1.0], active_pane: 0 }
    }

    pub fn equalize(&mut self) {
        let n = self.panes.len();
        self.sizes = if n == 0 { Vec::new() } else { vec![1.0 / n as f32; n] };
    }

    pub fn insert_after_active(&mut self, view: Entity<TerminalView>) {
        let insert_at = (self.active_pane + 1).min(self.panes.len());
        self.panes.insert(insert_at, view);
        self.active_pane = insert_at;
        self.equalize();
    }

    pub fn remove_pane(&mut self, index: usize) -> Option<Entity<TerminalView>> {
        if index >= self.panes.len() {
            return None;
        }
        let removed = self.panes.remove(index);
        if index < self.active_pane {
            self.active_pane -= 1;
        }
        self.active_pane = self.active_pane.min(self.panes.len().saturating_sub(1));
        self.equalize();
        Some(removed)
    }

    pub fn active_view(&self) -> Option<&Entity<TerminalView>> {
        self.panes.get(self.active_pane)
    }

    /// Resizes pane `index` horizontally by `amount_px` (clamped to `SPLIT_PANE_MIN_SIZE`).
    /// Source: Code-OSS `src/vs/workbench/contrib/terminal/browser/terminalGroup.ts:66-104`.
    pub fn resize_pane_px(sizes: &mut [f32], index: usize, total_width: f32, amount_px: f32, left: bool) {
        let n = sizes.len();
        if n <= 1 || index >= n || total_width <= 0.0 {
            return;
        }
        let is_sizing_end_pane = index != n - 1;
        let other = if is_sizing_end_pane { index + 1 } else { index - 1 };
        let mut amount = amount_px;
        if (is_sizing_end_pane && left) || (!is_sizing_end_pane && !left) {
            amount = -amount;
        }
        let cur_px = sizes[index] * total_width;
        let other_px = sizes[other] * total_width;
        let min_px = SPLIT_PANE_MIN_SIZE.min(total_width / n as f32);
        if cur_px + amount < min_px {
            amount = min_px - cur_px;
        } else if other_px - amount < min_px {
            amount = other_px - min_px;
        }
        sizes[index] = (cur_px + amount) / total_width;
        sizes[other] = (other_px - amount) / total_width;
    }

    /// Adjusts the boundary between `sash_idx` and `sash_idx + 1` by `delta_px`, clamped to `SPLIT_PANE_MIN_SIZE`.
    pub fn drag_sash_px(sizes: &mut [f32], sash_idx: usize, total_width: f32, delta_px: f32) {
        if sash_idx + 1 >= sizes.len() || total_width <= 0.0 {
            return;
        }
        let left_px = sizes[sash_idx] * total_width;
        let right_px = sizes[sash_idx + 1] * total_width;
        let min_px = SPLIT_PANE_MIN_SIZE.min((left_px + right_px) / 2.0);
        let new_left = (left_px + delta_px).clamp(min_px, (left_px + right_px - min_px).max(min_px));
        let new_right = (left_px + right_px - new_left).max(0.0);
        sizes[sash_idx] = new_left / total_width;
        sizes[sash_idx + 1] = new_right / total_width;
    }
}

/// All open terminal groups in the workbench panel.
pub struct Terminals {
    pub groups: Vec<TerminalGroup>,
    pub active_group: usize,
    /// Stays true after the last terminal closes, like VS Code's `terminalHasBeenCreated`.
    pub created: bool,
    /// Tabs list width in logical px (`TerminalTabsListSizes.DefaultWidth = 120`).
    pub tabs_width: f32,
    /// Last rendered split-pane container width in logical px (for resize commands/sash drags).
    pub pane_area_width: f32,
}

impl Default for Terminals {
    fn default() -> Self {
        Self {
            groups: Vec::new(),
            active_group: 0,
            created: false,
            tabs_width: TERMINAL_TABS_DEFAULT_WIDTH,
            pane_area_width: 800.0,
        }
    }
}

impl Terminals {
    pub fn group_count(&self) -> usize {
        self.groups.len()
    }

    pub fn instance_count(&self) -> usize {
        self.groups.iter().map(|g| g.panes.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    pub fn active_group(&self) -> Option<&TerminalGroup> {
        self.groups.get(self.active_group)
    }

    pub fn active_group_mut(&mut self) -> Option<&mut TerminalGroup> {
        self.groups.get_mut(self.active_group)
    }

    pub fn active_view(&self) -> Option<&Entity<TerminalView>> {
        self.active_group().and_then(TerminalGroup::active_view)
    }

    pub fn is_split(&self) -> bool {
        self.active_group().is_some_and(|g| g.panes.len() > 1)
    }

    pub fn all_views(&self) -> impl Iterator<Item = &Entity<TerminalView>> {
        self.groups.iter().flat_map(|g| g.panes.iter())
    }

    pub fn find_by_id(&self, id: u64, cx: &App) -> Option<(usize, usize)> {
        for (gi, g) in self.groups.iter().enumerate() {
            for (pi, v) in g.panes.iter().enumerate() {
                if v.read(cx).instance.id == id {
                    return Some((gi, pi));
                }
            }
        }
        None
    }

    pub fn push_group(&mut self, view: Entity<TerminalView>) {
        self.groups.push(TerminalGroup::single(view));
        self.active_group = self.groups.len() - 1;
        self.created = true;
    }

    /// Snaps `width` to narrow (`46`) below `63`, else clamps to `[80, 500]`.
    /// Source: Code-OSS `terminalTabsList.ts:57-65`.
    pub fn set_tabs_width(&mut self, width: f32) {
        self.tabs_width = if width < TERMINAL_TABS_MIDPOINT_WIDTH {
            TERMINAL_TABS_NARROW_WIDTH
        } else {
            width.clamp(TERMINAL_TABS_MIN_WIDE_WIDTH, TERMINAL_TABS_MAX_WIDTH)
        };
    }

    pub fn tabs_narrow(&self) -> bool {
        self.tabs_width < TERMINAL_TABS_MIDPOINT_WIDTH
    }
}

#[derive(Clone, Copy, Debug)]
struct DragState {
    anchor: (usize, u16),
    down_pos: Point<Pixels>,
    moved: bool,
}

#[cfg(test)]
pub(crate) type TestCompletionProvider = std::rc::Rc<dyn Fn(&CompletionRequest) -> Vec<Completion>>;

/// View owning a `TerminalInstance`, pumping PTY output, painting the grid and handling input.
pub struct TerminalView {
    pub instance: TerminalInstance,
    pub(super) focus: FocusHandle,
    pub(crate) settings: TerminalSettings,
    command_line: String,
    /// True until `ERROR_LAUNCH_THRESHOLD_MS` elapses (`terminalProcessManager.ts:416-420`).
    launching: bool,
    _launch_timer: Option<gpui::Task<()>>,
    /// Last bytes written to the PTY (`terminalInstance.ts:1788` `xterm.lastInputEvent`).
    last_input: Option<Vec<u8>>,
    _reader: Option<gpui::Task<()>>,
    _blink_task: Option<gpui::Task<()>>,
    pub(super) blink: CursorBlinkState,
    pub(super) last_cursor: (u16, u16),
    /// Per-(bg, fg, dim) contrast adjustment cache (xterm.js `TextureAtlas.ts:434-466`).
    pub(super) contrast_cache: HashMap<ContrastCacheKey, Option<edoctsur_theme::Rgba>>,
    title_tracker: ShellTitleTracker,
    suggest_shell: Option<SuggestShell>,
    shell_path: Option<PathBuf>,
    _title_check: Option<gpui::Task<()>>,
    _windows_recheck: Option<gpui::Task<()>>,
    /// Normalized selection `(start, end)` in buffer line indices and columns, end-exclusive.
    pub(super) selection: Option<((usize, u16), (usize, u16))>,
    drag: Option<DragState>,
    /// Last mouse report sent, for deduplicating motion in the same cell (MouseService.ts:520-525).
    last_mouse_report: Option<MouseReport>,
    /// Lines scrolled up from the bottom of the normal screen (0 = live bottom).
    pub(super) scroll_offset: usize,
    /// Wheel movement not yet worth a whole line (precision touchpads send fractions).
    scroll_accum: f32,
    /// Active IME composition text (drawn at cursor, not yet committed to shell).
    pub(super) marked_text: String,
    marked_selected: Range<usize>,
    /// Last painted canvas bounds and cell metrics for hit-testing and IME candidate bounds.
    pub(super) bounds: Bounds<Pixels>,
    pub(super) grid_top_offset: f32,
    pub(super) left_pad: f32,
    pub(super) cell_w: f32,
    pub(super) cell_h: f32,
    /// Terminal suggest widget state and pending request/loading tasks.
    pub(super) suggest: SuggestWidgetState,
    suggest_details_expanded: bool,
    suggest_request: Option<gpui::Task<()>>,
    suggest_loading_timer: Option<gpui::Task<()>>,
    suggest_request_seq: u64,
    suggest_request_on_next_sync: bool,
    is_pasting: bool,
    _paste_timer: Option<gpui::Task<()>>,
    last_prompt_input: PromptInputModel,
    pub(super) initial_hint_dismissed: bool,
    /// Cursor cell the initial hint was last shown at; it stays there without focus.
    pub(super) initial_hint_at: std::cell::Cell<Option<(u16, u16)>>,
    pub(super) find: Option<TerminalFindWidget>,
    pub(super) last_find_query: edoctsur_search::TextQuery,
    pub(super) find_history: FindHistory,
    /// Task terminal metadata (`terminalTaskSystem.ts`).
    pub(crate) is_task: bool,
    pub(crate) task_running: bool,
    pub(crate) task_waiting_for_key: bool,
    pub(crate) task_key: Option<String>,
    pub(crate) task_panel_kind: Option<crate::tasks::PanelKind>,
    task_wait_on_exit: Option<String>,
    /// Re-emitted after Windows ConPTY's initial clear-screen sequence so the echo line survives.
    task_pending_echo: Option<String>,
    task_collectors: Vec<crate::tasks::ProblemCollector>,
    pub(crate) voice: Option<super::voice::TerminalVoiceOverlay>,
    #[cfg(test)]
    pub(crate) test_writes: Option<Vec<Vec<u8>>>,
    #[cfg(test)]
    pub(crate) test_completion_provider: Option<TestCompletionProvider>,
    #[cfg(test)]
    pub(crate) test_completion_delay: Option<Duration>,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    fn from_parts(
        instance: TerminalInstance,
        focus: FocusHandle,
        settings: TerminalSettings,
        command_line: String,
        reader: Option<gpui::Task<()>>,
        initial_exe: &str,
    ) -> Self {
        let cursor = instance.screen.cursor();
        Self {
            instance,
            focus,
            settings,
            command_line,
            launching: false,
            _launch_timer: None,
            last_input: None,
            _reader: reader,
            _blink_task: None,
            blink: CursorBlinkState::new(Instant::now()),
            last_cursor: cursor,
            contrast_cache: HashMap::new(),
            title_tracker: ShellTitleTracker::new(initial_exe),
            suggest_shell: SuggestShell::from_executable(std::path::Path::new(initial_exe)),
            shell_path: None,
            _title_check: None,
            _windows_recheck: None,
            selection: None,
            drag: None,
            last_mouse_report: None,
            scroll_offset: 0,
            scroll_accum: 0.0,
            marked_text: String::new(),
            marked_selected: 0..0,
            bounds: Bounds::default(),
            grid_top_offset: 0.0,
            left_pad: LEFT_PADDING,
            cell_w: 8.4,
            cell_h: 14.0,
            suggest: SuggestWidgetState::Hidden,
            suggest_details_expanded: false,
            suggest_request: None,
            suggest_loading_timer: None,
            suggest_request_seq: 0,
            suggest_request_on_next_sync: false,
            is_pasting: false,
            _paste_timer: None,
            last_prompt_input: PromptInputModel::default(),
            initial_hint_dismissed: false,
            initial_hint_at: Default::default(),
            find: None,
            last_find_query: edoctsur_search::TextQuery::default(),
            find_history: FindHistory::default(),
            is_task: false,
            task_running: false,
            task_waiting_for_key: false,
            task_key: None,
            task_panel_kind: None,
            task_wait_on_exit: None,
            task_pending_echo: None,
            task_collectors: Vec::new(),
            voice: None,
            #[cfg(test)]
            test_writes: None,
            #[cfg(test)]
            test_completion_provider: None,
            #[cfg(test)]
            test_completion_delay: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn new_headless(id: u64, settings: &TerminalSettings, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<TerminalSettings>(|this, cx| {
            this.settings = cx.global::<TerminalSettings>().clone();
            cx.notify();
        })
        .detach();
        let mut view = Self::from_parts(
            TerminalInstance {
                id,
                title: "Test".to_string(),
                icon: "terminal".to_string(),
                cwd: PathBuf::from("."),
                screen: Screen::new(80, 24, settings.scrollback),
                pty: None,
            },
            cx.focus_handle(),
            settings.clone(),
            String::new(),
            None,
            "",
        );
        view.test_writes = Some(Vec::new());
        view
    }

    /// Spawns a ConPTY process and returns the live view, or a Code-OSS launch failure message.
    pub(crate) fn try_spawn(
        id: u64,
        profile: Option<Profile>,
        cwd: PathBuf,
        settings: &TerminalSettings,
        cx: &mut App,
    ) -> Result<Entity<Self>, String> {
        let Some(profile) = profile else {
            return Err(
                "The terminal process failed to launch: A native exception occurred during launch (Cannot create process, error code: 2)."
                    .to_string(),
            );
        };

        let title = profile.path.file_stem().map_or_else(|| profile.name.clone(), |s| s.to_string_lossy().into_owned());
        let profile_path = profile.path.clone();
        let initial_exe = profile
            .path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let icon = if profile.icon.is_empty() { "terminal".to_string() } else { profile.icon.clone() };
        let command_line = format_command_line(&profile);

        if !cwd.is_dir() {
            return Err(format!(
                "The terminal process failed to launch: Invalid starting directory \"{}\", review your terminal.integrated.cwd setting.",
                cwd.display()
            ));
        }

        let scripts_dir = crate::resources::resources_dir().join("terminal");
        let (spawn_profile, nonce) = match inject_shell_integration(
            &profile,
            &scripts_dir,
            settings.shell_integration_enabled,
        ) {
            Some(inj) => (inj.profile, Some(inj.nonce)),
            None => (profile, None),
        };

        let mut screen = Screen::new(80, 24, settings.scrollback);
        screen.set_nonce(nonce);
        match Pty::spawn(&spawn_profile, &cwd, screen.cols(), screen.rows()) {
            Ok((pty, rx)) => Ok(cx.new(|cx| {
                cx.observe_global::<TerminalSettings>(|this: &mut Self, cx| {
                    this.settings = cx.global::<TerminalSettings>().clone();
                    cx.notify();
                })
                .detach();

                let focus = cx.focus_handle();
                let reader = cx.spawn(async move |this: WeakEntity<TerminalView>, cx: &mut AsyncApp| {
                    while let Ok(first) = rx.recv().await {
                        let mut chunks = Vec::new();
                        let mut exited: Option<Option<u32>> = None;
                        match first {
                            PtyEvent::Output(bytes) => chunks.push(bytes),
                            PtyEvent::Exited(code) => exited = Some(code),
                        }
                        while let Ok(ev) = rx.try_recv() {
                            match ev {
                                PtyEvent::Output(bytes) => chunks.push(bytes),
                                PtyEvent::Exited(code) => exited = Some(code),
                            }
                        }
                        let updated = this.update(cx, |view, cx| {
                            view.apply_pty_events(chunks, exited, cx);
                        });
                        if updated.is_err() || exited.is_some() {
                            break;
                        }
                    }
                });
                let launch_timer = cx.spawn(async move |this: WeakEntity<TerminalView>, cx: &mut AsyncApp| {
                    cx.background_executor().timer(Duration::from_millis(ERROR_LAUNCH_THRESHOLD_MS)).await;
                    let _ = this.update(cx, |view, _| {
                        view.launching = false;
                    });
                });
                let mut view = Self::from_parts(
                    TerminalInstance { id, title, icon, cwd, screen, pty: Some(pty) },
                    focus,
                    settings.clone(),
                    command_line,
                    Some(reader),
                    &initial_exe,
                );
                view.shell_path = Some(profile_path);
                view.launching = true;
                view._launch_timer = Some(launch_timer);
                view.schedule_title_check(cx);
                view
            })),
            Err(err) => {
                let code = err.raw_os_error().unwrap_or(2);
                Err(format!(
                    "The terminal process failed to launch: A native exception occurred during launch (Cannot create process, error code: {code})."
                ))
            }
        }
    }

    fn spawn_pty_reader(
        rx: async_channel::Receiver<PtyEvent>,
        cx: &mut Context<Self>,
    ) -> gpui::Task<()> {
        cx.spawn(async move |this: WeakEntity<TerminalView>, cx: &mut AsyncApp| {
            while let Ok(first) = rx.recv().await {
                let mut chunks = Vec::new();
                let mut exited: Option<Option<u32>> = None;
                match first {
                    PtyEvent::Output(bytes) => chunks.push(bytes),
                    PtyEvent::Exited(code) => exited = Some(code),
                }
                while let Ok(ev) = rx.try_recv() {
                    match ev {
                        PtyEvent::Output(bytes) => chunks.push(bytes),
                        PtyEvent::Exited(code) => exited = Some(code),
                    }
                }
                let updated = this.update(cx, |view, cx| {
                    view.apply_pty_events(chunks, exited, cx);
                });
                if updated.is_err() || exited.is_some() {
                    break;
                }
            }
        })
    }

    /// Spawns a new task terminal (`terminalTaskSystem.ts:1250-1410`).
    pub(crate) fn try_spawn_task(
        id: u64,
        launch: TaskTerminalLaunch,
        settings: &TerminalSettings,
        cx: &mut App,
    ) -> Result<Entity<Self>, String> {
        if !launch.cwd.is_dir() {
            return Err(format!(
                "The terminal process failed to launch: Invalid starting directory \"{}\".",
                launch.cwd.display()
            ));
        }

        let mut screen = Screen::new(80, 24, settings.scrollback);
        if let Some(echo) = &launch.echo_text {
            let formatted = format_task_message(echo, true);
            screen.advance(formatted.as_bytes());
        }

        match Pty::spawn(&launch.profile, &launch.cwd, screen.cols(), screen.rows()) {
            Ok((pty, rx)) => Ok(cx.new(|cx| {
                cx.observe_global::<TerminalSettings>(|this: &mut Self, cx| {
                    this.settings = cx.global::<TerminalSettings>().clone();
                    cx.notify();
                })
                .detach();

                let focus = cx.focus_handle();
                let reader = Self::spawn_pty_reader(rx, cx);
                let mut view = Self::from_parts(
                    TerminalInstance {
                        id,
                        title: launch.title,
                        icon: launch.icon,
                        cwd: launch.cwd,
                        screen,
                        pty: Some(pty),
                    },
                    focus,
                    settings.clone(),
                    launch.command_line_display,
                    Some(reader),
                    "",
                );
                view.is_task = true;
                view.task_running = true;
                view.task_waiting_for_key = false;
                view.task_key = Some(launch.task_key);
                view.task_panel_kind = Some(launch.panel_kind);
                view.task_wait_on_exit = launch.wait_on_exit;
                view.task_pending_echo = launch.echo_text;
                view.task_collectors = launch.collectors;
                view.initial_hint_dismissed = true;
                view
            })),
            Err(err) => {
                let code = err.raw_os_error().unwrap_or(2);
                Err(format!(
                    "The terminal process failed to launch: A native exception occurred during launch (Cannot create process, error code: {code})."
                ))
            }
        }
    }

    /// Reuses an idle task terminal for a new task execution (`terminalTaskSystem.ts:1440-1500`).
    pub(crate) fn reuse_for_task(
        &mut self,
        launch: TaskTerminalLaunch,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !launch.cwd.is_dir() {
            return Err(format!(
                "The terminal process failed to launch: Invalid starting directory \"{}\".",
                launch.cwd.display()
            ));
        }

        let (pty, rx) = Pty::spawn(
            &launch.profile,
            &launch.cwd,
            self.instance.screen.cols(),
            self.instance.screen.rows(),
        )
        .map_err(|err| {
            let code = err.raw_os_error().unwrap_or(2);
            format!(
                "The terminal process failed to launch: A native exception occurred during launch (Cannot create process, error code: {code})."
            )
        })?;

        if launch.clear_on_reuse {
            self.instance.screen.advance(b"\x1b[2J\x1b[3J\x1b[H");
            self.scroll_offset = 0;
        }
        if let Some(echo) = &launch.echo_text {
            let formatted = format_task_message(echo, launch.clear_on_reuse);
            self.instance.screen.advance(formatted.as_bytes());
        }

        self.instance.title = launch.title;
        self.instance.icon = launch.icon;
        self.instance.cwd = launch.cwd;
        self.instance.pty = Some(pty);
        self.command_line = launch.command_line_display;
        self.is_task = true;
        self.task_running = true;
        self.task_waiting_for_key = false;
        self.task_key = Some(launch.task_key);
        self.task_panel_kind = Some(launch.panel_kind);
        self.task_wait_on_exit = launch.wait_on_exit;
        self.task_pending_echo = launch.echo_text;
        self.task_collectors = launch.collectors;
        self._reader = Some(Self::spawn_pty_reader(rx, cx));
        cx.notify();
        Ok(())
    }

    /// Terminates a running task's process without destroying the view.
    pub(crate) fn kill_task_process(&mut self, cx: &mut Context<Self>) {
        if let Some(pty) = self.instance.pty.take() {
            pty.kill();
        }
        self._reader = None;
        self.task_running = false;
        cx.notify();
    }

    /// Effective cursor blink: DECSCUSR overrides `terminal.integrated.cursorBlinking`
    /// (xterm.js `WebglRenderer.ts:407`).
    pub(super) fn effective_cursor_blinking(&self) -> bool {
        self.instance.screen.cursor_blink().unwrap_or(self.settings.cursor_blinking)
    }

    pub(super) fn sync_blink_timer(&mut self, cx: &mut Context<Self>) {
        let enabled = self.effective_cursor_blinking();
        if self.blink.next_toggle(Instant::now(), enabled).is_some() {
            if self._blink_task.is_none() {
                self._blink_task = Some(cx.spawn(async move |this: WeakEntity<TerminalView>, cx: &mut AsyncApp| {
                    loop {
                        let wait = this.read_with(cx, |v, _| {
                            v.blink.next_toggle(Instant::now(), v.effective_cursor_blinking())
                        });
                        let Ok(Some(wait)) = wait else {
                            let _ = this.update(cx, |v, _| {
                                v._blink_task = None;
                            });
                            break;
                        };
                        cx.background_executor().timer(wait).await;
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                }));
            }
        } else {
            self._blink_task = None;
        }
    }

    /// Adjusts selection when `trimmed` lines drop off the top of scrollback
    /// (xterm.js `SelectionModel.ts:handleTrim`, lines 123-144).
    pub(super) fn apply_scrollback_trim(&mut self, trimmed: usize) {
        if trimmed == 0 {
            return;
        }
        let Some((start, end)) = self.selection else {
            return;
        };
        if end.0 < trimmed {
            self.selection = None;
            self.drag = None;
        } else if start.0 < trimmed {
            self.selection = Some(((0, 0), (end.0 - trimmed, end.1)));
        } else {
            self.selection = Some(((start.0 - trimmed, start.1), (end.0 - trimmed, end.1)));
        }
    }

    pub(super) fn apply_pty_events(&mut self, chunks: Vec<Vec<u8>>, exited: Option<Option<u32>>, cx: &mut Context<Self>) {
        let old_scrollback = self.instance.screen.scrollback_len();
        let was_alt = self.instance.screen.modes().alt_screen;
        let old_cursor = self.instance.screen.cursor();
        let mut changed = false;
        let mut collector_updates: Vec<(String, HashMap<lsp_types::Uri, Vec<lsp_types::Diagnostic>>)> = Vec::new();
        for bytes in chunks {
            if !bytes.is_empty() {
                if self.is_task && !self.task_collectors.is_empty() {
                    for collector in &mut self.task_collectors {
                        if collector.process_bytes(&bytes) {
                            collector_updates.push((collector.owner().to_string(), collector.diagnostics().clone()));
                        }
                    }
                }
                if self.task_pending_echo.is_some() {
                    let prefix_len = leading_csi_osc_len(&bytes);
                    if prefix_len < bytes.len() {
                        let echo = self.task_pending_echo.take().unwrap();
                        if prefix_len > 0 {
                            self.instance.screen.advance(&bytes[..prefix_len]);
                        }
                        let formatted = format_task_message(&echo, true);
                        self.instance.screen.advance(formatted.as_bytes());
                        self.instance.screen.advance(&bytes[prefix_len..]);
                    } else {
                        self.instance.screen.advance(&bytes);
                    }
                } else {
                    self.instance.screen.advance(&bytes);
                }
                changed = true;
            }
        }
        for (owner, diagnostics) in collector_updates {
            cx.emit(TerminalEvent::TaskDiagnostics { id: self.instance.id, owner, diagnostics });
        }
        let trimmed = self.instance.screen.take_trimmed_lines();
        // A selection's line numbers mean nothing in the other buffer.
        if self.instance.screen.modes().alt_screen != was_alt {
            self.selection = None;
            self.drag = None;
        } else {
            self.apply_scrollback_trim(trimmed);
        }
        let new_cursor = self.instance.screen.cursor();
        if new_cursor != old_cursor {
            self.last_cursor = new_cursor;
            self.blink.restart(Instant::now());
        }
        if self.scroll_offset > 0 {
            let new_scrollback = self.instance.screen.scrollback_len();
            if self.instance.screen.modes().alt_screen {
                self.scroll_offset = 0;
            } else {
                let delta = new_scrollback.saturating_sub(old_scrollback);
                self.scroll_offset = (self.scroll_offset + delta).min(new_scrollback);
            }
        }
        let responses = self.instance.screen.take_responses();
        if !responses.is_empty()
            && let Some(pty) = &self.instance.pty
        {
            let _ = pty.write(&responses);
        }
        if let Some(cwd_str) = self.instance.screen.command_detection().cwd.as_deref() {
            let p = PathBuf::from(cwd_str);
            if p.is_dir() {
                self.instance.cwd = p;
            }
        }
        if self.instance.screen.command_detection().needs_windows_start_recheck
            && self._windows_recheck.is_none()
        {
            self.schedule_windows_start_recheck(cx);
        }
        let next_input = self.instance.screen.command_detection().prompt_input.clone();
        if next_input != self.last_prompt_input {
            let prev_input = std::mem::replace(&mut self.last_prompt_input, next_input.clone());
            self.sync_suggest(&prev_input, &next_input, cx);
        }
        if let Some(code_opt) = exited {
            self._title_check = None;
            self.instance.pty = None;
            if self.is_task {
                self.task_running = false;
                let mut final_updates = Vec::new();
                for collector in &mut self.task_collectors {
                    if collector.flush() {
                        final_updates.push((collector.owner().to_string(), collector.diagnostics().clone()));
                    }
                }
                for (owner, diagnostics) in final_updates {
                    cx.emit(TerminalEvent::TaskDiagnostics { id: self.instance.id, owner, diagnostics });
                }
                if let Some(code) = code_opt
                    && code != 0
                {
                    let msg = format!(
                        "The terminal process \"{}\" terminated with exit code: {code}.",
                        self.command_line
                    );
                    let formatted = format_task_message(&msg, false);
                    self.instance.screen.advance(formatted.as_bytes());
                    changed = true;
                }
                if let Some(wait_msg) = self.task_wait_on_exit.clone() {
                    if !wait_msg.is_empty() {
                        let formatted = format_task_message(&wait_msg, false);
                        self.instance.screen.advance(formatted.as_bytes());
                        changed = true;
                    }
                    self.task_waiting_for_key = true;
                    cx.emit(TerminalEvent::TaskOutputExited { id: self.instance.id, exit_code: code_opt });
                } else {
                    cx.emit(TerminalEvent::TaskOutputExited { id: self.instance.id, exit_code: code_opt });
                    cx.emit(TerminalEvent::Closed {
                        id: self.instance.id,
                        exit_message: None,
                        failed_during_launch: false,
                        last_input_was_ctrl_d: false,
                    });
                }
            } else {
                let failed_during_launch = self.launching;
                let exit_message = parse_exit_result(code_opt, &self.command_line, failed_during_launch);
                // terminalInstance.ts:1788: suppress exit alert when last input was Ctrl+D (\x04).
                let last_input_was_ctrl_d = self.last_input.as_deref() == Some(b"\x04");
                cx.emit(TerminalEvent::Closed {
                    id: self.instance.id,
                    exit_message,
                    failed_during_launch,
                    last_input_was_ctrl_d,
                });
            }
        } else if changed && self.instance.pty.is_some() && !self.is_task {
            self.schedule_title_check(cx);
        }
        if changed {
            self.find_refresh_for_buffer_change(cx);
            cx.notify();
        }
    }

    /// Code-OSS `windowsShellHelper.ts:88-103`: debounce 500ms, then wait 300ms before walking the process tree.
    fn schedule_title_check(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            let Some(pid) = self.instance.pty.as_ref().map(Pty::pid) else {
                return;
            };
            self._title_check = Some(cx.spawn(async move |this: WeakEntity<TerminalView>, cx: &mut AsyncApp| {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                let exe = cx
                    .background_spawn(async move { edoctsur_terminal::process_title_for_pid(pid) })
                    .await;
                let Some(exe) = exe else { return };
                let _ = this.update(cx, |view, cx| {
                    if let Some(new_title) = view.title_tracker.update(&exe)
                        && view.instance.title != new_title
                    {
                        view.instance.title = new_title;
                        cx.notify();
                    }
                });
            }));
        }
        #[cfg(not(windows))]
        let _ = cx;
    }

    /// Code-OSS `WindowsPtyHeuristics` (`commandDetectionCapability.ts:810-890`):
    /// re-checks command start marker up to 10 tries at 20ms intervals under ConPTY.
    fn schedule_windows_start_recheck(&mut self, cx: &mut Context<Self>) {
        self._windows_recheck = Some(cx.spawn(async move |this: WeakEntity<TerminalView>, cx: &mut AsyncApp| {
            for _ in 0..10 {
                cx.background_executor().timer(Duration::from_millis(20)).await;
                let keep_going = this.update(cx, |view, cx| {
                    let pending = view.instance.screen.recheck_windows_command_start();
                    cx.notify();
                    pending
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
            let _ = this.update(cx, |view, _| {
                view._windows_recheck = None;
            });
        }));
    }

    pub(crate) fn kill(&mut self) {
        self._reader = None;
        self._title_check = None;
        self._windows_recheck = None;
        self.suggest_request = None;
        self.suggest_loading_timer = None;
        self._paste_timer = None;
        if let Some(pty) = self.instance.pty.take() {
            pty.kill();
        }
    }

    pub(crate) fn suggest_is_visible(&self) -> bool {
        self.suggest.is_visible()
    }

    pub(crate) fn suggest_has_focused(&self) -> bool {
        self.suggest.model().is_some_and(|m| m.focus.is_some())
    }

    pub(crate) fn suggest_has_navigated(&self) -> bool {
        self.suggest.model().is_some_and(|m| m.has_navigated)
    }

    pub(crate) fn suggest_first_focused(&self) -> bool {
        self.suggest.model().is_some_and(TerminalCompletionModel::is_first_focused)
    }

    pub(crate) fn suggest_explicitly_invoked(&self) -> bool {
        self.suggest.model().is_some_and(|m| m.explicitly_invoked)
    }

    pub(crate) fn hide_suggest_widget(&mut self, cx: &mut Context<Self>) {
        self.suggest_request = None;
        self.suggest_loading_timer = None;
        self.suggest_request_seq = self.suggest_request_seq.wrapping_add(1);
        if self.suggest.is_visible() {
            self.suggest = SuggestWidgetState::Hidden;
            cx.notify();
        }
    }

    pub(crate) fn request_completions(&mut self, explicit: bool, cx: &mut Context<Self>) {
        if !self.settings.suggest.enabled || !self.settings.shell_integration_enabled {
            return;
        }
        let cd = self.instance.screen.command_detection();
        if !cd.seen_shell_integration || cd.prompt_input.state != PromptInputState::Input {
            return;
        }
        let value = cd.prompt_input.value.clone();
        let cursor = cd.prompt_input.cursor_index;
        let prefix = cd.prompt_input.prefix.clone();
        let cwd = cd
            .cwd
            .as_deref()
            .map(PathBuf::from)
            .or_else(|| Some(self.instance.cwd.clone()));
        let path_env = std::env::var("PATH").ok();
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);

        self.suggest_request_seq = self.suggest_request_seq.wrapping_add(1);
        let seq = self.suggest_request_seq;
        self.suggest_request = None;
        self.suggest_loading_timer = None;

        // Code-OSS `simpleSuggestWidget.ts:440-450`: show "Loading..." after 250ms on explicit invoke.
        if explicit {
            self.suggest_loading_timer = Some(cx.spawn(async move |this: WeakEntity<TerminalView>, cx: &mut AsyncApp| {
                cx.background_executor().timer(Duration::from_millis(LOADING_DELAY_MS)).await;
                let _ = this.update(cx, |v, cx| {
                    if v.suggest_request_seq == seq && !v.suggest.is_visible() {
                        v.suggest = SuggestWidgetState::Loading;
                        cx.notify();
                    }
                });
            }));
        }

        #[cfg(test)]
        if let Some(provider) = self.test_completion_provider.clone() {
            if let Some(delay) = self.test_completion_delay {
                self.suggest_request = Some(cx.spawn(async move |this: WeakEntity<TerminalView>, cx: &mut AsyncApp| {
                    cx.background_executor().timer(delay).await;
                    let req = CompletionRequest {
                        value: &value,
                        cursor,
                        cwd: cwd.as_deref(),
                        path_env: path_env.as_deref(),
                        home: home.as_deref(),
                        explicit,
                    };
                    let items = provider(&req);
                    let _ = this.update(cx, |v, cx| v.finish_completions(seq, items, explicit, &prefix, cx));
                }));
            } else {
                let req = CompletionRequest {
                    value: &value,
                    cursor,
                    cwd: cwd.as_deref(),
                    path_env: path_env.as_deref(),
                    home: home.as_deref(),
                    explicit,
                };
                let items = provider(&req);
                self.finish_completions(seq, items, explicit, &prefix, cx);
            }
            return;
        }

        let suggest_shell = self.suggest_shell;
        let shell_path = self.shell_path.clone();
        self.suggest_request = Some(cx.spawn(async move |this: WeakEntity<TerminalView>, cx: &mut AsyncApp| {
            let items = cx
                .background_spawn(async move {
                    let req = CompletionRequest {
                        value: &value,
                        cursor,
                        cwd: cwd.as_deref(),
                        path_env: path_env.as_deref(),
                        home: home.as_deref(),
                        explicit,
                    };
                    complete_for_shell(&req, suggest_shell, shell_path.as_deref())
                })
                .await;
            let _ = this.update(cx, |v, cx| v.finish_completions(seq, items, explicit, &prefix, cx));
        }));
    }

    fn finish_completions(
        &mut self,
        seq: u64,
        items: Vec<Completion>,
        explicit: bool,
        prefix: &str,
        cx: &mut Context<Self>,
    ) {
        if seq != self.suggest_request_seq {
            return;
        }
        self.suggest_loading_timer = None;
        self.suggest_request = None;
        if self.instance.screen.command_detection().prompt_input.state != PromptInputState::Input {
            self.suggest = SuggestWidgetState::Hidden;
            cx.notify();
            return;
        }
        let model = TerminalCompletionModel::new(
            items,
            prefix,
            explicit,
            self.settings.suggest.selection_mode,
            self.suggest_details_expanded,
        );
        if model.shown.is_empty() {
            self.suggest = if explicit {
                SuggestWidgetState::Empty
            } else {
                SuggestWidgetState::Hidden
            };
        } else {
            self.suggest = SuggestWidgetState::Open(model);
        }
        cx.notify();
    }

    /// Syncs suggest state when `PromptInputModel` changes (`terminalSuggestAddon.ts:522-662`).
    fn sync_suggest(&mut self, prev: &PromptInputModel, next: &PromptInputModel, cx: &mut Context<Self>) {
        if next.state != PromptInputState::Input {
            self.hide_suggest_widget(cx);
            return;
        }
        if !next.value.is_empty() {
            self.initial_hint_dismissed = true;
        }
        if !self.settings.suggest.enabled {
            self.hide_suggest_widget(cx);
            return;
        }
        if self.suggest_request_on_next_sync {
            self.suggest_request_on_next_sync = false;
            self.request_completions(false, cx);
            return;
        }

        let last = self.last_input.as_deref();
        let is_up_down = matches!(last, Some(b"\x1b[A" | b"\x1b[B" | b"\x1bOA" | b"\x1bOB"));
        let is_arrow = is_up_down || matches!(last, Some(b"\x1b[C" | b"\x1b[D" | b"\x1bOC" | b"\x1bOD"));
        let is_tab = last == Some(b"\t");
        let has_esc = last.is_some_and(|b| b.contains(&0x1b));

        // Trigger characters (`terminalSuggestAddon.ts:550-599`, off by default).
        if self.settings.suggest.suggest_on_trigger_characters && !self.is_pasting {
            if next.cursor_index > prev.cursor_index {
                let ends_dash_after_ws = {
                    let mut chars = next.prefix.chars().rev();
                    chars.next() == Some('-') && chars.next().is_some_and(char::is_whitespace)
                };
                let ends_slash = next.prefix.ends_with('/') || next.prefix.ends_with('\\');
                let is_filtering_dirs = self.suggest.model().is_some_and(|m| m.is_filtering_directories);
                if ends_dash_after_ws || (ends_slash && (!self.suggest.is_visible() || is_filtering_dirs)) {
                    self.request_completions(false, cx);
                    return;
                }
            } else if self.suggest.is_visible() && next.cursor_index > 0 && next.cursor_index < prev.cursor_index {
                let deleted = prev.prefix.chars().nth(next.cursor_index);
                if matches!(deleted, Some('/' | '\\')) {
                    self.request_completions(false, cx);
                    return;
                }
            }
        }

        // Quick suggestions while typing (`terminalSuggestAddon.ts:535-543`, off by default).
        if !self.suggest.is_visible()
            && !self.is_pasting
            && next.cursor_index > prev.cursor_index
            && !is_up_down
            && !is_tab
            && !has_esc
        {
            let trimmed = next.prefix.trim();
            let has_space = trimmed.chars().any(char::is_whitespace);
            let qs = self.settings.suggest.quick_suggestions;
            let allowed = (!has_space && qs.commands) || (has_space && qs.arguments);
            let ends_non_ws = next.prefix.chars().last().is_some_and(|c| !c.is_whitespace());
            if allowed && ends_non_ws {
                self.request_completions(false, cx);
                return;
            }
        }

        // Auto-hide & local refilter while visible (`terminalSuggestAddon.ts:621-655`).
        if let SuggestWidgetState::Open(model) = &mut self.suggest {
            if next.cursor_index > 1 && next.prefix.ends_with(' ') && !is_arrow {
                self.hide_suggest_widget(cx);
                return;
            }
            if next.cursor_index < model.initial_prefix_len {
                let prev_ch = prev.value.chars().nth(next.cursor_index);
                if next.cursor_index == 0
                    || prev_ch.is_some_and(|c| c.is_whitespace() || c == '/' || c == '\\')
                {
                    self.hide_suggest_widget(cx);
                    return;
                }
            }
            model.refilter(&next.prefix, self.settings.suggest.selection_mode);
            if model.shown.is_empty() {
                self.hide_suggest_widget(cx);
            } else {
                cx.notify();
            }
        }
    }

    pub(super) fn accept_selected_suggestion(&mut self, respect_run_on_enter: bool, cx: &mut Context<Self>) {
        let Some(completion) = self
            .suggest
            .model()
            .and_then(TerminalCompletionModel::focused)
            .map(|e| e.completion.clone())
        else {
            return;
        };
        let prompt = &self.instance.screen.command_detection().prompt_input;
        let bytes = acceptance_bytes(
            &completion,
            &prompt.value,
            prompt.cursor_index,
            respect_run_on_enter,
            self.settings.suggest.run_on_enter,
            self.settings.suggest.insert_trailing_space,
        );
        if self.settings.suggest.insert_trailing_space
            && !matches!(
                completion.kind,
                edoctsur_terminal::completions::CompletionKind::Folder
                    | edoctsur_terminal::completions::CompletionKind::SymbolicLinkFolder
            )
        {
            self.suggest_request_on_next_sync = true;
        }
        self.hide_suggest_widget(cx);
        self.write_bytes(&bytes, cx);
    }

    pub(super) fn toggle_suggest_details(&mut self, cx: &mut Context<Self>) {
        if let Some(model) = self.suggest.model_mut() {
            model.details = !model.details;
            self.suggest_details_expanded = model.details;
            if !model.details {
                model.details_focused = false;
            }
            cx.notify();
        }
    }

    fn toggle_suggest_details_focus(&mut self, cx: &mut Context<Self>) {
        if let Some(model) = self.suggest.model_mut() {
            if !model.details {
                model.details = true;
                self.suggest_details_expanded = true;
            }
            model.details_focused = !model.details_focused;
            cx.notify();
        }
    }

    pub(crate) fn has_selection(&self) -> bool {
        self.selection.is_some_and(|(s, e)| s < e)
    }

    pub(crate) fn selected_text(&self) -> String {
        match self.selection {
            Some((start, end)) if start < end => self.instance.screen.text_range(start, end),
            _ => String::new(),
        }
    }

    pub(crate) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.selection.take().is_some() {
            cx.notify();
        }
    }

    /// What the tabs list shows: Code-OSS's default `${process}`, the shell executable's name.
    pub(crate) fn title(&self) -> &str {
        &self.instance.title
    }

    pub(crate) fn icon(&self) -> &str {
        &self.instance.icon
    }

    pub(crate) fn cwd(&self) -> &PathBuf {
        &self.instance.cwd
    }

    /// The launched executable and the shell running in it now, for quoting paths.
    pub(super) fn shell_for_paths(&self) -> (Option<String>, Option<edoctsur_terminal::ShellType>) {
        let executable = self.shell_path.as_ref().map(|p| p.to_string_lossy().into_owned());
        (executable, self.title_tracker.shell_type())
    }

    /// Commands that act on this terminal; `name` is the id after `workbench.action.terminal.`.
    pub(crate) fn run_command(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let page = i32::from(self.instance.screen.rows()).saturating_sub(1).max(1);
        match name {
            "copySelection" => {
                self.copy_selection(cx);
            }
            "copyAndClearSelection" => {
                if self.copy_selection(cx) {
                    self.clear_selection(cx);
                }
            }
            "paste" => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.paste_text(&text, cx);
                }
            }
            "selectAll" => {
                let screen = &self.instance.screen;
                let last = screen.scrollback_len() + usize::from(screen.rows()) - 1;
                self.selection = Some(((0, 0), (last, screen.cols())));
                cx.notify();
            }
            "clear" => {
                self.instance.screen.clear();
                self.selection = None;
                self.drag = None;
                self.scroll_offset = 0;
                self.hide_suggest_widget(cx);
                self.find_refresh_for_buffer_change(cx);
                cx.notify();
            }
            "triggerSuggest" => {
                self.initial_hint_dismissed = true;
                self.request_completions(true, cx);
            }
            "acceptSelectedSuggestion" => {
                self.accept_selected_suggestion(false, cx);
            }
            "acceptSelectedSuggestionEnter" => {
                self.accept_selected_suggestion(true, cx);
            }
            "selectNextSuggestion" => {
                if let Some(m) = self.suggest.model_mut() {
                    m.select_next();
                    cx.notify();
                }
            }
            "selectPrevSuggestion" => {
                if let Some(m) = self.suggest.model_mut() {
                    m.select_prev();
                    cx.notify();
                }
            }
            "hideSuggestWidgetAndNavigateHistory" => {
                // Code-OSS `terminal.suggest.contribution.ts:601-616`.
                self.hide_suggest_widget(cx);
                self.write_bytes(b"\x1b[A", cx);
            }
            "selectPrevPageSuggestion" => {
                if let Some(m) = self.suggest.model_mut() {
                    m.select_prev_page();
                    cx.notify();
                }
            }
            "selectNextPageSuggestion" => {
                if let Some(m) = self.suggest.model_mut() {
                    m.select_next_page();
                    cx.notify();
                }
            }
            "hideSuggestWidget" => {
                self.hide_suggest_widget(cx);
            }
            "suggestToggleDetails" => {
                self.toggle_suggest_details(cx);
            }
            "suggestToggleDetailsFocus" => {
                self.toggle_suggest_details_focus(cx);
            }
            "scrollUp" => self.scroll_lines(1, cx),
            "scrollDown" => self.scroll_lines(-1, cx),
            "scrollUpPage" => self.scroll_lines(page, cx),
            "scrollDownPage" => self.scroll_lines(-page, cx),
            "scrollToTop" => self.scroll_lines(i32::MAX, cx),
            "scrollToBottom" => self.scroll_lines(-i32::MAX, cx),
            "scrollToPreviousCommand" => {
                if let Some(next) = navigate_command_scroll_offset(&self.instance.screen, self.scroll_offset, true) {
                    self.scroll_offset = next;
                    cx.notify();
                }
            }
            "scrollToNextCommand" => {
                if let Some(next) = navigate_command_scroll_offset(&self.instance.screen, self.scroll_offset, false) {
                    self.scroll_offset = next;
                    cx.notify();
                }
            }
            _ => return false,
        }
        true
    }

    /// Scrolls the viewport so `target_line` is at the top of the visible grid.
    pub(crate) fn scroll_to_line(&mut self, target_line: usize, cx: &mut Context<Self>) {
        let scrollback = self.instance.screen.scrollback_len();
        let next = scrollback.saturating_sub(target_line.min(scrollback));
        if next != self.scroll_offset {
            self.scroll_offset = next;
            self.hide_suggest_widget(cx);
            cx.notify();
        }
    }

    /// Writes `text` (and optional CR) to the terminal.
    pub(crate) fn send_text(&mut self, text: &str, add_newline: bool, cx: &mut Context<Self>) {
        if add_newline {
            let mut buf = text.as_bytes().to_vec();
            buf.push(b'\r');
            self.write_bytes(&buf, cx);
        } else {
            self.write_bytes(text.as_bytes(), cx);
        }
    }

    /// True when the workbench runs `command_id` instead of the shell getting its key.
    pub(crate) fn skips_shell(&self, command_id: &str) -> bool {
        should_skip_shell(command_id, &self.settings.commands_to_skip_shell)
    }

    fn scroll_lines(&mut self, delta_lines: i32, cx: &mut Context<Self>) {
        if delta_lines == 0 {
            return;
        }
        let max_scroll = self.instance.screen.scrollback_len();
        let next = if delta_lines > 0 {
            self.scroll_offset.saturating_add(delta_lines as usize).min(max_scroll)
        } else {
            self.scroll_offset.saturating_sub(delta_lines.unsigned_abs() as usize)
        };
        if next != self.scroll_offset {
            self.scroll_offset = next;
            self.hide_suggest_widget(cx);
            cx.notify();
        }
    }

    pub(crate) fn write_bytes(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if bytes.is_empty() {
            return;
        }
        // Like xterm.js, input jumps to the bottom and drops the selection.
        self.scroll_offset = 0;
        self.selection = None;
        self.last_input = Some(bytes.to_vec());
        if let Some(pty) = &self.instance.pty {
            let _ = pty.write(bytes);
        } else {
            #[cfg(test)]
            if let Some(log) = &mut self.test_writes {
                log.push(bytes.to_vec());
            }
        }
        cx.notify();
    }

    pub(crate) fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        self.initial_hint_dismissed = true;
        // Code-OSS `terminal.suggest.contribution.ts:194-198`: suppress quick suggestions for 100ms after paste.
        self.is_pasting = true;
        self._paste_timer = Some(cx.spawn(async move |this: WeakEntity<TerminalView>, cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let _ = this.update(cx, |v, _| {
                v.is_pasting = false;
            });
        }));
        let bytes = encode_paste(text, self.instance.screen.modes().bracketed_paste);
        self.write_bytes(&bytes, cx);
    }

    fn copy_selection(&self, cx: &mut Context<Self>) -> bool {
        if !self.has_selection() {
            return false;
        }
        let text = self.selected_text();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }

    /// Keys the workbench did not take (see `Workbench::on_key_capture`). Plain text is left to
    /// propagate so it arrives through the input handler.
    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_input_focused(window, cx) {
            return;
        }
        if self.task_waiting_for_key {
            let k = ev.keystroke.key.as_str();
            if !matches!(k, "control" | "shift" | "alt" | "platform" | "meta") {
                self.task_waiting_for_key = false;
                cx.emit(TerminalEvent::TaskCloseRequested(self.instance.id));
                cx.stop_propagation();
            }
            return;
        }
        if !self.initial_hint_dismissed {
            self.initial_hint_dismissed = true;
            cx.notify();
        }
        let key = &ev.keystroke.key;
        let m = ev.keystroke.modifiers;
        // AltGr and dead keys type a character, and during a composition the keys are the IME's.
        if m.platform || !self.marked_text.is_empty() || (ev.prefer_character_input && ev.keystroke.key_char.is_some()) {
            return;
        }

        // Like xterm.js, Ctrl+Shift+letter sends nothing, so a workbench binding on it still runs.
        if m.control && m.shift && !m.alt && key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() {
            return;
        }

        let mods = KeyMods { ctrl: m.control, alt: m.alt, shift: m.shift };
        if let Some(bytes) = encode_key(key, mods, self.instance.screen.modes().app_cursor) {
            self.write_bytes(&bytes, cx);
            cx.stop_propagation();
        }
    }

    fn cell_at(&self, p: Point<Pixels>) -> (usize, u16) {
        let screen = &self.instance.screen;
        let rows = screen.rows().max(1);
        let cols = screen.cols().max(1);
        let scrollback_len = screen.scrollback_len();
        let top_line = scrollback_len.saturating_sub(self.scroll_offset.min(scrollback_len));

        let rel_x = f32::from(p.x - self.bounds.origin.x) - self.left_pad;
        let rel_y = f32::from(p.y - self.bounds.origin.y);

        let row = if rel_y <= 0.0 {
            0
        } else {
            ((rel_y / self.cell_h.max(1.0)).floor() as usize).min(rows as usize - 1)
        };
        let col = if rel_x <= 0.0 {
            0
        } else {
            ((rel_x / self.cell_w.max(1.0)).floor() as u16).min(cols - 1)
        };
        (top_line + row, col)
    }

    fn word_range_at(&self, line_idx: usize, col: u16) -> ((usize, u16), (usize, u16)) {
        let line = self.instance.screen.line(line_idx);
        if line.is_empty() {
            return ((line_idx, 0), (line_idx, 0));
        }
        let mut idx = usize::from(col).min(line.len() - 1);
        if line[idx].width == 0 && idx > 0 {
            idx -= 1;
        }
        let is_sep = |ch: char| self.settings.word_separators.contains(ch);
        if is_sep(line[idx].ch) {
            let mut end = idx + 1;
            while end < line.len() && line[end].width == 0 {
                end += 1;
            }
            return ((line_idx, idx as u16), (line_idx, end as u16));
        }
        let mut start = idx;
        while start > 0 {
            let mut prev = start - 1;
            if line[prev].width == 0 && prev > 0 {
                prev -= 1;
            }
            if is_sep(line[prev].ch) {
                break;
            }
            start = prev;
        }
        let mut end = idx + 1;
        while end < line.len() {
            if line[end].width == 0 {
                end += 1;
                continue;
            }
            if is_sep(line[end].ch) {
                break;
            }
            end += 1;
        }
        ((line_idx, start as u16), (line_idx, end as u16))
    }

    fn logical_line_range(&self, line_idx: usize) -> ((usize, u16), (usize, u16)) {
        let screen = &self.instance.screen;
        let total = screen.scrollback_len() + screen.rows() as usize;
        let mut start = line_idx.min(total.saturating_sub(1));
        while start > 0 && screen.is_wrapped(start) {
            start -= 1;
        }
        let mut end = start;
        while end + 1 < total && screen.is_wrapped(end + 1) {
            end += 1;
        }
        ((start, 0), (end, screen.cols()))
    }

    fn mouse_report_coords(&self, p: Point<Pixels>) -> (u16, u16, u16, u16) {
        let screen = &self.instance.screen;
        let cols = screen.cols().max(1);
        let rows = screen.rows().max(1);
        let rel_x = (f32::from(p.x - self.bounds.origin.x) - self.left_pad).max(0.0);
        let rel_y = f32::from(p.y - self.bounds.origin.y).max(0.0);
        let col = ((rel_x / self.cell_w.max(1.0)).floor() as u16).min(cols - 1) + 1;
        let row = ((rel_y / self.cell_h.max(1.0)).floor() as u16).min(rows - 1) + 1;
        (col, row, rel_x.floor() as u16, rel_y.floor() as u16)
    }

    fn send_mouse_report(
        &mut self,
        button: MouseReportButton,
        action: MouseReportAction,
        p: Point<Pixels>,
        m: gpui::Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        let modes = self.instance.screen.modes();
        if modes.mouse_protocol == MouseProtocol::None {
            return false;
        }
        let (col, row, x, y) = self.mouse_report_coords(p);
        let report = MouseReport {
            button,
            action,
            col,
            row,
            x,
            y,
            mods: KeyMods { ctrl: m.control, alt: m.alt, shift: m.shift },
        };
        // Debounce motion events in the same cell/pixel (xterm.js MouseService.ts:520-525).
        if action == MouseReportAction::Move
            && let Some(prev) = self.last_mouse_report
        {
            let same_pos = if modes.mouse_encoding == MouseEncoding::SgrPixels {
                prev.x == report.x && prev.y == report.y
            } else {
                prev.col == report.col && prev.row == report.row
            };
            if same_pos && prev.button == report.button && prev.action == report.action && prev.mods == report.mods {
                return true;
            }
        }
        let Some(bytes) = encode_mouse(modes.mouse_protocol, modes.mouse_encoding, report) else {
            return false;
        };
        self.last_mouse_report = Some(report);
        self.write_bytes(&bytes, cx);
        true
    }

    fn on_left_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.emit(TerminalEvent::Focused(self.instance.id));
        self.blink.restart(Instant::now());
        self.hide_suggest_widget(cx);
        self.clear_active_find_decoration();
        // xterm.js SelectionService.ts:437-447: Shift forces local selection while tracking.
        let tracking = self.instance.screen.modes().mouse_protocol != MouseProtocol::None;
        if tracking && !ev.modifiers.shift {
            self.drag = None;
            self.send_mouse_report(MouseReportButton::Left, MouseReportAction::Down, ev.position, ev.modifiers, cx);
            cx.stop_propagation();
            return;
        }
        let cell = self.cell_at(ev.position);
        match ev.click_count {
            2 => {
                self.drag = None;
                self.selection = Some(self.word_range_at(cell.0, cell.1));
                if self.settings.copy_on_selection {
                    self.copy_selection(cx);
                }
            }
            n if n >= 3 => {
                self.drag = None;
                self.selection = Some(self.logical_line_range(cell.0));
                if self.settings.copy_on_selection {
                    self.copy_selection(cx);
                }
            }
            _ => {
                self.selection = None;
                self.drag = Some(DragState { anchor: cell, down_pos: ev.position, moved: false });
            }
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn on_middle_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.emit(TerminalEvent::Focused(self.instance.id));
        self.blink.restart(Instant::now());
        let tracking = self.instance.screen.modes().mouse_protocol != MouseProtocol::None;
        if tracking && !ev.modifiers.shift {
            self.send_mouse_report(MouseReportButton::Middle, MouseReportAction::Down, ev.position, ev.modifiers, cx);
            cx.stop_propagation();
        }
    }

    fn on_right_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.emit(TerminalEvent::Focused(self.instance.id));
        self.blink.restart(Instant::now());
        // xterm.js SelectionService.ts:457-459: right-click with an existing selection keeps local behavior.
        let tracking = self.instance.screen.modes().mouse_protocol != MouseProtocol::None;
        if tracking && !ev.modifiers.shift && !self.has_selection() {
            self.send_mouse_report(MouseReportButton::Right, MouseReportAction::Down, ev.position, ev.modifiers, cx);
            cx.stop_propagation();
            return;
        }
        match self.settings.right_click {
            RightClick::CopyPaste => {
                if self.has_selection() {
                    self.copy_selection(cx);
                    self.clear_selection(cx);
                } else if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.paste_text(&text, cx);
                }
            }
            RightClick::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.paste_text(&text, cx);
                }
            }
            RightClick::SelectWord => {
                let cell = self.cell_at(ev.position);
                self.selection = Some(self.word_range_at(cell.0, cell.1));
                cx.notify();
            }
            RightClick::Default | RightClick::Nothing => {}
        }
        cx.stop_propagation();
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut drag) = self.drag else {
            let modes = self.instance.screen.modes();
            if modes.mouse_protocol != MouseProtocol::None {
                let button = match ev.pressed_button {
                    Some(MouseButton::Left) => MouseReportButton::Left,
                    Some(MouseButton::Middle) => MouseReportButton::Middle,
                    Some(MouseButton::Right) => MouseReportButton::Right,
                    _ => MouseReportButton::None,
                };
                self.send_mouse_report(button, MouseReportAction::Move, ev.position, ev.modifiers, cx);
            }
            return;
        };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return;
        }
        let head = self.cell_at(ev.position);
        let moved_enough = drag.moved
            || head != drag.anchor
            || (f32::from(ev.position.x - drag.down_pos.x)).abs() > 2.0
            || (f32::from(ev.position.y - drag.down_pos.y)).abs() > 2.0;
        if !moved_enough {
            return;
        }
        drag.moved = true;
        self.drag = Some(drag);
        let cols = self.instance.screen.cols();
        let (start, end_inclusive) = if head >= drag.anchor { (drag.anchor, head) } else { (head, drag.anchor) };
        let end = (end_inclusive.0, (end_inclusive.1 + 1).min(cols));
        self.selection = Some((start, end));
        cx.notify();
    }

    fn on_left_mouse_up(&mut self, ev: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(drag) = self.drag.take() {
            if drag.moved && self.settings.copy_on_selection {
                self.copy_selection(cx);
            }
            return;
        }
        if self.instance.screen.modes().mouse_protocol != MouseProtocol::None {
            self.send_mouse_report(MouseReportButton::Left, MouseReportAction::Up, ev.position, ev.modifiers, cx);
        }
    }

    fn on_middle_mouse_up(&mut self, ev: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.instance.screen.modes().mouse_protocol != MouseProtocol::None {
            self.send_mouse_report(MouseReportButton::Middle, MouseReportAction::Up, ev.position, ev.modifiers, cx);
        }
    }

    fn on_right_mouse_up(&mut self, ev: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.instance.screen.modes().mouse_protocol != MouseProtocol::None {
            self.send_mouse_report(MouseReportButton::Right, MouseReportAction::Up, ev.position, ev.modifiers, cx);
        }
    }

    pub(crate) fn dismiss_initial_hint(&mut self, cx: &mut Context<Self>) {
        if !self.initial_hint_dismissed {
            self.initial_hint_dismissed = true;
            cx.notify();
        }
    }

    /// Renders the active dictation microphone decoration and live ghost text
    /// (`terminalVoice.ts:377-494`, `terminalVoice.css:6-51`).
    fn render_voice_decorations(&self, cx: &mut Context<Self>) -> (Option<AnyElement>, Option<AnyElement>) {
        let Some(voice) = &self.voice else {
            return (None, None);
        };
        if !voice.recording {
            return (None, None);
        }
        let scale = ui_scale(cx);
        let (col, row) = self.instance.screen.cursor();
        let on_first_line = row == 0;
        let cell_w = self.cell_w.max(1.0);
        let cell_h = self.cell_h.max(1.0);

        let x_col = usize::from(col) + voice.staged_input_len;
        let mic_row = if on_first_line { 0 } else { row - 1 };
        let (tx, ty) = if on_first_line { (10.0, -2.0) } else { (-6.0, -5.0) };
        let mic_x = (self.left_pad + x_col as f32 * cell_w + tx * scale).max(0.0);
        let mic_y = (self.grid_top_offset + mic_row as f32 * cell_h + ty * scale).max(0.0);
        let mic_bg = color_or(cx, &["terminal.background", "panel.background"]);
        let mic_fg = color(cx, "activityBarBadge.background");
        let tip = match crate::keymap::resolved_keybinding_label(cx, "workbench.action.terminal.stopVoice") {
            Some(kb) => format!("Stop Dictation ({kb})"),
            None => "Stop Dictation".to_string(),
        };
        let mic = div()
            .id("terminal-voice-mic")
            .debug_selector(|| "terminal-voice-mic".into())
            .absolute()
            .left(px(mic_x))
            .top(px(mic_y))
            .p(px(2.0 * scale))
            .rounded(px(8.0 * scale))
            .bg(mic_bg)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tooltip(tooltip_text(tip))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_this, _ev: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    cx.emit(TerminalEvent::StopVoice);
                }),
            )
            .child(icon("mic-filled", 16.0 * scale, mic_fg))
            .into_any_element();

        let ghost = voice.ghost_text.as_ref().filter(|t| !t.is_empty()).map(|text| {
            let ghost_col = usize::from(col) + if on_first_line { 4 } else { 1 };
            let ghost_x = self.left_pad + ghost_col as f32 * cell_w;
            let ghost_y = self.grid_top_offset + row as f32 * cell_h;
            let fg = color(cx, "input.placeholderForeground");
            div()
                .id("terminal-voice-ghost-text")
                .debug_selector(|| "terminal-voice-ghost-text".into())
                .absolute()
                .left(px(ghost_x))
                .top(px(ghost_y))
                .text_size(px(self.settings.font_size * scale))
                .line_height(px(cell_h))
                .text_color(fg)
                .whitespace_nowrap()
                .child(text.clone())
                .into_any_element()
        });

        (Some(mic), ghost)
    }

    fn on_scroll_wheel(&mut self, ev: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let modes = self.instance.screen.modes();
        let tracks_wheel = matches!(
            modes.mouse_protocol,
            MouseProtocol::Vt200 | MouseProtocol::Drag | MouseProtocol::Any
        );
        if tracks_wheel {
            // xterm.js MouseService.ts:138-156, 203-207, 459: Shift+wheel sends nothing;
            // otherwise one wheel report per event and no local scroll.
            if ev.modifiers.shift {
                return;
            }
            let dy = match ev.delta {
                ScrollDelta::Lines(d) => d.y,
                ScrollDelta::Pixels(d) => f32::from(d.y),
            };
            if dy == 0.0 {
                return;
            }
            let button = if dy > 0.0 {
                MouseReportButton::WheelUp
            } else {
                MouseReportButton::WheelDown
            };
            self.send_mouse_report(button, MouseReportAction::Down, ev.position, ev.modifiers, cx);
            return;
        }
        self.scroll_accum += match ev.delta {
            ScrollDelta::Lines(d) => d.y,
            ScrollDelta::Pixels(d) => f32::from(d.y) / self.cell_h.max(1.0),
        };
        let lines = self.scroll_accum.trunc() as i32;
        self.scroll_accum -= lines as f32;
        if lines == 0 {
            return;
        }
        if modes.alt_screen {
            // xterm.js (MouseService._handlePassiveWheel) sends a single arrow per wheel event.
            let key = if lines > 0 { "up" } else { "down" };
            if let Some(seq) = encode_key(key, KeyMods::default(), modes.app_cursor) {
                self.write_bytes(&seq, cx);
            }
        } else {
            self.scroll_lines(lines, cx);
        }
    }
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn slice_utf16(s: &str, range: Range<usize>) -> &str {
    let mut start_byte = s.len();
    let mut end_byte = s.len();
    let mut u16_pos = 0;
    for (byte_idx, ch) in s.char_indices() {
        if u16_pos == range.start {
            start_byte = byte_idx;
        }
        if u16_pos == range.end {
            end_byte = byte_idx;
            break;
        }
        u16_pos += ch.len_utf16();
    }
    if u16_pos == range.start {
        start_byte = s.len();
    }
    if u16_pos == range.end {
        end_byte = s.len();
    }
    &s[start_byte.min(end_byte)..end_byte]
}

impl EntityInputHandler for TerminalView {
    fn accepts_text_input(&self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        !cx.try_global::<ChordPending>().is_some_and(|c| c.0)
    }

    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let len = utf16_len(&self.marked_text);
        let start = range_utf16.start.min(len);
        let end = range_utf16.end.min(len).max(start);
        *adjusted_range = Some(start..end);
        Some(slice_utf16(&self.marked_text, start..end).to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.marked_selected.clone(), reversed: false })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        if self.marked_text.is_empty() {
            None
        } else {
            Some(0..utf16_len(&self.marked_text))
        }
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.marked_text.is_empty() {
            self.marked_text.clear();
            self.marked_selected = 0..0;
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _range_utf16: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text.clear();
        self.marked_selected = 0..0;
        if !text.is_empty() {
            self.initial_hint_dismissed = true;
            self.write_bytes(text.as_bytes(), cx);
        } else {
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = new_text.to_string();
        let len = utf16_len(&self.marked_text);
        self.marked_selected = new_selected_range_utf16
            .map(|r| {
                let s = r.start.min(len);
                let e = r.end.min(len).max(s);
                s..e
            })
            .unwrap_or(len..len);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (col, row) = self.instance.screen.cursor();
        let x = element_bounds.origin.x + px(self.left_pad + col as f32 * self.cell_w);
        // The grid is bottom-aligned, so its top is self.bounds, not the element's.
        let y = self.bounds.origin.y + px(row as f32 * self.cell_h);
        Some(Bounds::new(point(x, y), size(px(self.cell_w.max(1.0)), px(self.cell_h.max(1.0)))))
    }

    fn character_index_for_point(&mut self, _point: Point<Pixels>, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(0)
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg: Hsla = hsla(resolve_color(Color::Default, false, false, &cx.global::<ThemeGlobal>().0));
        let me = cx.entity();
        let scale = ui_scale(cx);
        let screen = &self.instance.screen;
        let scrollback_len = screen.scrollback_len();
        let top_line = scrollback_len.saturating_sub(self.scroll_offset.min(scrollback_len));
        let visible_rows = usize::from(screen.rows());

        // Gutter decorations (Code-OSS `decorationAddon.ts`, `decorationStyles.ts`, `terminal.css`).
        let mut gutter_overlays: Vec<AnyElement> = Vec::new();
        if !screen.modes().alt_screen && self.settings.shell_integration_decorations_enabled.show_gutter() {
            let font_scale = decoration_scale(self.settings.font_size);
            let dec_w = DECORATION_DEFAULT_DIMENSION * font_scale * scale;
            let dec_h = DECORATION_DEFAULT_DIMENSION * self.settings.line_height.max(0.1) * font_scale * scale;
            let icon_sz = DECORATION_DEFAULT_DIMENSION * font_scale * scale;
            let left_x = ((LEFT_PADDING * scale - dec_w) / 2.0).max(0.0);
            let hover_bg = color(cx, "toolbar.hoverBackground");
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            let cd = screen.command_detection();

            for (cmd_idx, cmd) in cd.commands.iter().enumerate() {
                let Some(line) = cmd.command_start_marker.and_then(|m| screen.marker_line(m)) else {
                    continue;
                };
                if line < top_line || line >= top_line + visible_rows {
                    continue;
                }
                let row_idx = line - top_line;
                let y = self.grid_top_offset + row_idx as f32 * self.cell_h + (self.cell_h - dec_h) / 2.0;
                let st = decoration_style(cmd.exit_code);
                let fg = color(cx, st.color_key);
                let mut el = div()
                    .id(("term-cmd-dec", cmd_idx))
                    .debug_selector(move || format!("term-cmd-dec:{cmd_idx}"))
                    .absolute()
                    .left(px(left_x))
                    .top(px(y))
                    .w(px(dec_w))
                    .h(px(dec_h))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(st.codicon, icon_sz, fg));
                if st.hoverable {
                    let tip = decoration_tooltip(cmd, now_ms);
                    let id = self.instance.id;
                    el = el
                        .rounded(px(5.0 * scale))
                        .cursor_pointer()
                        .hover(move |d| d.bg(hover_bg))
                        .tooltip(tooltip_text(tip))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |_this, ev: &MouseDownEvent, _window, cx| {
                                cx.stop_propagation();
                                cx.emit(TerminalEvent::ShowCommandMenu {
                                    id,
                                    command_index: cmd_idx,
                                    right_click: false,
                                    position: ev.position,
                                });
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |_this, ev: &MouseDownEvent, _window, cx| {
                                cx.stop_propagation();
                                cx.emit(TerminalEvent::ShowCommandMenu {
                                    id,
                                    command_index: cmd_idx,
                                    right_click: true,
                                    position: ev.position,
                                });
                            }),
                        );
                }
                gutter_overlays.push(el.into_any_element());
            }

            // Current running/idle prompt decoration (default circle, no hover).
            if let Some(line) = cd.current.command_start_marker.and_then(|m| screen.marker_line(m))
                && line >= top_line
                && line < top_line + visible_rows
            {
                let row_idx = line - top_line;
                let y = self.grid_top_offset + row_idx as f32 * self.cell_h + (self.cell_h - dec_h) / 2.0;
                let st = decoration_style(None);
                let fg = color(cx, st.color_key);
                gutter_overlays.push(
                    div()
                        .id("term-cmd-dec-current")
                        .debug_selector(|| "term-cmd-dec:current".into())
                        .absolute()
                        .left(px(left_x))
                        .top(px(y))
                        .w(px(dec_w))
                        .h(px(dec_h))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(st.codicon, icon_sz, fg))
                        .into_any_element(),
                );
            }
        }

        // Sticky scroll overlay (Code-OSS `terminalStickyScrollOverlay.ts`, `stickyScroll.css`).
        let sticky_overlay: Option<AnyElement> = compute_sticky_scroll(
            screen,
            top_line,
            self.settings.sticky_scroll_max_line_count,
            self.settings.sticky_scroll_enabled,
        )
        .map(|sticky| {
            let sticky_bg = color_or(
                cx,
                &["terminalStickyScroll.background", "terminal.background", "panel.background"],
            );
            let sticky_hover = color(cx, "terminalStickyScrollHover.background");
            let shadow_col = color(cx, "scrollbar.shadow");
            let target_line = sticky.target_line;
            let start_line = sticky.start_line;
            let line_count = sticky.line_count;
            let truncated = sticky.truncated;
            let me_sticky = me.clone();
            div()
                .id("terminal-sticky-scroll")
                .debug_selector(|| "terminal-sticky-scroll".into())
                .absolute()
                .top(px(self.grid_top_offset))
                .left_0()
                .right(px(SCROLLBAR_WIDTH * scale))
                .h(px(line_count as f32 * self.cell_h))
                .bg(sticky_bg)
                .hover(move |d| d.bg(sticky_hover))
                .cursor_pointer()
                .shadow(vec![BoxShadow {
                    color: shadow_col,
                    offset: point(px(0.0), px(3.0 * scale)),
                    blur_radius: px(2.0 * scale),
                    spread_radius: px(-2.0 * scale),
                    inset: false,
                }])
                .tooltip(tooltip("Navigate to Command"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _ev: &MouseDownEvent, _window, cx| {
                        cx.stop_propagation();
                        this.scroll_to_line(target_line, cx);
                    }),
                )
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            me_sticky.update(cx, |view, cx| {
                                view.paint_sticky_scroll(bounds, start_line, line_count, truncated, window, cx);
                            });
                        },
                    )
                    .size_full(),
                )
                .into_any_element()
        });

        let initial_hint = self.render_initial_hint(window, cx);
        let (voice_mic, voice_ghost) = self.render_voice_decorations(cx);
        let suggest_widget = self.render_suggest_widget(f32::from(window.viewport_size().height), cx);
        let find_widget = self.render_find_widget(cx);

        div()
            .id(("terminal-view", self.instance.id))
            .debug_selector(|| "terminal-view".into())
            .relative()
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_left_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_middle_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_left_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_left_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_middle_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_right_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll_wheel))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        me.update(cx, |view, cx| view.paint(bounds, window, cx));
                    },
                )
                .flex_1()
                .min_h_0()
                .size_full(),
            )
            .children(gutter_overlays)
            .children(sticky_overlay)
            .children(initial_hint)
            .children(voice_ghost)
            .children(voice_mic)
            .children(find_widget)
            // Deferred so a widget flipped above a short panel paints over the editor instead of being clipped.
            .children(suggest_widget.map(|w| deferred(w).with_priority(1)))
    }
}

/// Code-OSS `parseExitResult` (`terminalInstance.ts:2883-2952`).
pub(super) fn parse_exit_result(code: Option<u32>, command_line: &str, failed_during_launch: bool) -> Option<String> {
    let code = match code {
        None | Some(0) => return None,
        Some(c) => c,
    };
    Some(if failed_during_launch {
        if command_line.is_empty() {
            format!("The terminal process failed to launch (exit code: {code}).")
        } else {
            format!("The terminal process \"{command_line}\" failed to launch (exit code: {code}).")
        }
    } else if command_line.is_empty() {
        format!("The terminal process terminated with exit code: {code}.")
    } else {
        format!("The terminal process \"{command_line}\" terminated with exit code: {code}.")
    })
}

fn format_command_line(profile: &Profile) -> String {
    let path = profile.path.display().to_string();
    if profile.args.is_empty() {
        path
    } else {
        let args = profile
            .args
            .iter()
            .map(|a| format!("'{a}'"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{path} {args}")
    }
}
