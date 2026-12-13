//! The workbench window: owns the layout state and places every part at its layout rectangle.
use crate::colors::{ThemeGlobal, color};
use crate::editor_area::EditorArea;
use crate::explorer::ExplorerState;
use crate::keymap::{Keymap, command_for, is_chord_prefix, key_label};
use crate::layout::*;
use crate::scale::{UiScale, system_scale, ui_scale};
use crate::when::ContextKeys;
use edoctsur_theme::Theme;
use gpui::{
    App, Bounds, Context, Div, FocusHandle, Focusable, IntoElement, KeyDownEvent, Keystroke, MouseButton, MouseMoveEvent, ParentElement,
    Pixels, Render, Stateful, Styled, TitlebarOptions, Window, WindowBounds, WindowOptions, div, point,
    prelude::*, px, size,
};
use std::borrow::Cow;
use std::path::PathBuf;

/// True while a chord waits for its second key. The editor then takes no text, so gpui switches the input method off for
/// the window, as VS Code makes its text area read-only (IME.disable) until the chord ends.
#[derive(Clone, Copy, Default)]
pub struct ChordPending(pub bool);
impl gpui::Global for ChordPending {}

#[derive(Clone, Copy)]
pub(crate) struct CommandPaletteHistoryLimit(pub usize);
impl gpui::Global for CommandPaletteHistoryLimit {}

pub struct ContributionsGlobal(pub edoctsur_extensions::Contributions);
impl gpui::Global for ContributionsGlobal {}

pub struct UserSettingsJson(pub serde_json::Map<String, serde_json::Value>);
impl gpui::Global for UserSettingsJson {}

/// What the status bar shows about the active editor (filled in by the editor view).
#[derive(Clone, Debug, PartialEq)]
pub struct StatusInfo {
    pub line: u32,
    pub column: u32,
    pub selections: usize,
    pub selected_chars: usize,
    pub spaces: u32,
    pub encoding: String,
    pub eol: &'static str,
    pub language: String,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Sash {
    Side,
    Panel,
    TerminalPane { sash_idx: usize, last_x: f32 },
    TerminalTabs { last_x: f32 },
    /// The extension editor's Features list.
    Features { last_x: f32 },
    /// The modal editor's header (`edges` both 0) or edges, from `last`.
    Modal { edges: (i8, i8), last: gpui::Point<gpui::Pixels> },
}

/// Active pointer drag of a terminal tab from the panel tabs list towards the editor area.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct DraggingTerminalTab {
    pub group_idx: usize,
    pub pane_idx: usize,
    pub start: gpui::Point<gpui::Pixels>,
    pub current: gpui::Point<gpui::Pixels>,
    pub active: bool,
}

pub struct Workbench {
    pub layout: LayoutState,
    pub folder: Option<PathBuf>,
    pub activity: usize,
    pub open_menu: Option<usize>,
    pub panel_tab: usize,
    pub hover_panel_tab: Option<usize>,
    pub(crate) hover_terminal_tab: Option<usize>,
    pub hover_activity: Option<usize>,
    pub explorer: Option<ExplorerState>,
    pub area: EditorArea,
    last_title: String,
    pub status: Option<StatusInfo>,
    pub(crate) output: crate::output_view::OutputView,
    pub(crate) problems: crate::problems::ProblemsState,
    pub(crate) references: crate::references::ReferencesState,
    pub search: crate::search_view::SearchViewState,
    pub extensions: crate::extensions_view::ExtensionsViewState,
    /// The side bar shows the References view instead of the activity's.
    pub(crate) show_references: bool,
    pub(crate) sash: Option<Sash>,
    pub(crate) dragging_terminal_tab: Option<DraggingTerminalTab>,
    /// True for compact auxiliary windows opened via `New Terminal Window` (`auxiliaryEditorPart.ts`).
    pub auxiliary: bool,
    /// True while an auxiliary window is in compact mode: hides editor tab strip and status bar (`auxiliaryEditorPart.ts:130,373-387`).
    pub auxiliary_compact: bool,
    /// Per-window Always-on-Top state for auxiliary windows (`windowActions.ts:492-575`).
    pub auxiliary_always_on_top: bool,
    main_workbench: Option<(gpui::AnyWindowHandle, gpui::WeakEntity<Workbench>)>,
    pub(crate) focus: FocusHandle,
    /// The first keystroke of a chord, waiting for the second.
    chord: Option<String>,
    /// The chord message on the left of the status bar.
    pub(crate) chord_message: Option<String>,
    chord_message_hide: Option<gpui::Task<()>>,
    /// Transient status-bar message (Code-OSS `notificationService.status`).
    pub(crate) status_message: Option<String>,
    status_message_hide: Option<gpui::Task<()>>,
    /// Leaves chord mode when no second key comes.
    chord_timeout: Option<gpui::Task<()>>,
    pub(crate) quick: Option<crate::quick_input::QuickInput>,
    pub(crate) dialog: Option<crate::dialog::ActiveDialog>,
    pub(crate) dialog_checked: bool,
    pub(crate) modal: Option<crate::modal_editor::ModalEditor>,
    /// The "Extension Bisect is active" notification.
    pub(crate) bisect_prompt: Option<u64>,
    pub(crate) language_status_hover: bool,
    pub(crate) command_history: crate::quick_input::CommandHistory,
    pub(crate) context_menu: Option<crate::context_menu::ContextMenu>,
    pub notifications: crate::notifications::Notifications,
    pub terminals: crate::terminal::Terminals,
    pub tasks: crate::tasks::TasksState,
    pub(crate) speech: crate::speech::SpeechService,
    pub(crate) terminal_voice: Option<crate::terminal::voice::TerminalVoiceSession>,
    pub(crate) editor_voice: Option<crate::terminal::voice::EditorVoiceSession>,
    pub(crate) import: crate::import::ImportState,
    #[cfg(test)]
    pub(crate) user_dir_override: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UserFile {
    Settings,
    Keybindings,
}

const INVALID_SETTINGS_JSON_ERROR: &str =
    "Unable to write into user settings. Please open the user settings to correct errors/warnings in it and try again.";
const DIRTY_KEYBINDINGS_ERROR: &str =
    "Unable to write because the keybindings configuration file has unsaved changes. Please save it first and then try again.";

fn find_json_key_line(text: &str, key: &str) -> Option<u32> {
    if let Ok(parsed) = jsonc_parser::parse_to_ast(text, &Default::default(), &Default::default())
        && let Some(jsonc_parser::ast::Value::Object(obj)) = parsed.value
        && let Some(prop) = obj.properties.iter().find(|p| p.name.as_str() == key)
    {
        let start = prop.range.start.min(text.len());
        return Some(text[..start].bytes().filter(|&b| b == b'\n').count() as u32);
    }
    let needle = format!("\"{key}\"");
    text.lines().position(|l| l.contains(&needle)).map(|i| i as u32)
}

/// Modifiers in the order ctrl, alt, shift, win, then the key: the spelling KEYMAP uses.
/// Win is kept so a Win combo never matches a binding for the bare key.
pub(crate) fn keystroke_name(k: &Keystroke) -> String {
    let mut s = String::new();
    for (on, name) in [
        (k.modifiers.control, "ctrl-"),
        (k.modifiers.alt, "alt-"),
        (k.modifiers.shift, "shift-"),
        (k.modifiers.platform, "win-"),
    ] {
        if on {
            s += name;
        }
    }
    s + &k.key
}

/// `keystroke_name` in the spelling bindings use. Windows reports Shift+` as "~" with shift
/// dropped, so the platform mapper puts it back to "shift-`". A user binding written the raw way still wins.
pub(crate) fn bound_keystroke_name(k: &Keystroke, cx: &App) -> String {
    let raw = keystroke_name(k);
    let user_has_raw = cx
        .try_global::<Keymap>()
        .is_some_and(|km| km.user_bindings().iter().any(|b| b.keys.split(' ').any(|part| part == raw)));
    if user_has_raw {
        return raw;
    }
    let mapped = cx.keyboard_mapper().map_key_equivalent(k.clone(), false);
    keystroke_name(&Keystroke { modifiers: *mapped.modifiers(), key: mapped.key().to_string(), key_char: None })
}

pub(crate) fn at(r: Rect) -> Div {
    div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h))
}

impl Workbench {
    pub(crate) fn new(folder: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_rem_size(px(16.0 * ui_scale(cx)));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Like VS Code, a chord ends when the window loses focus.
        cx.observe_window_activation(window, |wb, window, cx| {
            let active = window.is_window_active();
            if !active && wb.chord.is_some() {
                wb.leave_chord(cx);
                cx.notify();
            }
            if !wb.auxiliary
                && let Some(g) = cx.try_global::<crate::exthost::ExtHostGlobal>()
            {
                let svc = g.0.clone();
                svc.read(cx).on_window_focus_changed(active, cx);
            }
        })
        .detach();
        if let Some(lsp) = cx.try_global::<crate::lsp::LanguageServersGlobal>() {
            let lsp = lsp.0.clone();
            let f = folder.clone();
            lsp.update(cx, |s, _| s.set_folder(f));
            cx.observe(&lsp, |_, _, cx| cx.notify()).detach();
        }
        if let Some(oc) = cx.try_global::<crate::exthost::OutputChannelsGlobal>() {
            let oc = oc.0.clone();
            cx.observe(&oc, |_, _, cx| cx.notify()).detach();
        }
        if let Some(eh) = cx.try_global::<crate::exthost::ExtHostGlobal>() {
            let eh = eh.0.clone();
            let f = folder.clone();
            let win_handle = window.window_handle();
            let weak_wb = cx.weak_entity();
            eh.update(cx, |s, _| s.attach_workbench_if_unset(win_handle, weak_wb, f));
            cx.observe(&eh, |_, _, cx| cx.notify()).detach();
        }
        cx.on_release(|wb: &mut Workbench, cx| {
            wb.kill_all_terminals(cx);
        })
        .detach();
        Self {
            layout: LayoutState::default(),
            explorer: folder.clone().map(|f| ExplorerState::new(f, cx)),
            area: EditorArea::default(),
            last_title: String::new(),
            folder,
            activity: 0,
            open_menu: None,
            panel_tab: 0,
            hover_panel_tab: None,
            hover_terminal_tab: None,
            hover_activity: None,
            status: None,
            output: crate::output_view::OutputView::new(cx),
            problems: crate::problems::ProblemsState::default(),
            references: crate::references::ReferencesState::default(),
            search: crate::search_view::SearchViewState::new(cx),
            extensions: crate::extensions_view::ExtensionsViewState::new(cx),
            show_references: false,
            sash: None,
            dragging_terminal_tab: None,
            auxiliary: false,
            auxiliary_compact: false,
            auxiliary_always_on_top: false,
            main_workbench: None,
            focus,
            chord: None,
            chord_message: None,
            chord_message_hide: None,
            status_message: None,
            status_message_hide: None,
            chord_timeout: None,
            quick: None,
            dialog: None,
            dialog_checked: false,
            modal: None,
            bisect_prompt: None,
            language_status_hover: false,
            command_history: crate::quick_input::CommandHistory::new(
                cx.try_global::<CommandPaletteHistoryLimit>().map_or(50, |h| h.0),
            ),
            context_menu: None,
            notifications: crate::notifications::Notifications::default(),
            terminals: crate::terminal::Terminals::default(),
            tasks: crate::tasks::TasksState::default(),
            speech: crate::speech::SpeechService::with_default_provider(),
            terminal_voice: None,
            editor_voice: None,
            import: crate::import::ImportState::default(),
            #[cfg(test)]
            user_dir_override: None,
        }
    }

