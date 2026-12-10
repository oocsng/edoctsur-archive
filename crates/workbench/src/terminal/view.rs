//! Terminal view: PTY lifecycle, keyboard/IME input, mouse selection and scrollback.
use super::element::{LEFT_PADDING, resolve_color};
use super::should_skip_shell;
use crate::app::ChordPending;
use crate::colors::{ThemeGlobal, hsla};
use crate::settings::{RightClick, TerminalSettings};
use edoctsur_terminal::{
    Color, KeyMods, Profile, Pty, PtyEvent, Screen, ShellTitleTracker, encode_key, encode_paste,
};
use gpui::{
    App, AsyncApp, Bounds, ClipboardItem, Context, Entity, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, Hsla, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, ScrollDelta, ScrollEvent,
    Styled, UTF16Selection, WeakEntity, Window, canvas, div, point, prelude::*, px, size,
};
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

/// Threshold for classifying a non-zero exit as a launch failure (`terminalProcessManager.ts:54`).
const ERROR_LAUNCH_THRESHOLD_MS: u64 = 500;

/// Events emitted by a `TerminalView` to its owning `Workbench`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalEvent {
    Closed {
        id: u64,
        exit_message: Option<String>,
        failed_during_launch: bool,
        last_input_was_ctrl_d: bool,
    },
    Focused(u64),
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

/// View owning a `TerminalInstance`, pumping PTY output, painting the grid and handling input.
pub struct TerminalView {
    pub instance: TerminalInstance,
    pub(super) focus: FocusHandle,
    pub(super) settings: TerminalSettings,
    command_line: String,
    /// True until `ERROR_LAUNCH_THRESHOLD_MS` elapses (`terminalProcessManager.ts:416-420`).
    launching: bool,
    _launch_timer: Option<gpui::Task<()>>,
    /// Last bytes written to the PTY (`terminalInstance.ts:1788` `xterm.lastInputEvent`).
    last_input: Option<Vec<u8>>,
    _reader: Option<gpui::Task<()>>,
    title_tracker: ShellTitleTracker,
    _title_check: Option<gpui::Task<()>>,
    /// Normalized selection `(start, end)` in buffer line indices and columns, end-exclusive.
    pub(super) selection: Option<((usize, u16), (usize, u16))>,
    drag: Option<DragState>,
    /// Lines scrolled up from the bottom of the normal screen (0 = live bottom).
    pub(super) scroll_offset: usize,
    /// Wheel movement not yet worth a whole line (precision touchpads send fractions).
    scroll_accum: f32,
    /// Active IME composition text (drawn at cursor, not yet committed to shell).
    pub(super) marked_text: String,
    marked_selected: Range<usize>,
    /// Last painted canvas bounds and cell metrics for hit-testing and IME candidate bounds.
    pub(super) bounds: Bounds<Pixels>,
    pub(super) left_pad: f32,
    pub(super) cell_w: f32,
    pub(super) cell_h: f32,
    #[cfg(test)]
    pub(crate) test_writes: Option<Vec<Vec<u8>>>,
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
        Self {
            instance,
            focus,
            settings,
            command_line,
            launching: false,
            _launch_timer: None,
            last_input: None,
            _reader: reader,
            title_tracker: ShellTitleTracker::new(initial_exe),
            _title_check: None,
            selection: None,
            drag: None,
            scroll_offset: 0,
            scroll_accum: 0.0,
            marked_text: String::new(),
            marked_selected: 0..0,
            bounds: Bounds::default(),
            left_pad: LEFT_PADDING,
            cell_w: 8.4,
            cell_h: 14.0,
            #[cfg(test)]
            test_writes: None,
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

        let screen = Screen::new(80, 24, settings.scrollback);
        match Pty::spawn(&profile, &cwd, screen.cols(), screen.rows()) {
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

    fn apply_pty_events(&mut self, chunks: Vec<Vec<u8>>, exited: Option<Option<u32>>, cx: &mut Context<Self>) {
        let old_scrollback = self.instance.screen.scrollback_len();
        let was_alt = self.instance.screen.modes().alt_screen;
        let mut changed = false;
        for bytes in chunks {
            if !bytes.is_empty() {
                self.instance.screen.advance(&bytes);
                changed = true;
            }
        }
        // A selection's line numbers mean nothing in the other buffer.
        if self.instance.screen.modes().alt_screen != was_alt {
            self.selection = None;
            self.drag = None;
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
        if let Some(code_opt) = exited {
            self._title_check = None;
            self.instance.pty = None;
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
        } else if changed && self.instance.pty.is_some() {
            self.schedule_title_check(cx);
        }
        if changed {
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

    pub(crate) fn kill(&mut self) {
        self._reader = None;
        self._title_check = None;
        if let Some(pty) = self.instance.pty.take() {
            pty.kill();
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
                cx.notify();
            }
            "scrollUp" => self.scroll_lines(1, cx),
            "scrollDown" => self.scroll_lines(-1, cx),
            "scrollUpPage" => self.scroll_lines(page, cx),
            "scrollDownPage" => self.scroll_lines(-page, cx),
            "scrollToTop" => self.scroll_lines(i32::MAX, cx),
            "scrollToBottom" => self.scroll_lines(-i32::MAX, cx),
            _ => return false,
        }
        true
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
    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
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

    fn on_left_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.emit(TerminalEvent::Focused(self.instance.id));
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

    fn on_right_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.emit(TerminalEvent::Focused(self.instance.id));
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
        let Some(mut drag) = self.drag else { return };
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

    fn on_left_mouse_up(&mut self, _ev: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(drag) = self.drag.take()
            && drag.moved
            && self.settings.copy_on_selection
        {
            self.copy_selection(cx);
        }
    }

    fn on_scroll_wheel(&mut self, ev: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.scroll_accum += match ev.delta {
            ScrollDelta::Lines(d) => d.y,
            ScrollDelta::Pixels(d) => f32::from(d.y) / self.cell_h.max(1.0),
        };
        let lines = self.scroll_accum.trunc() as i32;
        self.scroll_accum -= lines as f32;
        if lines == 0 {
            return;
        }
        let modes = self.instance.screen.modes();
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg: Hsla = hsla(resolve_color(Color::Default, false, false, &cx.global::<ThemeGlobal>().0));
        let me = cx.entity();
        div()
            .id(("terminal-view", self.instance.id))
            .debug_selector(|| "terminal-view".into())
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_left_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_left_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_left_mouse_up))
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