    /// Creates a compact auxiliary editor window (`auxiliaryEditorPart.ts:126-265`).
    pub(crate) fn new_auxiliary(
        folder: Option<PathBuf>,
        main_workbench: (gpui::AnyWindowHandle, gpui::WeakEntity<Workbench>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut wb = Self::new(folder, window, cx);
        wb.auxiliary = true;
        wb.auxiliary_compact = true;
        wb.main_workbench = Some(main_workbench);
        wb.layout.sidebar_visible = false;
        wb.layout.panel_visible = false;
        wb
    }

    pub(crate) fn terminal_settings(&self, cx: &App) -> crate::settings::TerminalSettings {
        #[cfg(test)]
        if let Some(dir) = &self.user_dir_override {
            if let Ok(text) = std::fs::read_to_string(dir.join("settings.json"))
                && let Ok(s) = crate::settings::parse_terminal_settings(&text)
            {
                return s;
            }
            return crate::settings::TerminalSettings::default();
        }
        cx.try_global::<crate::settings::TerminalSettings>().cloned().unwrap_or_default()
    }

    pub(crate) fn terminal_profiles(&self, cx: &App) -> (Vec<edoctsur_terminal::Profile>, Option<String>) {
        let settings = self.terminal_settings(cx);
        let wsl = if settings.use_wsl_profiles { edoctsur_terminal::wsl_distros() } else { Vec::new() };
        let profiles = edoctsur_terminal::windows_profiles(
            settings.profiles.as_ref(),
            &|k| std::env::var(k).ok(),
            &|p| p.exists(),
            &edoctsur_terminal::fs_read_dir_names,
            &wsl,
        );
        (profiles, settings.default_profile)
    }

    fn default_terminal_cwd(&self, settings: &crate::settings::TerminalSettings) -> PathBuf {
        settings
            .cwd
            .clone()
            .or_else(|| self.folder.clone())
            .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    fn spawn_terminal_view(
        &mut self,
        profile: Option<edoctsur_terminal::Profile>,
        cwd: PathBuf,
        settings: &crate::settings::TerminalSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Entity<crate::terminal::TerminalView>> {
        let id = Self::alloc_terminal_id();
        let view = match crate::terminal::TerminalView::try_spawn(id, profile, cwd, settings, cx) {
            Ok(view) => view,
            Err(msg) => {
                self.notify_terminal_exit(msg, window, cx);
                if self.terminals.is_empty() && self.panel_tab == 3 {
                    self.layout.panel_visible = false;
                }
                cx.notify();
                return None;
            }
        };
        self.subscribe_terminal_events(&view, window, cx);
        Some(view)
    }

    pub(crate) fn alloc_terminal_id() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_TERMINAL_ID: AtomicU64 = AtomicU64::new(1);
        NEXT_TERMINAL_ID.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn subscribe_terminal_events(
        &mut self,
        view: &gpui::Entity<crate::terminal::TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(view, window, |wb, _, ev: &crate::terminal::TerminalEvent, window, cx| match ev {
            crate::terminal::TerminalEvent::Closed {
                id: closed_id,
                exit_message,
                failed_during_launch,
                last_input_was_ctrl_d,
            } => {
                if let Some(msg) = exit_message {
                    // shortcut: terminal.integrated.showExitAlert is fixed at its default (true); add the setting when someone needs it off.
                    let show_exit_alert = true;
                    // terminalInstance.ts:1786-1793
                    if *failed_during_launch || (show_exit_alert && !*last_input_was_ctrl_d) {
                        wb.notify_terminal_exit(msg.clone(), window, cx);
                    }
                }
                if let Some((gi, pi)) = wb.terminals.find_by_id(*closed_id, cx) {
                    wb.close_terminal_pane(gi, pi, false, window, cx);
                } else if let Some((tab_id, _)) = wb.area.find_terminal_tab(*closed_id, cx) {
                    wb.close_tab(tab_id, window, cx);
                }
            }
            crate::terminal::TerminalEvent::Focused(focused_id) => {
                if let Some((gi, pi)) = wb.terminals.find_by_id(*focused_id, cx) {
                    wb.terminals.active_group = gi;
                    wb.terminals.groups[gi].active_pane = pi;
                    wb.on_terminal_active_changed(Some(*focused_id), cx);
                    cx.notify();
                }
            }
            crate::terminal::TerminalEvent::ShowCommandMenu {
                id,
                command_index,
                right_click,
                position,
            } => {
                let view = wb
                    .terminals
                    .find_by_id(*id, cx)
                    .and_then(|(gi, pi)| wb.terminals.groups[gi].panes.get(pi).cloned())
                    .or_else(|| wb.area.find_terminal_tab(*id, cx).map(|(_, v)| v));
                if let Some(view) = view {
                    wb.show_terminal_command_menu(view, *command_index, *right_click, *position, cx);
                }
            }
            crate::terminal::TerminalEvent::WriteSetting { key, value } => {
                wb.write_setting(None, key, Some(value), window, cx);
            }
            crate::terminal::TerminalEvent::OpenSettings { query } => {
                wb.open_settings_filtered(query, window, cx);
            }
            crate::terminal::TerminalEvent::ShowInitialHintMenu { id: _, position } => {
                wb.show_initial_hint_menu(*position, cx);
            }
            crate::terminal::TerminalEvent::TaskOutputExited { id, exit_code } => {
                wb.on_task_terminal_exited(*id, *exit_code, window, cx);
            }
            crate::terminal::TerminalEvent::TaskDiagnostics { id, owner, diagnostics } => {
                wb.on_task_diagnostics(*id, owner.clone(), diagnostics.clone(), cx);
            }
            crate::terminal::TerminalEvent::TaskCloseRequested(id) => {
                if let Some((gi, pi)) = wb.terminals.find_by_id(*id, cx) {
                    wb.close_terminal_pane(gi, pi, true, window, cx);
                }
            }
            crate::terminal::TerminalEvent::StopVoice => {
                wb.stop_terminal_voice(true, cx);
            }
        })
        .detach();
    }

    /// Shows Code-OSS's terminal exit/launch Error notification with "Open Help" (`terminalInstance.ts:1789-1793`).
    fn notify_terminal_exit(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        use crate::notifications::{NotificationAction, Severity};
        let action = NotificationAction {
            id: "workbench.action.terminal.launchHelp",
            label: "Open Help".into(),
            run: std::rc::Rc::new(|wb, window, cx| {
                wb.run_command("workbench.action.terminal.launchHelp", window, cx);
            }),
        };
        self.notify(Severity::Error, message, vec![action], window, cx);
    }

    pub(crate) fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_terminal_with_profile(None, window, cx);
    }

    pub(crate) fn new_terminal_with_profile(
        &mut self,
        explicit_profile: Option<edoctsur_terminal::Profile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = self.terminal_settings(cx);
        let profile = explicit_profile.or_else(|| {
            let (profiles, default_name) = self.terminal_profiles(cx);
            edoctsur_terminal::default_profile(&profiles, default_name.as_deref()).cloned()
        });
        let cwd = self.default_terminal_cwd(&settings);
        let Some(view) = self.spawn_terminal_view(profile, cwd, &settings, window, cx) else {
            return;
        };
        if self.auxiliary {
            self.open_terminal_in_editor(view, window, cx);
            return;
        }
        window.focus(&view.focus_handle(cx), cx);
        self.terminals.push_group(view);
        cx.notify();
    }

    /// Splits the target (or active) terminal group by adding a pane right after the active pane,
    /// inheriting its cwd. Creates a new terminal if none exist yet.
    pub(crate) fn split_terminal_with_profile(
        &mut self,
        explicit_profile: Option<edoctsur_terminal::Profile>,
        target: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminals.is_empty() {
            self.new_terminal_with_profile(explicit_profile, window, cx);
            return;
        }
        let gi = target.map_or(self.terminals.active_group, |(g, _)| g).min(self.terminals.groups.len() - 1);
        let pi = target
            .map_or(self.terminals.groups[gi].active_pane, |(_, p)| p)
            .min(self.terminals.groups[gi].panes.len().saturating_sub(1));
        self.terminals.active_group = gi;
        self.terminals.groups[gi].active_pane = pi;

        let settings = self.terminal_settings(cx);
        let profile = explicit_profile.or_else(|| {
            let (profiles, default_name) = self.terminal_profiles(cx);
            edoctsur_terminal::default_profile(&profiles, default_name.as_deref()).cloned()
        });
        let cwd = self.terminals.groups[gi]
            .panes
            .get(pi)
            .map(|v| v.read(cx).cwd().clone())
            .unwrap_or_else(|| self.default_terminal_cwd(&settings));
        let Some(view) = self.spawn_terminal_view(profile, cwd, &settings, window, cx) else {
            return;
        };
        window.focus(&view.focus_handle(cx), cx);
        self.terminals.groups[gi].insert_after_active(view);
        self.terminals.created = true;
        cx.notify();
    }

    pub(crate) fn kill_terminal_pane(&mut self, group_idx: usize, pane_idx: usize, cx: &mut Context<Self>) {
        if group_idx >= self.terminals.groups.len() {
            return;
        }
        let Some(view) = self.terminals.groups[group_idx].remove_pane(pane_idx) else {
            return;
        };
        let disposed_id = view.read(cx).instance.id;
        self.on_terminal_disposed(disposed_id, cx);
        view.update(cx, |v, _| v.kill());
        if self.terminals.groups[group_idx].panes.is_empty() {
            self.terminals.groups.remove(group_idx);
            if group_idx < self.terminals.active_group {
                self.terminals.active_group -= 1;
            }
            self.terminals.active_group = self.terminals.active_group.min(self.terminals.groups.len().saturating_sub(1));
        }
        cx.notify();
    }

    /// Creates a new terminal directly in the editor area (`terminalActions.ts:315-354`, `terminalEditorService.ts:140-175`).
    pub(crate) fn create_terminal_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.terminal_settings(cx);
        let profile = {
            let (profiles, default_name) = self.terminal_profiles(cx);
            edoctsur_terminal::default_profile(&profiles, default_name.as_deref()).cloned()
        };
        let cwd = self.default_terminal_cwd(&settings);
        let Some(view) = self.spawn_terminal_view(profile, cwd, &settings, window, cx) else {
            return;
        };
        self.open_terminal_in_editor(view, window, cx);
    }

    /// Hosts an existing `TerminalView` as a pinned tab in the editor area (`terminalEditorService.ts:140-175`).
    pub(crate) fn open_terminal_in_editor(
        &mut self,
        view: gpui::Entity<crate::terminal::TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = view.read(cx).title().to_string();
        let tab_id = self.area.model.open_custom(title);
        self.area.content.insert(tab_id, crate::editor_area::TabContent::Terminal(view));
        self.terminals.created = true;
        self.tabs_changed(true, window, cx);
    }

    /// Moves a panel terminal pane into the editor area without killing its PTY (`terminalService.ts:800-811`).
    pub(crate) fn move_terminal_to_editor(
        &mut self,
        group_idx: usize,
        pane_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if group_idx >= self.terminals.groups.len() {
            return;
        }
        let Some(view) = self.terminals.groups[group_idx].remove_pane(pane_idx) else {
            return;
        };
        if self.terminals.groups[group_idx].panes.is_empty() {
            self.terminals.groups.remove(group_idx);
            if group_idx < self.terminals.active_group {
                self.terminals.active_group -= 1;
            }
            self.terminals.active_group = self.terminals.active_group.min(self.terminals.groups.len().saturating_sub(1));
        }
        if self.terminals.is_empty() && self.panel_tab == 3 {
            self.layout.panel_visible = false;
        }
        self.open_terminal_in_editor(view, window, cx);
    }

    /// Moves a terminal editor tab back into the panel without killing its PTY (`terminalService.ts:817-855`).
    pub(crate) fn move_terminal_tab_to_panel(
        &mut self,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(crate::editor_area::TabContent::Terminal(view)) = self.area.content.remove(&tab_id) else {
            return;
        };
        self.area.model.force_close(tab_id);
        self.tabs_changed(false, window, cx);
        if self.auxiliary {
            if let Some((main_win, main_wb)) = self.main_workbench.clone() {
                cx.defer(move |cx| {
                    let _ = main_win.update(cx, |_, main_window, cx| {
                        let _ = main_wb.update(cx, |wb, cx| {
                            wb.attach_terminal_to_panel(view, main_window, cx);
                        });
                    });
                });
            }
            return;
        }
        self.terminals.push_group(view.clone());
        self.layout.panel_visible = true;
        self.panel_tab = 3;
        window.focus(&view.focus_handle(cx), cx);
        cx.notify();
    }

    fn attach_terminal_to_panel(
        &mut self,
        view: gpui::Entity<crate::terminal::TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.subscribe_terminal_events(&view, window, cx);
        self.terminals.push_group(view.clone());
        self.layout.panel_visible = true;
        self.panel_tab = 3;
        window.focus(&view.focus_handle(cx), cx);
        cx.notify();
    }

    /// Sets the per-window always-on-top state and applies OS z-order on Windows (`windowActions.ts:492-575`,
    /// `auxiliaryWindow.ts` `setAlwaysOnTop`).
    fn set_window_always_on_top(&mut self, always_on_top: bool, window: &Window) {
        self.auxiliary_always_on_top = always_on_top;
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
            };
            if let Ok(RawWindowHandle::Win32(h)) = HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
                let hwnd = HWND(h.hwnd.get() as *mut _);
                let insert_after = if always_on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
                // SAFETY: `hwnd` is the live Win32 handle of `window`; `SetWindowPos` with NOMOVE|NOSIZE|NOACTIVATE only updates z-order.
                unsafe {
                    let _ = SetWindowPos(hwnd, Some(insert_after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
        }
    }

    /// Computes default bounds for a new auxiliary window relative to the active window.
    /// Source: Code-OSS `auxiliaryWindowService.ts:333-364`, `window.ts:579` (`DEFAULT_AUX_WINDOW_SIZE` = 1024x768).
    pub(crate) fn auxiliary_window_bounds(active: Bounds<Pixels>) -> Bounds<Pixels> {
        let width = 1024.0_f32;
        let height = 768.0_f32;
        let ax = f32::from(active.origin.x);
        let ay = f32::from(active.origin.y);
        let aw = f32::from(active.size.width);
        let ah = f32::from(active.size.height);
        let mut x = (ax + aw / 2.0 - width / 2.0).max(0.0);
        let mut y = (ay + ah / 2.0 - height / 2.0).max(0.0);
        if (x - ax).abs() < 0.5 && (y - ay).abs() < 0.5 {
            x += 30.0;
            y += 30.0;
        }
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    /// Opens a compact auxiliary window whose editor area hosts a new terminal editor.
    /// Source: Code-OSS `terminalActions.ts:356-374`, `auxiliaryWindowService.ts:331-364`, `auxiliaryEditorPart.ts:126-265`.
    pub(crate) fn open_new_terminal_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_auxiliary_window("Terminal", window, cx, |wb, window, cx| {
            wb.create_terminal_editor(window, cx);
        });
    }

    /// Opens a compact auxiliary window and lets `fill` put an editor in it.
    pub(crate) fn open_auxiliary_window(
        &mut self,
        title: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        fill: impl FnOnce(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
    ) {
        let main_target = self
            .main_workbench
            .clone()
            .unwrap_or_else(|| (window.window_handle(), cx.entity().downgrade()));
        let folder = self.folder.clone();
        #[cfg(test)]
        let user_dir_override = self.user_dir_override.clone();
        let bounds = Self::auxiliary_window_bounds(window.bounds());
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                ..Default::default()
            },
            move |aux_window, cx| {
                let wb = cx.new(|cx| {
                    let mut wb = Workbench::new_auxiliary(folder, main_target, aux_window, cx);
                    #[cfg(test)]
                    {
                        wb.user_dir_override = user_dir_override;
                    }
                    fill(&mut wb, aux_window, cx);
                    wb
                });
                let closing = wb.clone();
                aux_window.on_window_should_close(cx, move |window, cx| {
                    closing.update(cx, |wb, cx| wb.should_close(window, cx))
                });
                wb
            },
        )
        .detach();
    }

    /// Kills every terminal owned by this window (panel panes and editor tabs).
    /// Terminals that were detached/moved out before close are no longer present and stay alive.
    pub(crate) fn kill_all_terminals(&mut self, cx: &mut gpui::App) {
        let mut views: Vec<gpui::Entity<crate::terminal::TerminalView>> = Vec::new();
        for group in self.terminals.groups.drain(..) {
            views.extend(group.panes);
        }
        self.terminals.active_group = 0;
        for c in self.area.content.values() {
            if let crate::editor_area::TabContent::Terminal(v) = c {
                views.push(v.clone());
            }
        }
        for v in views {
            v.update(cx, |v, _| v.kill());
        }
    }

    pub(crate) fn open_select_default_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(test))]
        if self.terminal_settings(cx).use_wsl_profiles {
            edoctsur_terminal::refresh_wsl_distros();
        }
        let (profiles, default_name) = self.terminal_profiles(cx);
        let resolved: Vec<_> = profiles.into_iter().filter(|p| p.path.exists()).collect();
        let current_default = edoctsur_terminal::default_profile(&resolved, default_name.as_deref())
            .map(|p| p.name.clone());
        let items = resolved
            .into_iter()
            .map(|p| {
                let is_default = current_default.as_deref() == Some(p.name.as_str());
                crate::quick_input::QuickItem {
                    label: p.name.clone(),
                    label_hits: Vec::new(),
                    description: Some(if is_default {
                        format!("{} (Default)", p.path.display())
                    } else {
                        p.path.display().to_string()
                    }),
                    description_hits: Vec::new(),
                    keybinding: None,
                    icon: Some(p.icon.clone().into()),
                    action: crate::quick_input::QuickAction::SetDefaultProfile(p),
                    separator: None,
                }
            })
            .collect();
        self.open_quick_pick("Select your default terminal profile", items, window, cx);
    }

    /// Writes `terminal.integrated.defaultProfile.windows`, and when `profile` is auto-detected,
    /// persists it into `terminal.integrated.profiles.windows` first so it stays configured
    /// (Code-OSS `terminalProfileQuickpick.ts:62-77,225-234`).
    pub(crate) fn set_default_terminal_profile(
        &mut self,
        profile: &edoctsur_terminal::Profile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if profile.auto_detected {
            let profile_val = profile_to_setting_value(profile);
            let default_val = serde_json::Value::String(profile.name.clone());
            let name = profile.name.as_str();
            if let Err(err) = self.edit_user_file_with(
                UserFile::Settings,
                |text| {
                    let fmt = crate::json_edit::detect_format(text);
                    let with_profile = crate::json_edit::set_property(
                        text,
                        &[
                            crate::json_edit::Seg::Key("terminal.integrated.profiles.windows"),
                            crate::json_edit::Seg::Key(name),
                        ],
                        Some(&profile_val),
                        fmt,
                    )?;
                    crate::json_edit::set_property(
                        &with_profile,
                        &[crate::json_edit::Seg::Key("terminal.integrated.defaultProfile.windows")],
                        Some(&default_val),
                        fmt,
                    )
                },
                window,
                cx,
            ) {
                self.show_error(err, String::new(), window, cx);
            }
        } else {
            let val = serde_json::Value::String(profile.name.clone());
            self.write_setting(None, "terminal.integrated.defaultProfile.windows", Some(&val), window, cx);
        }
    }

    pub fn folder_name(&self) -> Option<String> {
        self.folder.as_ref().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
    }

    /// VS Code's window.title format: `<dirty><file> - <folder> - <app>`, leaving out what is missing.
    pub fn title(&self) -> String {
        let active = self.area.model.active().and_then(|id| self.area.model.get(id));
        let file = active.map(|t| format!("{}{}", if t.dirty { "\u{25cf} " } else { "" }, t.title));
        [file, self.folder_name(), Some("edoctsur".to_string())].into_iter().flatten().collect::<Vec<_>>().join(" - ")
    }

    /// Shows a transient message on the left of the status bar (Code-OSS `notificationService.status`).
    pub fn status_message(&mut self, text: impl Into<String>, hide_after: std::time::Duration, cx: &mut Context<Self>) {
        self.status_message = Some(text.into());
        self.status_message_hide = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(hide_after).await;
            let _ = this.update(cx, |wb, cx| {
                wb.status_message = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Schedules extension-host startup activation hooks after the first frame is painted:
    /// `*` on the first frame, `onStartupFinished` 1 s later, and `workspaceContains:` on a background thread.
    pub(crate) fn start_exthost_hooks(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.auxiliary {
            return;
        }
        let folder = self.folder.clone();
        let workbench = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            let Some(g) = cx.try_global::<crate::exthost::ExtHostGlobal>() else {
                return;
            };
            let svc = g.0.clone();
            svc.update(cx, |s, cx| s.fire("*", cx));

            let svc_finished = svc.clone();
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                cx.update(|cx| {
                    svc_finished.update(cx, |s, cx| s.fire("onStartupFinished", cx));
                });
            })
            .detach();

            if let Some(root) = folder {
                svc.update(cx, |s, cx| s.scan_workspace_contains(root, cx));
            }

            // Extension updates are checked only now, after the first frame.
            if let Some(installed) = cx.try_global::<crate::extensions::InstalledGlobal>().map(|g| g.0.clone()) {
                installed.update(cx, |s, cx| s.start_update_checks(cx));
            }
            let _ = workbench.update(cx, |wb, cx| wb.show_bisect_prompt(window, cx));
        });
    }

    /// Runs a command by its VS Code id; false when nothing here handles it.
    pub fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Closing an editor closes the modal one.
        if self.modal.is_some()
            && matches!(
                id,
                "workbench.action.closeActiveEditor"
                    | "workbench.action.closeAllEditors"
                    | "workbench.action.closeEditorsInGroup"
                    | "workbench.action.closeUnmodifiedEditors"
            )
        {
            self.close_modal(window, cx);
            return true;
        }
        match id {
            "extension.bisect.start" => self.start_bisect(window, cx),
            "extension.bisect.next" => self.next_bisect(None, window, cx),
            "extension.bisect.stop" => self.stop_bisect(window, cx),
            "workbench.action.restartExtensionHost" => {
                if let Some(g) = cx.try_global::<crate::exthost::ExtHostGlobal>() {
                    let svc = g.0.clone();
                    svc.update(cx, |s, cx| s.restart(cx));
                    crate::exthost::decorations::clear_editors(self, cx);
                }
            }
            "workbench.action.toggleSidebarVisibility" => self.layout.sidebar_visible = !self.layout.sidebar_visible,
            "workbench.action.togglePanel" => self.layout.panel_visible = !self.layout.panel_visible,
            // Code-OSS `panelActions.ts:307-316`.
            "workbench.action.toggleMaximizedPanel" => {
                if !self.layout.panel_visible {
                    self.layout.panel_visible = true;
                    self.layout.panel_maximized = true;
                } else {
                    self.layout.panel_maximized = !self.layout.panel_maximized;
                }
            }
            "workbench.actions.view.problems" => {
                if self.layout.panel_visible && self.panel_tab == 0 {
                    self.layout.panel_visible = false;
                } else {
                    self.panel_tab = 0;
                    self.layout.panel_visible = true;
                }
            }
            "workbench.output.action.clearOutput" => self.clear_output(cx),
            "workbench.output.action.toggleAutoScroll" => self.toggle_output_scroll_lock(cx),
            "workbench.action.openActiveLogOutputFile" => self.open_output_in_editor(false, window, cx),
            "workbench.action.openActiveLogOutputFileInNewWindow" => self.open_output_in_editor(true, window, cx),
            "workbench.action.saveActiveLogOutputAs" => self.save_active_output_as(window, cx),
            "workbench.action.exportLogs" => self.export_logs(window, cx),
            "workbench.action.output.addCompoundLog" => self.add_compound_log(window, cx),
            "workbench.action.importLog" => self.import_log(window, cx),
            "workbench.action.output.toggleOutput" => {
                if self.layout.panel_visible && self.panel_tab == 1 {
                    self.layout.panel_visible = false;
                } else {
                    self.panel_tab = 1;
                    self.layout.panel_visible = true;
                }
            }
            "workbench.view.explorer" => {
                self.activity = 0;
                self.show_references = false;
                self.layout.sidebar_visible = true;
            }
            "workbench.view.extensions" => self.show_extensions_view(window, cx),
            "workbench.action.showRuntimeExtensions" => self.open_running_extensions(window, cx),
            "workbench.extensions.action.extensionHostProfile" => self.start_extension_host_profile(window, cx),
            "workbench.extensions.action.stopExtensionHostProfile" => self.stop_extension_host_profile(cx),
            "workbench.action.extensionHostProfiler.stop" => self.stop_extension_host_profile_and_show(window, cx),
            "workbench.extensions.action.saveExtensionHostProfile" => self.save_extension_host_profile(cx),
            "workbench.extensions.action.debugExtensionHost" => self.debug_extension_host(window, cx),
            "workbench.extensions.action.installVSIX" => self.install_from_vsix(window, cx),
            "edoctsur.installExtensionById" => self.ask_extension_id(window, cx),
            "workbench.extensions.action.installedExtensions" => {
                self.show_extensions_view(window, cx);
                self.set_extensions_query("@installed ", cx);
            }
            "workbench.extensions.action.showRecommendedExtensions" => {
                self.show_extensions_view(window, cx);
                self.set_extensions_query("@recommended ", cx);
            }
            "workbench.extensions.action.checkForUpdates" => self.check_extension_updates(window, cx),
            "workbench.extensions.action.updateAllExtensions" => self.update_all_extensions(window, cx),
            "workbench.action.findInFiles" => self.focus_search(false, window, cx),
            "workbench.action.replaceInFiles" => self.focus_search(true, window, cx),
            "workbench.action.showCommands" => self.open_quick(">", window, cx),
            "workbench.action.quickOpen" => self.open_quick("", window, cx),
            "workbench.action.gotoLine" => self.open_quick(":", window, cx),
            "workbench.action.files.openFolder" => self.pick_folder(window, cx),
            "workbench.action.openGlobalKeybindingsFile" => {
                self.open_user_json(
                    self.user_file_path(UserFile::Keybindings),
                    crate::keybindings::INITIAL_KEYBINDINGS_JSON,
                    window,
                    cx,
                );
            }
            "workbench.action.openSettingsJson" => {
                self.open_user_json(
                    self.user_file_path(UserFile::Settings),
                    crate::keybindings::INITIAL_SETTINGS_JSON,
                    window,
                    cx,
                );
            }
            "workbench.action.openSettings" | "workbench.action.openSettings2" => {
                self.open_settings(window, cx);
            }
            "workbench.action.openGlobalKeybindings" => {
                self.open_keybindings(window, cx);
            }
            "workbench.action.quit" => {
                self.request_quit(window, cx);
                return true;
            }
            "notifications.hideToasts" => {
                self.hide_toasts(cx);
            }
            "notifications.hideList" => {
                self.hide_notifications_center(cx);
            }
            "notifications.toggleList" => {
                self.toggle_notifications_center(cx);
            }
            "notifications.clearAll" => {
                self.clear_all_notifications(cx);
            }
            "workbench.action.terminal.launchHelp" => {
                // terminalActions.ts:124-135
                cx.open_url("https://aka.ms/vscode-troubleshoot-terminal-launch");
            }
            // Code-OSS `auxiliaryEditorPart.ts:50-107`: compact mode commands for auxiliary windows.
            "workbench.action.toggleCompactAuxiliaryWindow" if self.auxiliary => {
                self.auxiliary_compact = !self.auxiliary_compact;
            }
            "workbench.action.enableCompactAuxiliaryWindow" if self.auxiliary => {
                self.auxiliary_compact = true;
            }
            "workbench.action.disableCompactAuxiliaryWindow" if self.auxiliary => {
                self.auxiliary_compact = false;
            }
            // Code-OSS `windowActions.ts:492-575`: always-on-top commands for auxiliary windows.
            "workbench.action.toggleWindowAlwaysOnTop" if self.auxiliary => {
                self.set_window_always_on_top(!self.auxiliary_always_on_top, window);
            }
            "workbench.action.enableWindowAlwaysOnTop" if self.auxiliary => {
                self.set_window_always_on_top(true, window);
            }
            "workbench.action.disableWindowAlwaysOnTop" if self.auxiliary => {
                self.set_window_always_on_top(false, window);
            }
            "workbench.action.editorDictation.start" => {
                self.start_editor_dictation(window, cx);
            }
            "workbench.action.editorDictation.stop" => {
                self.stop_editor_dictation(cx);
            }
            _ if self.run_import_command(id, window, cx) => {}
            _ if self.run_tasks_command(id, window, cx) => {}
            _ if self.run_terminal_command(id, window, cx) => {}
            _ if self.run_area_command(id, window, cx) => {}
            _ => return false,
        }
        cx.notify();
        true
    }

/// Where VS Code starts the Open Folder dialog: the folder above the open one, else the active file's folder, else home.
    fn folder_dialog_start(&self, cx: &App) -> Option<PathBuf> {
        let file_dir = || self.area.active_view().and_then(|v| v.read(cx).path.as_deref()?.parent().map(PathBuf::from));
        self.folder.as_deref().map(|f| f.parent().unwrap_or(f).to_path_buf()).or_else(file_dir).or_else(std::env::home_dir)
    }

    fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.folder_dialog_start(cx);
        let chosen = crate::folder_dialog::pick_folder(window, start, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(folder) = chosen.await {
                this.update_in(cx, |wb, _window, cx| {
                    wb.folder = Some(folder);
                    wb.explorer = wb.folder.clone().map(|f| ExplorerState::new(f, cx));
                    if let Some(lsp) = cx.try_global::<crate::lsp::LanguageServersGlobal>() {
                        let lsp = lsp.0.clone();
                        let f = wb.folder.clone();
                        lsp.update(cx, |s, _| s.set_folder(f));
                    }
                    if let Some(eh) = cx.try_global::<crate::exthost::ExtHostGlobal>() {
                        let eh = eh.0.clone();
                        let f = wb.folder.clone();
                        eh.update(cx, |s, _| s.set_folder(f));
                    }
                    // Another workspace, other extensions enabled.
                    crate::extensions::apply_change(cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn open_user_json(&mut self, path: Option<PathBuf>, initial: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = path else { return };
        if !path.exists() {
            if let Some(parent) = path.parent()
                && let Err(e) = std::fs::create_dir_all(parent)
            {
                self.show_error(format!("Unable to create '{}'", parent.display()), e.to_string(), window, cx);
                return;
            }
            if let Err(e) = std::fs::write(&path, initial) {
                self.show_error(format!("Unable to create '{}'", path.display()), e.to_string(), window, cx);
                return;
            }
        }
        self.open_path(path, false, window, cx);
    }

    pub(crate) fn user_dir(&self) -> Option<PathBuf> {
        #[cfg(test)]
        if let Some(dir) = &self.user_dir_override {
            return Some(dir.clone());
        }
        crate::settings::user_settings_path().and_then(|p| p.parent().map(PathBuf::from))
    }

    pub(crate) fn user_file_path(&self, file: UserFile) -> Option<PathBuf> {
        #[cfg(test)]
        if let Some(dir) = &self.user_dir_override {
            let name = match file {
                UserFile::Settings => "settings.json",
                UserFile::Keybindings => "keybindings.json",
            };
            return Some(dir.join(name));
        }
        match file {
            UserFile::Settings => crate::settings::user_settings_path(),
            UserFile::Keybindings => crate::settings::user_keybindings_path(),
        }
    }

    pub(crate) fn find_open_text_tab(&self, target: &std::path::Path, cx: &App) -> Option<(u64, gpui::Entity<crate::editor_view::EditorView>)> {
        self.area.content.iter().find_map(|(&id, c)| match c {
            crate::editor_area::TabContent::Text(v) if v.read(cx).path.as_deref() == Some(target) => Some((id, v.clone())),
            _ => None,
        })
    }

    pub(crate) fn read_user_file_text(&self, file: UserFile, cx: &App) -> Option<String> {
        let target = self.user_file_path(file)?;
        if let Some((_, view)) = self.find_open_text_tab(&target, cx) {
            let buf = &view.read(cx).state.buffer;
            return Some(buf.text_in(edoctsur_text::Range {
                start: edoctsur_text::Position { line: 0, column: 0 },
                end: edoctsur_text::Position { line: u32::MAX, column: u32::MAX },
            }));
        }
        std::fs::read_to_string(&target).ok()
    }

    pub(crate) fn edit_user_file(
        &mut self,
        file: UserFile,
        path: &[crate::json_edit::Seg<'_>],
        value: Option<&serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.edit_user_file_with(
            file,
            |current_text| {
                let fmt = crate::json_edit::detect_format(current_text);
                crate::json_edit::set_property(current_text, path, value, fmt)
            },
            window,
            cx,
        )
    }

    pub(crate) fn edit_user_file_with(
        &mut self,
        file: UserFile,
        transform: impl FnOnce(&str) -> Result<String, String>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let target = self
            .user_file_path(file)
            .ok_or_else(|| "Unable to resolve user configuration path.".to_string())?;
        self.sync_dirty(cx);

        let open_tab = self.find_open_text_tab(&target, cx);
        if let Some((_, ref view)) = open_tab
            && view.read(cx).state.buffer.is_dirty()
            && file == UserFile::Keybindings
        {
            return Err(DIRTY_KEYBINDINGS_ERROR.to_string());
        }

        let current_text = if let Some((_, ref view)) = open_tab {
            let buf = &view.read(cx).state.buffer;
            buf.text_in(edoctsur_text::Range {
                start: edoctsur_text::Position { line: 0, column: 0 },
                end: edoctsur_text::Position { line: u32::MAX, column: u32::MAX },
            })
        } else {
            match std::fs::read_to_string(&target) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => match file {
                    UserFile::Settings => crate::keybindings::INITIAL_SETTINGS_JSON.to_string(),
                    UserFile::Keybindings => crate::keybindings::INITIAL_KEYBINDINGS_JSON.to_string(),
                },
                Err(e) => return Err(e.to_string()),
            }
        };

        let updated = transform(&current_text).map_err(|e| match file {
            UserFile::Settings => INVALID_SETTINGS_JSON_ERROR.to_string(),
            UserFile::Keybindings => {
                format!("Error '{e}' while editing the keybinding. Please open 'keybindings.json' file and check for errors.")
            }
        })?;
        // no edit, no save (Code-OSS saves only when there is an edit): keeps a dirty buffer unsaved
        if updated == current_text {
            return Ok(());
        }

        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }

        if let Some((tab_id, view)) = open_tab {
            let full = edoctsur_text::Range {
                start: edoctsur_text::Position { line: 0, column: 0 },
                end: edoctsur_text::Position { line: u32::MAX, column: u32::MAX },
            };
            view.update(cx, |v, cx| {
                v.apply_server_edits(&[edoctsur_text::Edit { range: full, text: updated }], false, cx);
            });
            let bytes = view.read(cx).state.buffer.to_bytes();
            edoctsur_text::save_atomic(&target, &bytes).map_err(|e| e.to_string())?;
            view.update(cx, |v, cx| {
                v.state.buffer.mark_saved();
                v.on_saved(target.clone(), cx);
                cx.notify();
            });
            self.area.model.set_dirty(tab_id, false);
            cx.notify();
        } else {
            edoctsur_text::save_atomic(&target, updated.as_bytes()).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(crate) fn edit_keybindings(
        &mut self,
        row: crate::keybinding_rows::KeybindingRow,
        new_key: Option<&str>,
        new_when: Option<Option<&str>>,
        op: crate::keybindings_editor::define::Op,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.edit_user_file_with(
            UserFile::Keybindings,
            |text| crate::keybindings_editor::define::edit_ops(text, &row, new_key, new_when, op),
            window,
            cx,
        ) {
            Ok(()) => true,
            Err(err) => {
                self.show_error(err, String::new(), window, cx);
                false
            }
        }
    }

    pub(crate) fn write_setting(
        &mut self,
        editor: Option<gpui::Entity<crate::settings_editor::SettingsEditor>>,
        key: &str,
        value: Option<&serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.edit_user_file(UserFile::Settings, &[crate::json_edit::Seg::Key(key)], value, window, cx) {
            Ok(()) => true,
            Err(err) => {
                self.show_error(err, String::new(), window, cx);
                if let Some(ed) = editor {
                    let fallback = cx
                        .try_global::<UserSettingsJson>()
                        .map(|g| g.0.clone())
                        .or_else(|| {
                            self.read_user_file_text(UserFile::Settings, cx)
                                .and_then(|t| crate::settings::parse_settings_json(&t).as_object().cloned())
                        })
                        .unwrap_or_default();
                    ed.update(cx, |ed, cx| ed.set_user_values(fallback, cx));
                }
                false
            }
        }
    }

    pub(crate) fn edit_setting_in_json(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let already_present = self
            .read_user_file_text(UserFile::Settings, cx)
            .and_then(|t| crate::settings::parse_settings_json(&t).as_object().map(|m| m.contains_key(key)))
            .unwrap_or(false);
        let default_val = crate::settings_schema::def(key)
            .map(|d| d.default.clone())
            .or_else(|| {
                cx.try_global::<ContributionsGlobal>().and_then(|c| {
                    c.0.configuration.iter().find_map(|cfg| {
                        cfg.properties.iter().find(|(k, _)| k == key).map(|(_, prop)| {
                            prop.get("default")
                                .cloned()
                                .unwrap_or_else(|| crate::exthost::configuration::default_for_type(prop.get("type")))
                        })
                    })
                })
            });
        if !already_present
            && let Some(default_val) = default_val
            && let Err(err) = self.edit_user_file(
                UserFile::Settings,
                &[crate::json_edit::Seg::Key(key)],
                Some(&default_val),
                window,
                cx,
            )
        {
            self.show_error(err, String::new(), window, cx);
        }
        self.open_user_json(
            self.user_file_path(UserFile::Settings),
            crate::keybindings::INITIAL_SETTINGS_JSON,
            window,
            cx,
        );
        if let Some(view) = self.area.active_view().cloned() {
            let text = view.read(cx).state.buffer.text_in(edoctsur_text::Range {
                start: edoctsur_text::Position { line: 0, column: 0 },
                end: edoctsur_text::Position { line: u32::MAX, column: u32::MAX },
            });
            if let Some(line) = find_json_key_line(&text, key) {
                view.update(cx, |v, cx| v.reveal_position(edoctsur_text::Position { line, column: 0 }, cx));
            }
        }
    }

    pub(crate) fn open_setting_gear_menu(
        &mut self,
        editor: gpui::Entity<crate::settings_editor::SettingsEditor>,
        key: String,
        at: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(default_val) = editor.read_with(cx, |ed, _| ed.setting_def(&key).map(|d| d.default.clone())) else {
            return;
        };
        let (effective_val, is_policy) = editor.read_with(cx, |ed, _| {
            let val = ed
                .policy
                .get(&key)
                .or_else(|| ed.user.get(&key))
                .cloned()
                .unwrap_or(default_val);
            (val, ed.has_policy(&key))
        });
        let editor_for_reset = editor.clone();
        let key_reset = key.clone();
        let key_copy_id = key.clone();
        let key_copy_json = key;
        let entries = vec![
            crate::context_menu::MenuEntry::Action {
                label: "Reset Setting".to_string(),
                keys: None,
                enabled: !is_policy,
                run: std::rc::Rc::new(move |wb, window, cx| {
                    editor_for_reset.update(cx, |ed, _| ed.cancel_pending_for(&key_reset));
                    if wb.write_setting(Some(editor_for_reset.clone()), &key_reset, None, window, cx) {
                        editor_for_reset.update(cx, |ed, cx| ed.apply_reset_local(&key_reset, cx));
                    }
                }),
            },
            crate::context_menu::MenuEntry::Separator,
            crate::context_menu::MenuEntry::Action {
                label: "Copy Setting ID".to_string(),
                keys: None,
                enabled: true,
                run: std::rc::Rc::new(move |_, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(key_copy_id.clone()));
                }),
            },
            crate::context_menu::MenuEntry::Action {
                label: "Copy Setting as JSON".to_string(),
                keys: None,
                enabled: true,
                run: std::rc::Rc::new(move |_, _, cx| {
                    let json = serde_json::to_string_pretty(&effective_val).unwrap_or_else(|_| effective_val.to_string());
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(format!("\"{key_copy_json}\": {json}")));
                }),
            },
        ];
        self.show_context_menu(crate::context_menu::ContextMenu { at, entries, above: false, open_submenu: None, anchor: None }, cx);
    }

    pub(crate) fn open_keybinding_context_menu(
        &mut self,
        editor: gpui::Entity<crate::keybindings_editor::KeybindingsEditor>,
        row: crate::keybinding_rows::KeybindingRow,
        at: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        use crate::context_menu::{ContextMenu, MenuEntry};
        use crate::keybinding_rows::{Source, user_settings_label};
        use crate::keybindings_editor::define::{Op, format_copy_json};

        let is_bound = row.keys.is_some();
        let is_user = row.source == Source::User;

        let copy_json = format_copy_json(&row);
        let copy_id = row.command.clone();
        let copy_title = row.label.clone();

        let mut entries = vec![
            MenuEntry::Action {
                label: "Copy".into(),
                keys: Some("Ctrl+C".into()),
                enabled: true,
                run: std::rc::Rc::new(move |_, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_json.clone()));
                }),
            },
            MenuEntry::Action {
                label: "Copy Command ID".into(),
                keys: None,
                enabled: true,
                run: std::rc::Rc::new(move |_, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_id.clone()));
                }),
            },
            MenuEntry::Action {
                label: "Copy Command Title".into(),
                keys: None,
                enabled: copy_title.is_some(),
                run: std::rc::Rc::new(move |_, _, cx| {
                    if let Some(title) = &copy_title {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(title.clone()));
                    }
                }),
            },
            MenuEntry::Separator,
        ];
        if is_bound {
            let ed = editor.clone();
            let r = row.clone();
            entries.push(MenuEntry::Action {
                label: "Change Keybinding...".into(),
                keys: Some("Enter".into()),
                enabled: true,
                run: std::rc::Rc::new(move |_, window, cx| {
                    ed.update(cx, |ed, cx| ed.open_define(r.clone(), false, window, cx));
                }),
            });
        }
        {
            let ed = editor.clone();
            let r = row.clone();
            entries.push(MenuEntry::Action {
                label: "Add Keybinding...".into(),
                // an unbound row has no Change entry, so Enter (define) adds
                keys: Some(if is_bound { "Ctrl+K Ctrl+A" } else { "Enter" }.into()),
                enabled: true,
                run: std::rc::Rc::new(move |_, window, cx| {
                    ed.update(cx, |ed, cx| ed.open_define(r.clone(), true, window, cx));
                }),
            });
        }
        entries.push(MenuEntry::Separator);
        {
            let r = row.clone();
            entries.push(MenuEntry::Action {
                label: "Remove Keybinding".into(),
                keys: Some("Del".into()),
                enabled: is_bound,
                run: std::rc::Rc::new(move |wb, window, cx| {
                    wb.edit_keybindings(r.clone(), None, None, Op::Remove, window, cx);
                }),
            });
        }
        {
            let r = row.clone();
            entries.push(MenuEntry::Action {
                label: "Reset Keybinding".into(),
                keys: None,
                enabled: is_user,
                run: std::rc::Rc::new(move |wb, window, cx| {
                    wb.edit_keybindings(r.clone(), None, None, Op::Reset, window, cx);
                }),
            });
        }
        entries.push(MenuEntry::Separator);
        {
            let ed = editor.clone();
            let r = row.clone();
            entries.push(MenuEntry::Action {
                label: "Change When Expression".into(),
                keys: Some("Ctrl+K Ctrl+E".into()),
                enabled: is_bound,
                run: std::rc::Rc::new(move |_, window, cx| {
                    ed.update(cx, |ed, cx| ed.start_when_edit(r.clone(), window, cx));
                }),
            });
        }
        entries.push(MenuEntry::Separator);
        let same_key = row.keys.as_deref().map(|k| format!("\"{}\"", user_settings_label(k)));
        let editor_for_same = editor.clone();
        entries.push(MenuEntry::Action {
            label: "Show Same Keybindings".into(),
            keys: None,
            enabled: same_key.is_some(),
            run: std::rc::Rc::new(move |_, _, cx| {
                if let Some(q) = &same_key {
                    editor_for_same.update(cx, |ed, cx| ed.search(q, cx));
                }
            }),
        });

        self.show_context_menu(ContextMenu { at, entries, above: false, open_submenu: None, anchor: None }, cx);
    }

    pub(crate) fn context_keys(&self, window: &Window, cx: &App) -> ContextKeys {
        let mut ctx = ContextKeys::new();
        ctx.set_bool("isWindows", true);
        ctx.set_bool("sideBarVisible", self.layout.sidebar_visible);
        ctx.set_bool("panelVisible", self.layout.panel_visible);
        ctx.set_bool("inQuickOpen", self.quick.is_some());

        let search_focus = self.layout.sidebar_visible
            && !self.show_references
            && self.activity == 1
            && (self.search.search_input.focus_handle(cx).is_focused(window)
                || self.search.replace_input.focus_handle(cx).is_focused(window)
                || self.search.include_input.focus_handle(cx).is_focused(window)
                || self.search.exclude_input.focus_handle(cx).is_focused(window));
        ctx.set_bool("searchViewletFocus", search_focus);

        let quick_input_focus = self.quick.as_ref().is_some_and(|q| q.input.focus_handle(cx).is_focused(window));
        let mut editor_text_focus = false;
        let mut editor_focus = false;
        let mut find_input_focus = false;
        let mut rename_input_visible = false;

        if let Some(view) = self.area.active_view() {
            let ed = view.read(cx);
            let view_focused = view.focus_handle(cx).is_focused(window);
            let find_visible = ed.find.is_some();
            find_input_focus = ed.find.as_ref().is_some_and(|w| {
                w.find_input.focus_handle(cx).is_focused(window) || w.replace_input.focus_handle(cx).is_focused(window)
            });
            rename_input_visible = ed.rename.as_ref().is_some_and(|r| r.input.is_some());
            editor_text_focus = view_focused && !find_input_focus && !rename_input_visible;
            editor_focus = view_focused || find_input_focus;

            ctx.set_str("editorLangId", ed.language_id());
            ctx.set_bool("editorReadonly", ed.read_only);
            if let Some(ext) = ed.path.as_deref().and_then(|p| p.extension()) {
                ctx.set_str("resourceExtname", format!(".{}", ext.to_string_lossy()));
            }
            ctx.set_bool("hasWordHighlights", ed.has_word_highlights());
            ctx.set_bool("editorHasSelection", ed.state.selections().iter().any(|s| !s.is_empty()));
            ctx.set_bool("editorHasMultipleSelections", ed.state.selections().len() > 1);
            ctx.set_bool("findWidgetVisible", find_visible);
            ctx.set_bool("suggestWidgetVisible", ed.suggest.is_visible());
            ctx.set_bool("renameInputVisible", rename_input_visible);
        }

        ctx.set_bool("editorTextFocus", editor_text_focus);
        ctx.set_bool("editorFocus", editor_focus);

        ctx.set_bool("terminalProcessSupported", cfg!(windows));
        ctx.set_bool("terminalHasBeenCreated", self.terminals.created);
        let active_editor_terminal = self.area.active_terminal().map(|(_, v)| v);
        let active_terminal = self.active_terminal(window, cx);
        let active_terminal_visible = active_terminal
            .is_some_and(|v| active_editor_terminal.is_some_and(|ev| ev == v) || self.terminal_shown());
        let terminal_focus = self.focused_terminal(window, cx).is_some();
        let terminal_find_visible = active_terminal.is_some_and(|v| v.read(cx).find_is_visible());
        let terminal_find_input_focused = active_terminal_visible
            && active_terminal.is_some_and(|v| v.read(cx).find_input_focused(window, cx));
        let terminal_find_focused = active_terminal_visible
            && active_terminal.is_some_and(|v| v.read(cx).find_widget_focused(window, cx));
        let terminal_focus_in_any = terminal_focus || terminal_find_focused;
        let any_input = editor_text_focus
            || find_input_focus
            || quick_input_focus
            || search_focus
            || rename_input_visible
            || terminal_find_input_focused;
        ctx.set_bool("textInputFocus", any_input);
        ctx.set_bool("inputFocus", any_input);
        let terminal_text_selected = active_terminal.is_some_and(|v| v.read(cx).has_selection());
        let terminal_alt_buffer = active_terminal.is_some_and(|v| v.read(cx).instance.screen.modes().alt_screen);
        // Code-OSS `terminalEditorService.ts:56,66-67`.
        ctx.set_bool("terminalEditorActive", active_editor_terminal.is_some());
        ctx.set_bool("terminalIsOpen", !self.terminals.is_empty() || self.area.has_terminal_tabs());
        ctx.set_bool("terminalFocus", terminal_focus);
        ctx.set_bool("terminalFocusInAny", terminal_focus_in_any);
        ctx.set_bool("terminalFindVisible", terminal_find_visible);
        ctx.set_bool("terminalFindFocused", terminal_find_focused);
        ctx.set_bool("terminalFindInputFocused", terminal_find_input_focused);
        ctx.set_bool("terminalSplitPaneActive", self.terminals.is_split());
        ctx.set_bool("terminalTextSelected", terminal_text_selected);
        ctx.set_bool("terminalAltBufferActive", terminal_alt_buffer);
        // Terminal suggest & SimpleSuggestContext keys (`terminalContextKey.ts`, `simpleSuggestWidget.ts:61-66`).
        let suggest_visible = active_terminal.is_some_and(|v| v.read(cx).suggest_is_visible());
        ctx.set_bool("terminalSuggestWidgetVisible", suggest_visible);
        // Speech / dictation context keys (`speechService.ts:17-18`, `terminalContextKey.ts:145`, `editorDictation.ts:39`).
        let terminal_dictation = self.terminal_dictation_in_progress();
        let editor_dictation = self.editor_dictation_in_progress();
        ctx.set_bool("hasSpeechProvider", self.speech.has_speech_provider());
        ctx.set_bool("speechToTextInProgress", terminal_dictation || editor_dictation);
        ctx.set_bool("terminalDictationInProgress", terminal_dictation);
        ctx.set_bool("editorDictation.inProgress", editor_dictation);
        ctx.set_bool(
            "simpleSuggestWidgetHasFocusedSuggestion",
            active_terminal.is_some_and(|v| v.read(cx).suggest_has_focused()),
        );
        ctx.set_bool(
            "simpleSuggestWidgetHasNavigated",
            active_terminal.is_some_and(|v| v.read(cx).suggest_has_navigated()),
        );
        ctx.set_bool(
            "simpleSuggestWidgetFirstSuggestionFocused",
            active_terminal.is_some_and(|v| v.read(cx).suggest_first_focused()),
        );
        ctx.set_bool(
            "simpleSuggestWidgetExplicitlyInvoked",
            active_terminal.is_some_and(|v| v.read(cx).suggest_explicitly_invoked()),
        );
        let term_settings = active_terminal
            .map(|v| v.read(cx).settings.suggest.clone())
            .or_else(|| cx.try_global::<crate::settings::TerminalSettings>().map(|s| s.suggest.clone()))
            .unwrap_or_default();
        ctx.set_bool("config.terminal.integrated.suggest.enabled", term_settings.enabled);
        ctx.set_str(
            "config.terminal.integrated.suggest.selectionMode",
            term_settings.selection_mode.as_str(),
        );
        ctx.set_str(
            "config.terminal.integrated.suggest.runOnEnter",
            term_settings.run_on_enter.as_str(),
        );
        ctx.set_bool(
            "config.terminal.integrated.suggest.upArrowNavigatesHistory",
            term_settings.up_arrow_navigates_history,
        );
        ctx.set_bool("notificationCenterVisible", self.notifications.center_visible);
        ctx.set_bool("notificationToastsVisible", self.notifications.has_visible_toasts());
        if let Some(eh) = cx.try_global::<crate::exthost::ExtHostGlobal>() {
            ctx.extend(eh.0.read(cx).commands().context());
        }
        ctx
    }

    fn terminal_shown(&self) -> bool {
        self.layout.panel_visible && self.panel_tab == 3
    }

    pub(crate) fn focused_panel_terminal(&self, window: &Window, cx: &App) -> Option<&gpui::Entity<crate::terminal::TerminalView>> {
        self.terminals
            .active_view()
            .filter(|v| self.terminal_shown() && v.focus_handle(cx).is_focused(window))
    }

    /// The terminal that has the keyboard, whether in the editor area or the panel.
    pub(crate) fn focused_terminal(&self, window: &Window, cx: &App) -> Option<&gpui::Entity<crate::terminal::TerminalView>> {
        if let Some((_, v)) = self.area.active_terminal()
            && v.focus_handle(cx).is_focused(window)
        {
            return Some(v);
        }
        self.focused_panel_terminal(window, cx)
    }

    /// The terminal targeted by terminal commands: focused terminal, else active terminal editor, else active panel terminal.
    pub(crate) fn active_terminal(&self, window: &Window, cx: &App) -> Option<&gpui::Entity<crate::terminal::TerminalView>> {
        if let Some(v) = self.focused_terminal(window, cx) {
            return Some(v);
        }
        if let Some((_, v)) = self.area.active_terminal() {
            return Some(v);
        }
        self.terminals.active_view()
    }

    pub(crate) fn dispatch_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.run_command(id, window, cx) {
            return true;
        }
        if let Some(view) = self.area.active_view().cloned()
            && view.update(cx, |v, cx| v.run_command(id, window, cx))
        {
            return true;
        }
        if crate::exthost::commands::can_execute(id, cx) {
            crate::exthost::commands::execute_and_notify(id, Vec::new(), self, window, cx);
            return true;
        }
        false
    }

    /// Chords and user keybindings run before any view sees the keys, so user overrides win over view defaults.
    fn on_key_capture(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        // When the Keyboard Shortcuts editor is defining or recording keys, let it capture every keystroke directly.
        if let Some(crate::editor_area::TabContent::Keybindings(ed)) =
            self.area.model.active().and_then(|id| self.area.content.get(&id))
            && ed.read(cx).captures_all_keys(window, cx)
        {
            return;
        }
        let key = bound_keystroke_name(&ev.keystroke, cx);
        if let Some(first) = self.chord.take() {
            cx.stop_propagation();
            self.leave_chord(cx);
            let chord = format!("{first} {key}");
            let ctx = self.context_keys(window, cx);
            let id = command_for(cx, &chord, &ctx).map(str::to_string);
            match id {
                Some(id) => {
                    if !self.modal_swallows(&id) {
                        self.dispatch_command(&id, window, cx);
                    }
                }
                None => {
                    let handled_by_kb = self
                        .area
                        .model
                        .active()
                        .and_then(|id| self.area.content.get(&id))
                        .and_then(|c| match c {
                            crate::editor_area::TabContent::Keybindings(ed) => Some(ed.clone()),
                            _ => None,
                        })
                        .is_some_and(|ed| {
                            ed.read(cx).is_focused_within(window, cx)
                                && ed.update(cx, |ed, cx| ed.handle_chord(&chord, window, cx))
                        });
                    if !handled_by_kb {
                        self.chord_message = Some(format!(
                            "The key combination ({}, {}) is not a command.",
                            key_label(&first),
                            key_label(&key)
                        ));
                        self.chord_message_hide = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(std::time::Duration::from_secs(10)).await;
                            this.update(cx, |wb, cx| {
                                wb.chord_message = None;
                                cx.notify();
                            })
                            .ok();
                        }));
                    }
                }
            }
            cx.notify();
        } else if is_chord_prefix(cx, &key) {
            cx.stop_propagation();
            self.chord_message = Some(format!("({}) was pressed. Waiting for second key of chord...", key_label(&key)));
            self.chord_message_hide = None;
            self.chord = Some(key);
            cx.set_global(ChordPending(true));
            // VS Code gives up on the chord after 5 s without a second key.
            self.chord_timeout = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
                this.update(cx, |wb, cx| {
                    wb.leave_chord(cx);
                    cx.notify();
                })
                .ok();
            }));
            cx.notify();
        } else if let Some(terminal) = self.focused_terminal(window, cx).cloned() {
            // The shell gets every key except those bound to a command in the skip set.
            // AltGr and dead keys type a character, whatever is bound to them.
            if ev.prefer_character_input && ev.keystroke.key_char.is_some() {
                return;
            }
            let ctx = self.context_keys(window, cx);
            if let Some(id) = command_for(cx, &key, &ctx).map(str::to_string)
                && !terminal.read(cx).settings.send_keybindings_to_shell
                && terminal.read(cx).skips_shell(&id)
            {
                self.dispatch_command(&id, window, cx);
                cx.stop_propagation();
            }
        } else if let Some(km) = cx.try_global::<Keymap>() {
            let ctx = self.context_keys(window, cx);
            if let Some(id) = km.user_command_for(&key, &ctx).or_else(|| km.ext_command_for(&key, &ctx)).map(str::to_string) {
                if !self.modal_swallows(&id) {
                    self.dispatch_command(&id, window, cx);
                }
                cx.stop_propagation();
            } else if key != "escape" && km.is_default_removed(&key, &ctx) {
                cx.stop_propagation();
            }
        }
    }

    /// Drops a pending chord and its message (VS Code's _leaveChordMode).
    fn leave_chord(&mut self, cx: &mut App) {
        cx.set_global(ChordPending(false));
        self.chord = None;
        self.chord_message = None;
        self.chord_message_hide = None;
        self.chord_timeout = None;
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" && (self.context_menu.take().is_some() || self.open_menu.take().is_some()) {
            cx.notify();
            return cx.stop_propagation();
        }
        if ev.keystroke.key == "escape" && self.modal.is_some() {
            self.close_modal(window, cx);
            return cx.stop_propagation();
        }
        let ctx = self.context_keys(window, cx);
        let key = bound_keystroke_name(&ev.keystroke, cx);
        if let Some(id) = command_for(cx, &key, &ctx).map(str::to_string)
            && (self.modal_swallows(&id) || self.run_command(&id, window, cx))
        {
            cx.stop_propagation();
        }
    }

    pub(crate) fn on_mouse_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(drag) = &mut self.dragging_terminal_tab {
            if ev.pressed_button != Some(MouseButton::Left) {
                self.dragging_terminal_tab = None;
                cx.notify();
                return;
            }
            drag.current = ev.position;
            let dx = f32::from(ev.position.x - drag.start.x);
            let dy = f32::from(ev.position.y - drag.start.y);
            if !drag.active && (dx * dx + dy * dy) >= 16.0 {
                drag.active = true;
            }
            cx.notify();
            return;
        }
        let Some(sash) = self.sash else { return };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.sash = None;
            return;
        }
        let view = window.viewport_size();
        let (w, h) = (f32::from(view.width), f32::from(view.height));
        let s = ui_scale(cx);
        self.layout.init_defaults(w, h, s);
        let parts = compute(w, h, &self.layout, s);
        match sash {
            Sash::Side => {
                let left = parts.side_bar.map_or(parts.activity_bar.x + parts.activity_bar.w, |r| r.x);
                let dragged_w = f32::from(ev.position.x) - left;
                if parts.side_bar.is_some() {
                    resize_sidebar(w, &mut self.layout, dragged_w, s);
                } else if dragged_w >= crate::layout::SIDEBAR_MIN * s * 0.5 {
                    self.layout.sidebar_visible = true;
                    resize_sidebar(w, &mut self.layout, dragged_w, s);
                }
            }
            Sash::Panel => {
                if let Some(p) = parts.panel {
                    resize_panel(h, &mut self.layout, p.y + p.h - f32::from(ev.position.y), s);
                }
            }
            Sash::TerminalPane { sash_idx, last_x } => {
                let x = f32::from(ev.position.x);
                let delta = (x - last_x) / s;
                self.sash = Some(Sash::TerminalPane { sash_idx, last_x: x });
                let total_w = self.terminals.pane_area_width;
                if let Some(group) = self.terminals.active_group_mut() {
                    crate::terminal::TerminalGroup::drag_sash_px(&mut group.sizes, sash_idx, total_w, delta);
                }
            }
            Sash::TerminalTabs { last_x } => {
                let x = f32::from(ev.position.x);
                let delta = (last_x - x) / s;
                self.sash = Some(Sash::TerminalTabs { last_x: x });
                self.terminals.set_tabs_width(self.terminals.tabs_width + delta);
            }
            Sash::Modal { edges, last } => {
                self.sash = Some(Sash::Modal { edges, last: ev.position });
                self.drag_modal(edges, f32::from(ev.position.x - last.x), f32::from(ev.position.y - last.y), view, s);
            }
            Sash::Features { last_x } => {
                let x = f32::from(ev.position.x);
                self.sash = Some(Sash::Features { last_x: x });
                let (min, max) = (crate::extensions_view::features::LIST_MIN, self.extensions.feature_list_max);
                let shown = self.extensions.feature_list_width.clamp(min, max);
                self.extensions.feature_list_width = (shown + (x - last_x) / s).clamp(min, max);
            }
        }
        cx.notify();
    }

    /// A 4 px hit area centred on a part gap with a 3-dot grip (`sashHandles.css:30-66`)
    /// that fades out on hover/drag in favour of `sash.hoverBorder`.
    fn sash(
        &self,
        id: &'static str,
        grip_id: &'static str,
        r: Rect,
        which: Sash,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let s = ui_scale(cx);
        let hover = color(cx, "sash.hoverBorder");
        let grip_color = color(cx, "modernSash.gripForeground");
        let active = self.sash == Some(which);
        let vertical = matches!(which, Sash::Side | Sash::TerminalPane { .. } | Sash::TerminalTabs { .. });
        let dot = || div().w(px(2.0 * s)).h(px(2.0 * s)).rounded_full().bg(grip_color);
        // Code-OSS `src/vs/workbench/contrib/modernUI/browser/media/sashHandles.css:30-66`:
        // three 2px dots at 5px centre spacing (3px gap), hidden on hover/active.
        let grip = div()
            .debug_selector(move || grip_id.into())
            .flex()
            .when(vertical, |d| d.flex_col())
            .gap(px(3.0 * s))
            .when(active, |d| d.opacity(0.0))
            .group_hover(id, |d| d.opacity(0.0))
            .child(dot())
            .child(dot())
            .child(dot());
        let base = at(r)
            .id(id)
            .debug_selector(move || id.into())
            .group(id)
            .flex()
            .items_center()
            .justify_center()
            .when(active, |d| d.bg(hover))
            .hover(move |st| st.bg(hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    // Code-OSS's Sash stops the pointer event, so the focused part keeps focus.
                    window.prevent_default();
                    this.sash = Some(which);
                    cx.notify();
                }),
            )
            .child(grip);
        if vertical { base.cursor_col_resize() } else { base.cursor_row_resize() }
    }
}

impl Focusable for Workbench {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // child views read it this frame (keybindings rows drop tooltips under an open menu)
        if crate::context_menu::menu_open(cx) != self.context_menu.is_some() {
            cx.set_global(crate::context_menu::MenuOpen(self.context_menu.is_some()));
        }
        self.sync_dirty(cx);
        self.sync_output_view(cx);
        // A hidden terminal gives the keyboard back, or no key binding would reach the workbench.
        if !self.terminal_shown() && self.terminals.all_views().any(|v| v.focus_handle(cx).is_focused(window)) {
            self.focus_active_editor(window, cx);
        }
        let title = self.title();
        if title != self.last_title {
            window.set_window_title(&title);
            self.last_title = title;
        }
        self.status = self.area.active_view().map(|e| e.read(cx).status());
        let s = ui_scale(cx);
        let view = window.viewport_size();
        let (w, h) = (f32::from(view.width), f32::from(view.height));
        if self.auxiliary {
            // Code-OSS `auxiliaryEditorPart.ts:130,184-188,285-293`: compact auxiliary window hosts
            // full-bleed title bar + editor area (and status bar when compact mode is off).
            let title_h = (TITLE_BAR_HEIGHT * s).min(h);
            let title_rect = Rect { x: 0.0, y: 0.0, w, h: title_h };
            let status_h = if self.auxiliary_compact { 0.0 } else { (STATUS_BAR_HEIGHT * s).min((h - title_h).max(0.0)) };
            let editor_rect = Rect {
                x: 0.0,
                y: title_h,
                w,
                h: (h - title_h - status_h).max(0.0),
            };
            let status_rect = (!self.auxiliary_compact).then_some(Rect {
                x: 0.0,
                y: h - status_h,
                w,
                h: status_h,
            });
            return div()
                .id("workbench")
                .track_focus(&self.focus)
                .size_full()
                .relative()
                .bg(color(cx, "editor.background"))
                .text_color(color(cx, "foreground"))
                .font_family("Segoe UI")
                .text_size(px(13. * s))
                .capture_key_down(cx.listener(Self::on_key_capture))
                .on_key_down(cx.listener(Self::on_key_down))
                .child(self.render_editor_area(editor_rect, cx))
                .child(self.render_auxiliary_title_bar(title_rect, window, cx))
                .children(status_rect.map(|sr| self.render_status_bar(sr, cx)))
                .children(self.render_modal(view, cx))
                .children(self.render_notifications(view, status_h, window, cx))
                .children(self.render_quick_input(view, cx))
                .children(self.render_context_menu(view, window, cx))
                .children(self.render_dialog(view, cx));
        }
        self.layout.init_defaults(w, h, s);
        let parts = compute(w, h, &self.layout, s);
        let drop_over_editor = self.dragging_terminal_tab.is_some_and(|d| {
            d.active && {
                let x = f32::from(d.current.x);
                let y = f32::from(d.current.y);
                let r = parts.editor;
                x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h
            }
        });
        let sash_w = 4.0 * s;
        // Code-OSS `sashHandles.css:81-86`: primary side bar reveal sash sits in the gap
        // beside the activity bar even when the side bar is hidden.
        let side_edge = parts.side_bar.unwrap_or(parts.activity_bar);
        let side_sash = self.sash(
            "side-sash",
            "side-sash-grip",
            Rect { x: side_edge.x + side_edge.w, y: side_edge.y, w: sash_w, h: side_edge.h },
            Sash::Side,
            cx,
        );
        // Code-OSS `sashHandles.css:84`: hide panel sash/grip when panel is collapsed (.nopanel).
        let panel_sash = parts.panel.map(|r| {
            self.sash("panel-sash", "panel-sash-grip", Rect { x: r.x, y: r.y - CARD_GAP * s, w: r.w, h: sash_w }, Sash::Panel, cx)
        });
        let drop_overlay = drop_over_editor.then(|| {
            at(parts.editor)
                .debug_selector(|| "editor-drop-overlay".into())
                .rounded(px(CARD_RADIUS * s))
                .bg(crate::colors::color_or(cx, &["editorGroup.dropBackground", "list.dropBackground"]))
        });
        div()
            .id("workbench")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(color(cx, "modernUI.shellBackground"))
            .text_color(color(cx, "foreground"))
            .font_family("Segoe UI")
            .text_size(px(13. * s))
            .capture_key_down(cx.listener(Self::on_key_capture))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseUpEvent, window, cx| {
                    if let Some(drag) = this.dragging_terminal_tab.take() {
                        if drag.active {
                            let view = window.viewport_size();
                            let (w, h) = (f32::from(view.width), f32::from(view.height));
                            let s = ui_scale(cx);
                            this.layout.init_defaults(w, h, s);
                            let r = compute(w, h, &this.layout, s).editor;
                            let x = f32::from(ev.position.x);
                            let y = f32::from(ev.position.y);
                            if x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h {
                                this.move_terminal_to_editor(drag.group_idx, drag.pane_idx, window, cx);
                            }
                        }
                        cx.notify();
                    }
                    if this.sash.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(self.render_activity_bar(parts.activity_bar, cx))
            .children(parts.side_bar.map(|r| self.render_side_bar(r, cx)))
            .child(self.render_editor_area(parts.editor, cx))
            .children(drop_overlay)
            .children(parts.panel.map(|r| self.render_panel(r, window, cx)))
            .child(self.render_status_bar(parts.status_bar, cx))
            .child(side_sash)
            .children(panel_sash)
            .child(self.render_title_bar(parts.title_bar, window, cx))
            .children(self.render_modal(view, cx))
            .children(self.render_notifications(view, parts.status_bar.h, window, cx))
            .children(self.render_quick_input(view, cx))
            .children(self.render_context_menu(view, window, cx))
            .children(self.render_dialog(view, cx))
    }
}

const DEFAULT_COLOR_THEME: &str = "Dark 2026";

fn select_theme<'a>(
    themes: &'a [edoctsur_extensions::ThemeContribution],
    name: &str,
) -> (Option<&'a edoctsur_extensions::ThemeContribution>, Option<String>) {
    if let Some(t) = themes.iter().find(|t| t.id == name).or_else(|| themes.iter().find(|t| t.label == name)) {
        return (Some(t), None);
    }
    let fallback = themes.iter().find(|t| t.id == DEFAULT_COLOR_THEME || t.label == DEFAULT_COLOR_THEME);
    let warning = format!("unknown workbench.colorTheme {name:?}, falling back to {DEFAULT_COLOR_THEME:?}");
    (fallback, Some(warning))
}

pub(crate) fn load_theme(themes: &[edoctsur_extensions::ThemeContribution], name: &str) -> Theme {
    let (picked, warning) = select_theme(themes, name);
    if let Some(w) = warning {
        eprintln!("edoctsur: {w}");
    }
    if let Some(chosen) = picked {
        match Theme::load(&chosen.path, &chosen.ui_theme) {
            Ok(t) => return t,
            Err(e) => eprintln!("edoctsur: can't load theme {:?} ({}): {e}", chosen.id, chosen.path.display()),
        }
        if chosen.id != DEFAULT_COLOR_THEME
            && let Some(fallback) = themes.iter().find(|t| t.id == DEFAULT_COLOR_THEME || t.label == DEFAULT_COLOR_THEME)
        {
            return Theme::load(&fallback.path, &fallback.ui_theme).expect("the Dark 2026 theme loads");
        }
    }
    Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark")
        .expect("the 2026 Dark theme loads")
}

/// Loads the icon theme, registers its fonts with gpui and makes it the `FileIcons` global.
pub(crate) fn install_icons(cx: &mut App, contribs: &edoctsur_extensions::Contributions, name: Option<&str>, kind: edoctsur_theme::ThemeKind) {
    let icons = crate::file_icons::FileIcons::load(contribs, name, kind);
    let icon_fonts: Vec<_> = icons
        .fonts()
        .iter()
        .filter_map(|p| match std::fs::read(p) {
            Ok(bytes) => Some(Cow::Owned(bytes)),
            Err(e) => {
                eprintln!("edoctsur: can't read icon font {}: {e}", p.display());
                None
            }
        })
        .collect();
    if let Err(e) = cx.text_system().add_fonts(icon_fonts) {
        eprintln!("edoctsur: icon font rejected: {e}");
    }
    cx.set_global(icons);
}

pub(crate) fn quit_with_lsp_shutdown(cx: &mut App) {
    if let Some(eh) = cx.try_global::<crate::exthost::ExtHostGlobal>() {
        let entity = eh.0.clone();
        entity.update(cx, |s, _| s.terminate());
    }
    if let Some(lsp) = cx.try_global::<crate::lsp::LanguageServersGlobal>() {
        let entity = lsp.0.clone();
        let fut = entity.update(cx, |s, _| s.shutdown());
        cx.spawn(async move |cx| {
            fut.await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    } else {
        cx.quit();
    }
}

/// Code-OSS `terminalProfileQuickpick.ts:225-234` (`_createNewProfileConfig`).
fn profile_to_setting_value(profile: &edoctsur_terminal::Profile) -> serde_json::Value {
    let mut obj = serde_json::Map::new();
    obj.insert(
        "path".to_string(),
        serde_json::Value::String(profile.path.to_string_lossy().into_owned()),
    );
    if !profile.args.is_empty() {
        obj.insert(
            "args".to_string(),
            serde_json::Value::Array(
                profile.args.iter().cloned().map(serde_json::Value::String).collect(),
            ),
        );
    }
    if !profile.env.is_empty() {
        let env_map: serde_json::Map<String, serde_json::Value> = profile
            .env
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.as_ref()
                        .map_or(serde_json::Value::Null, |s| serde_json::Value::String(s.clone())),
                )
            })
            .collect();
        obj.insert("env".to_string(), serde_json::Value::Object(env_map));
    }
    serde_json::Value::Object(obj)
}

pub fn run(folder: Option<PathBuf>) {
    // "edoctsur ." should show the folder's name, not "."; Windows' \\?\ prefix is dropped again.
    let folder = folder.map(|p| match p.canonicalize() {
        Ok(c) => PathBuf::from(c.to_string_lossy().trim_start_matches(r"\\?\")),
        Err(_) => p,
    });
    let app = gpui_platform::application();
    app.run(move |cx: &mut App| {
        cx.text_system()
            .add_fonts(vec![Cow::Borrowed(include_bytes!("../../../assets/codicons/codicon.ttf").as_slice())])
            .expect("codicon.ttf is a valid font");
        // The extension host keeps global storage, where the disabled extensions are listed.
        let output_channels = cx.new(|_| crate::exthost::OutputChannels::new());
        cx.set_global(crate::exthost::OutputChannelsGlobal(output_channels));
        let exthost = cx.new(|_| crate::exthost::ExtHostService::new());
        cx.set_global(crate::exthost::ExtHostGlobal(exthost));
        let user_dir = edoctsur_extensions::user_extensions_dir();
        if let Some(dir) = &user_dir {
            for failure in edoctsur_import::install::purge_obsolete(dir) {
                eprintln!("edoctsur: {failure}");
            }
        }
        let policy_source: std::sync::Arc<dyn crate::policy::PolicySource> =
            std::sync::Arc::new(crate::policy::SystemPolicySource);
        let policy_values = crate::policy::PolicyValues::load(policy_source.as_ref());
        cx.set_global(crate::policy::PolicySourceGlobal(policy_source));
        cx.set_global(policy_values);
        let builtin_dir = crate::resources::resources_dir().join("extensions");
        let fetch: crate::extensions::Fetch = std::sync::Arc::new(edoctsur_import::http_get);
        crate::extensions::init(builtin_dir, user_dir, fetch, folder.clone(), cx);
        let contribs = cx.global::<ContributionsGlobal>().0.clone();
        let wb_settings = crate::settings::load_workbench_settings();
        cx.set_global(CommandPaletteHistoryLimit(wb_settings.command_palette_history));
        let lsp_settings = crate::settings::load_user_settings_json();
        let theme = load_theme(&contribs.themes, &wb_settings.color_theme);
        install_icons(cx, &contribs, wb_settings.icon_theme.as_deref(), theme.kind);
        cx.set_global(crate::editor_view::SyntaxGlobal(std::sync::Arc::new(
            crate::editor_view::Syntax::new_with_settings(&contribs, &theme, &lsp_settings),
        )));
        cx.set_global(ThemeGlobal(theme));
        let scale = system_scale();
        cx.set_global(UiScale(scale));
        let font_settings = crate::settings::load_editor_font();
        cx.set_global(crate::editor_view::EditorFont::resolve(&font_settings, &cx.text_system().all_font_names(), scale));
        let ext_bindings = crate::keybindings::from_contributions(&contribs.keybindings);
        let extra_cmds: Vec<&str> = contribs.commands.iter().map(|c| c.command.as_str()).collect();
        cx.set_global(crate::keybindings::load_user_keymap_with_extensions(ext_bindings, &extra_cmds));
        crate::reload::watch(cx, crate::settings::Settings { workbench: wb_settings, font: font_settings });
        cx.set_global(UserSettingsJson(lsp_settings.as_object().cloned().unwrap_or_default()));
        cx.set_global(crate::settings::format_settings_from_json(&lsp_settings));
        cx.set_global(crate::settings::hover_settings_from_json(&lsp_settings));
        cx.set_global(crate::settings::highlight_settings_from_json(&lsp_settings));
        cx.set_global(crate::settings::problems_settings_from_json(&lsp_settings));
        cx.set_global(crate::settings::suggest_settings_from_json(&lsp_settings));
        cx.set_global(crate::settings::semantic_highlighting_settings_from_json(&lsp_settings));
        cx.set_global(crate::settings::find_settings_from_json(&lsp_settings));
        cx.set_global(crate::settings::search_settings_from_json(&lsp_settings));
        let term_settings = crate::settings::terminal_settings_from_json(&lsp_settings);
        if term_settings.use_wsl_profiles {
            // Code-OSS `terminalProfileService.ts:89`: refresh profiles on startup.
            edoctsur_terminal::refresh_wsl_distros();
        }
        cx.set_global(term_settings);
        let lsp_folder = folder.clone();
        let lsp = cx.new(|_| {
            let mut servers = crate::lsp::LanguageServers::new(lsp_settings);
            servers.set_folder(lsp_folder);
            servers
        });
        cx.set_global(crate::lsp::LanguageServersGlobal(lsp));
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                quit_with_lsp_shutdown(cx);
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(DEFAULT_WINDOW_W), px(DEFAULT_WINDOW_H)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions { title: Some("edoctsur".into()), appears_transparent: true, traffic_light_position: None }),
                ..Default::default()
            },
            move |window, cx| {
                let wb = cx.new(|cx| Workbench::new(folder, window, cx));
                wb.update(cx, |wb, cx| {
                    wb.maybe_offer_first_run_import(window, cx);
                    wb.start_exthost_hooks(window, cx);
                });
                let closing = wb.clone();
                window.on_window_should_close(cx, move |window, cx| closing.update(cx, |wb, cx| wb.should_close(window, cx)));
                wb
            },
        )
        .detach();
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use edoctsur_editor::Command;
    use gpui::TestAppContext;

    /// Opens a.txt as a preview tab and types into it, then runs `then` in the same update:
    /// gpui draws only between updates, so nothing has rendered (synced the dirty flag) yet.
    fn typed_then<R>(cx: &mut TestAppContext, then: impl FnOnce(&mut Workbench, &std::path::Path, &mut Window, &mut Context<Workbench>) -> R) -> R {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "two\n").unwrap();
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
        let win = cx.add_window(|window, cx| Workbench::new(None, window, cx));
        win.update(cx, |wb, window, cx| {
            wb.open_path(dir.path().join("a.txt"), true, window, cx);
            let view = wb.area.active_view().unwrap().clone();
            view.update(cx, |v, _| v.state.exec(Command::Type("x".into())));
            then(wb, dir.path(), window, cx)
        })
        .unwrap()
    }

    #[gpui::test]
    fn closing_the_window_asks_before_the_next_frame(cx: &mut TestAppContext) {
        let closes = typed_then(cx, |wb, _, window, cx| wb.should_close(window, cx));
        assert!(!closes, "a dirty tab must keep the window open until the user answers");
    }

    #[test]
    fn picks_theme_by_id_then_label_else_falls_back_to_dark_2026() {
        use edoctsur_extensions::ThemeContribution;
        let themes = vec![
            ThemeContribution {
                id: "Dark 2026".into(),
                label: "Dark 2026".into(),
                ui_theme: "vs-dark".into(),
                path: PathBuf::from("2026-dark.json"),
            },
            ThemeContribution {
                id: "Monokai".into(),
                label: "Monokai Display".into(),
                ui_theme: "vs-dark".into(),
                path: PathBuf::from("monokai.json"),
            },
            ThemeContribution {
                id: "Other".into(),
                label: "Monokai".into(),
                ui_theme: "vs".into(),
                path: PathBuf::from("other.json"),
            },
        ];
        // id matches before label
        let (picked, warn) = select_theme(&themes, "Monokai");
        assert_eq!(picked.unwrap().path, PathBuf::from("monokai.json"));
        assert!(warn.is_none());

        // label matches when no id matches
        let (picked, warn) = select_theme(&themes, "Monokai Display");
        assert_eq!(picked.unwrap().path, PathBuf::from("monokai.json"));
        assert!(warn.is_none());

        // unknown falls back to Dark 2026 with a warning
        let (picked, warn) = select_theme(&themes, "No Such Theme");
        assert_eq!(picked.unwrap().id, "Dark 2026");
        assert!(warn.is_some());
    }

    fn with_syntax(cx: &mut TestAppContext) {
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        let (exts, _) = edoctsur_extensions::scan(&[(crate::resources::resources_dir().join("extensions"), true)]);
        let syntax = crate::editor_view::Syntax::new(&edoctsur_extensions::contributions(&exts), &theme);
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(theme));
            cx.set_global(crate::editor_view::SyntaxGlobal(std::sync::Arc::new(syntax)));
        });
    }

    #[gpui::test]
    fn opening_rs_file_sets_language_and_status(cx: &mut TestAppContext) {
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "fn main() {}\n").unwrap();
        let win = cx.add_window(|window, cx| Workbench::new(None, window, cx));
        let language = win
            .update(cx, |wb, window, cx| {
                wb.open_path(dir.path().join("main.rs"), false, window, cx);
                wb.area.active_view().unwrap().read(cx).status().language
            })
            .unwrap();
        assert_eq!(language, "Rust");
    }

    #[gpui::test]
    fn a_chord_takes_the_next_key_and_no_text(cx: &mut TestAppContext) {
        use gpui::EntityInputHandler;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "").unwrap();
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
        let win = cx.add_window(|window, cx| Workbench::new(None, window, cx));
        let view = win
            .update(cx, |wb, window, cx| {
                wb.open_path(dir.path().join("a.txt"), false, window, cx);
                let view = wb.area.active_view().unwrap().clone();
                window.focus(&view.focus_handle(cx), cx);
                view
            })
            .unwrap();
        let text = |cx: &mut TestAppContext| view.read_with(cx, |v, _| String::from_utf8(v.state.buffer.to_bytes()).unwrap());
        let accepts = |cx: &mut TestAppContext| win.update(cx, |_, window, cx| view.update(cx, |v, cx| v.accepts_text_input(window, cx))).unwrap();

        cx.simulate_keystrokes(win.into(), "ctrl-k");
        assert!(!accepts(cx), "no text input while the chord waits");
        assert_eq!(win.read_with(cx, |wb, _| wb.chord_message.clone()).unwrap().as_deref(), Some("(Ctrl+K) was pressed. Waiting for second key of chord..."));
        cx.simulate_keystrokes(win.into(), "o");
        assert_eq!(text(cx), "", "the second key of a chord is not typed");
        assert!(accepts(cx));
        assert_eq!(win.read_with(cx, |wb, _| wb.chord_message.clone()).unwrap().as_deref(), Some("The key combination (Ctrl+K, O) is not a command."));
        cx.simulate_keystrokes(win.into(), "o");
        assert_eq!(text(cx), "o", "after the chord, keys type again");
    }

    #[gpui::test]
    fn ime_composition_keeps_all_cursors(cx: &mut TestAppContext) {
        use edoctsur_editor::Selection;
        use edoctsur_text::Position;
        use gpui::EntityInputHandler;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "\n\n").unwrap();
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
        let win = cx.add_window(|window, cx| Workbench::new(None, window, cx));
        let (text, cursors) = win
            .update(cx, |wb, window, cx| {
                wb.open_path(dir.path().join("a.txt"), false, window, cx);
                let view = wb.area.active_view().unwrap().clone();
                view.update(cx, |v, cx| {
                    let caret = |line| Selection::caret(Position { line, column: 0 });
                    v.state.exec(Command::SetCursors(vec![caret(0), caret(1), caret(2)]));
                    v.replace_and_mark_text_in_range(None, "e", None, window, cx);
                    v.replace_and_mark_text_in_range(None, "\u{ea}", None, window, cx);
                    v.replace_text_in_range(None, "\u{1ebf}", window, cx);
                    (String::from_utf8(v.state.buffer.to_bytes()).unwrap(), v.state.selections().len())
                })
            })
            .unwrap();
        assert_eq!((text.as_str(), cursors), ("\u{1ebf}\n\u{1ebf}\n\u{1ebf}", 3));
    }

    #[gpui::test]
    fn a_dirty_preview_tab_is_not_replaced_by_the_next_click(cx: &mut TestAppContext) {
        let titles = typed_then(cx, |wb, dir, window, cx| {
            wb.open_path(dir.join("b.txt"), true, window, cx);
            wb.area.model.tabs().iter().map(|t| t.title.clone()).collect::<Vec<_>>()
        });
        assert_eq!(titles, ["a.txt", "b.txt"]);
    }

    #[gpui::test]
    fn explorer_click_selects_row_at_non_default_scale(cx: &mut TestAppContext) {
        use gpui::{Modifiers, point};
        let scale = 1.5;
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
            std::fs::write(dir.path().join(name), "hello\n").unwrap();
        }
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(theme));
            cx.set_global(crate::scale::UiScale(scale));
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(Some(dir.path().to_path_buf()), window, cx));
        vcx.run_until_parked();
        let k = 2usize;
        let header_offset = (TITLE_BAR_HEIGHT + 32.0 + 28.0) * scale;
        let click_x = (4.0 + 44.0) * scale + 50.0;
        let click_y = header_offset + (k as f32 + 0.5) * LIST_ROW_HEIGHT * scale;
        vcx.simulate_click(point(px(click_x), px(click_y)), Modifiers::none());
        vcx.run_until_parked();
        let selected = wb.read_with(vcx, |wb, _| wb.explorer.as_ref().unwrap().selected);
        assert_eq!(selected, k);
    }

    #[gpui::test]
    fn workbench_renders_at_scale_1_5_with_scaled_bar_heights(cx: &mut TestAppContext) {
        let scale = 1.5;
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(theme));
            cx.set_global(crate::scale::UiScale(scale));
        });
        let (_wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();
        let title_bounds = vcx.debug_bounds("title-bar").expect("title bar should be laid out");
        let status_bounds = vcx.debug_bounds("status-bar").expect("status bar should be laid out");
        assert_eq!(f32::from(title_bounds.size.height), TITLE_BAR_HEIGHT * scale);
        assert_eq!(f32::from(status_bounds.size.height), STATUS_BAR_HEIGHT * scale);
        let rem = vcx.update(|window, _| f32::from(window.rem_size()));
        assert_eq!(rem, 16.0 * scale);
    }

    #[gpui::test]
    fn explorer_click_selects_first_row_at_scale_1(cx: &mut TestAppContext) {
        use gpui::{Modifiers, point};
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.path().join(name), "hello\n").unwrap();
        }
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(Some(dir.path().to_path_buf()), window, cx));
        wb.update(vcx, |wb, cx| {
            wb.explorer.as_mut().unwrap().selected = 2;
            cx.notify();
        });
        vcx.run_until_parked();
        // Middle of row 0 below title bar (35), sidebar title (32), root header (28)
        let click_x = 48.0 + 50.0;
        let click_y = TITLE_BAR_HEIGHT + 32.0 + 28.0 + 0.5 * LIST_ROW_HEIGHT;
        vcx.simulate_click(point(px(click_x), px(click_y)), Modifiers::none());
        vcx.run_until_parked();
        let selected = wb.read_with(vcx, |wb, _| wb.explorer.as_ref().unwrap().selected);
        assert_eq!(selected, 0);
        // Clicking at y = 35 + 32 + 27 = 94 hits the 28 px root header (not row 0) and collapses it
        vcx.simulate_click(point(px(click_x), px(TITLE_BAR_HEIGHT + 32.0 + 27.0)), Modifiers::none());
        vcx.run_until_parked();
        let open = wb.read_with(vcx, |wb, _| wb.explorer.as_ref().unwrap().section_open);
        assert!(!open, "y=94 must hit the 28 px root-folder header");
    }

    #[gpui::test]
    fn sidebar_title_and_root_header_preserve_case(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("MyProject");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a.txt"), "hi\n").unwrap();
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
        let (_wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(Some(root), window, cx));
        vcx.run_until_parked();
        let title_bounds = vcx.debug_bounds("sidebar-title:Explorer").expect("sidebar title should render 'Explorer' in title case");
        assert!(vcx.debug_bounds("sidebar-title:EXPLORER").is_none(), "sidebar title must not be uppercase");
        assert_eq!(f32::from(title_bounds.size.height), 32.0);
        let header_bounds = vcx.debug_bounds("explorer-header:MyProject").expect("root header should preserve folder case");
        assert!(vcx.debug_bounds("explorer-header:MYPROJECT").is_none(), "root header must not uppercase folder name");
        assert_eq!(f32::from(header_bounds.size.height), 28.0);
    }

    #[test]
    fn modern_ui_theme_colors_resolve() {
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        for key in [
            "modernUI.shellBackground",
            "modernActivityBar.background",
            "modernActivityBar.border",
            "modernActivityBarItem.activeBackground",
            "modernActivityBarItem.activeForeground",
            "modernActivityBarItem.hoverBackground",
            "modernActivityBarItem.hoverForeground",
            "activityBar.inactiveForeground",
            "surface.background",
            "surface.border",
            "sideBar.background",
            "list.hoverBackground",
            "editor.background",
            "editor.border",
            "panel.background",
            "modernPanel.border",
            "modernTab.activeBackground",
            "modernTab.activeForeground",
            "modernTab.hoverBackground",
            "modernTab.hoverForeground",
            "panelTitle.inactiveForeground",
            "statusBarItem.hoverBackground",
            "statusBarItem.hoverForeground",
        ] {
            assert!(theme.color(key).is_some(), "missing theme color key {key}");
        }
    }

    #[gpui::test]
    fn default_layout_sizes_stay_fixed_after_window_resize(cx: &mut TestAppContext) {
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(theme));
            cx.set_global(UiScale(1.25));
        });
        let win = cx.open_window(size(px(1184.0), px(792.0)), |window, cx| Workbench::new(None, window, cx));
        cx.run_until_parked();
        let state = win.read_with(cx, |wb, _| LayoutState { panel_visible: true, ..wb.layout }).unwrap();
        let before = compute(1184.0, 792.0, &state, 1.25);
        let after = compute(1600.0, 1000.0, &state, 1.25);
        assert!((before.side_bar.unwrap().w - 236.8 * 1.25).abs() < 0.01);
        assert!((before.panel.unwrap().h - 211.2 * 1.25).abs() < 0.01);
        assert_eq!(after.side_bar.unwrap().w, before.side_bar.unwrap().w);
        assert_eq!(after.panel.unwrap().h, before.panel.unwrap().h);
    }
}
