//! The editor area: tabs, what each tab shows, and the open / save / close life cycle.
pub mod model;
mod tabs;

use crate::app::Workbench;
use crate::editor_view::EditorView;
use crate::keybindings_editor::{KeybindingsEditor, KeybindingsEditorEvent};
use crate::references::Navigate;
use crate::settings_editor::{SettingsEditor, SettingsEditorEvent};
use edoctsur_editor::EditorState;
use edoctsur_text::{Buffer, LoadError, Range, save_atomic};
use gpui::{AppContext, AsyncWindowContext, Context, Entity, Focusable, PathPromptOptions, PromptButton, PromptLevel, WeakEntity, Window};
use model::{Answer, CloseDecision, EditorGroupModel, NOT_TEXT_MESSAGE, settle_all, too_large_message};
use std::collections::HashMap;
use std::path::PathBuf;

pub enum TabContent {
    Text(Entity<EditorView>),
    Settings(Entity<SettingsEditor>),
    Keybindings(Entity<KeybindingsEditor>),
    /// Terminal hosted in the editor area (Code-OSS `terminalEditorInput.ts`).
    Terminal(Entity<crate::terminal::TerminalView>),
    /// The extension editor of one extension id.
    Extension(String),
    /// "Running Extensions" (`runtimeExtensionsInput.ts`).
    RunningExtensions,
    /// A file we do not show: binary, another encoding, or too large.
    Notice { path: PathBuf, message: String },
}

#[derive(Default)]
pub struct EditorArea {
    pub model: EditorGroupModel,
    pub content: HashMap<u64, TabContent>,
    pub(crate) hover_tab: Option<u64>,
    /// Opened file paths in most-recently-active order (index 0 is most recent).
    history: Vec<PathBuf>,
    /// The user has settled every unsaved tab; the window may now close without asking again.
    exit_confirmed: bool,
}

impl EditorArea {
    pub fn active_view(&self) -> Option<&Entity<EditorView>> {
        match self.model.active().and_then(|id| self.content.get(&id)) {
            Some(TabContent::Text(v)) => Some(v),
            _ => None,
        }
    }

    pub fn active_terminal(&self) -> Option<(u64, &Entity<crate::terminal::TerminalView>)> {
        let id = self.model.active()?;
        match self.content.get(&id) {
            Some(TabContent::Terminal(v)) => Some((id, v)),
            _ => None,
        }
    }

    pub fn find_terminal_tab(&self, terminal_id: u64, cx: &gpui::App) -> Option<(u64, Entity<crate::terminal::TerminalView>)> {
        self.content.iter().find_map(|(&id, c)| match c {
            TabContent::Terminal(v) if v.read(cx).instance.id == terminal_id => Some((id, v.clone())),
            _ => None,
        })
    }

    pub fn has_terminal_tabs(&self) -> bool {
        self.content.values().any(|c| matches!(c, TabContent::Terminal(_)))
    }

    pub fn history(&self) -> &[PathBuf] {
        &self.history
    }

    pub(crate) fn record_history(&mut self, path: PathBuf) {
        self.history.retain(|p| p != &path);
        self.history.insert(0, path);
    }
}

impl Workbench {
    /// Opens a file. `preview` is a single click in the Explorer: it replaces the preview tab and keeps focus where it was.
    // shortcut: the file is read on the UI thread; fine up to the 50 MB limit, move to a background task if it stutters.
    pub fn open_path(&mut self, path: PathBuf, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_dirty(cx);
        if self.area.model.tabs().iter().any(|t| t.path.as_ref() == Some(&path)) {
            self.area.model.open(Some(path), preview);
            return self.tabs_changed(!preview, window, cx);
        }
        let content = match edoctsur_text::load(&path) {
            Ok(buffer) => TabContent::Text(self.new_view(EditorState::new(buffer), Some(path.clone()), window, cx)),
            Err(LoadError::NotUtf8) => TabContent::Notice { path: path.clone(), message: NOT_TEXT_MESSAGE.to_string() },
            Err(LoadError::TooLarge { bytes }) => TabContent::Notice { path: path.clone(), message: too_large_message(bytes) },
            Err(LoadError::Io(e)) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.show_error(format!("Unable to open '{name}'"), e.to_string(), window, cx);
                return;
            }
        };
        let id = self.area.model.open(Some(path), preview);
        self.area.content.insert(id, content);
        self.tabs_changed(!preview, window, cx);
    }

    /// Opens a file and selects a range in it, as the result of go to definition does.
    pub fn open_at(&mut self, path: PathBuf, range: Range, window: &mut Window, cx: &mut Context<Self>) {
        self.open_path(path.clone(), false, window, cx);
        // open_path leaves the old tab active when the file can't be shown
        if let Some(view) = self.area.active_view().filter(|v| v.read(cx).path.as_ref() == Some(&path)).cloned() {
            view.update(cx, |v, cx| v.select_range(range, cx));
        }
    }

    /// A text tab's editor; what it finds with go to definition and friends comes back here.
    fn new_view(&mut self, state: EditorState, path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Entity<EditorView> {
        let view = cx.new(|cx| EditorView::new(state, path, cx));
        cx.subscribe_in(&view, window, |wb, _, found: &Navigate, window, cx| wb.show_locations(found.kind, found.places.clone(), window, cx)).detach();
        cx.subscribe_in(&view, window, |wb, view, request: &crate::marker_nav::MarkerRequest, window, cx| {
            wb.on_marker_request(view, request, window, cx)
        })
        .detach();
        view
    }

    fn new_untitled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.area.model.open(None, false);
        let view = self.new_view(EditorState::new(Buffer::new()), None, window, cx);
        self.area.content.insert(id, TabContent::Text(view));
        self.tabs_changed(true, window, cx);
    }

    /// Opens a new untitled tab with initial text and explicit language id
    /// (`src/vs/workbench/services/untitled/common/untitledTextEditorService.ts:247-276`).
    pub(crate) fn open_untitled_text(
        &mut self,
        text: &str,
        language_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.area.model.open(None, false);
        let buf = Buffer::from_bytes(text.as_bytes()).unwrap_or_else(|_| Buffer::new());
        let view = self.new_view(EditorState::new(buf), None, window, cx);
        view.update(cx, |v, cx| v.set_language_id(language_id, cx));
        self.area.content.insert(id, TabContent::Text(view));
        self.tabs_changed(true, window, cx);
    }

    /// Opens a live, read-only editor tab following an Output channel (`output.contribution.ts` `openActiveOutput`).
    pub(crate) fn open_output_channel_editor(
        &mut self,
        channel_id: crate::exthost::ChannelId,
        label: String,
        is_log: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((&tab_id, _)) = self.area.content.iter().find(|(_, c)| {
            matches!(c, TabContent::Text(v) if v.read(cx).output_channel.as_deref() == Some(channel_id.as_str()))
        }) {
            self.area.model.activate(tab_id);
            return self.tabs_changed(true, window, cx);
        }
        let tab_id = self.area.model.open_custom(format!("{label} - Output"));
        let view = self.new_view(EditorState::new(Buffer::new()), None, window, cx);
        view.update(cx, |v, cx| {
            v.set_language_id(if is_log { "log" } else { "Log" }, cx);
            v.follow_output_channel(channel_id, cx);
        });
        self.area.content.insert(tab_id, TabContent::Text(view));
        self.tabs_changed(true, window, cx);
    }

    /// Opens the Settings editor tab and applies `query` to its search bar.
    pub fn open_settings_filtered(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(window, cx);
        if let Some(TabContent::Settings(ed)) = self.area.content.values().find(|c| matches!(c, TabContent::Settings(_))) {
            let ed = ed.clone();
            ed.update(cx, |ed, cx| ed.search(query, cx));
        }
    }

    /// Opens the Settings editor tab, or activates and focuses it if already open.
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((&id, _)) = self.area.content.iter().find(|(_, c)| matches!(c, TabContent::Settings(_))) {
            self.area.model.activate(id);
            return self.tabs_changed(true, window, cx);
        }
        let editor = cx.new(|cx| SettingsEditor::new(window, cx));
        #[cfg(test)]
        if self.user_dir_override.is_some() {
            let map = self
                .user_file_path(crate::app::UserFile::Settings)
                .and_then(|p| std::fs::read_to_string(p).ok())
                .and_then(|t| crate::settings::parse_settings_json(&t).as_object().cloned())
                .unwrap_or_default();
            editor.update(cx, |ed, cx| ed.set_user_values(map, cx));
        }
        cx.subscribe_in(&editor, window, |wb, ed, ev: &SettingsEditorEvent, window, cx| match ev {
            SettingsEditorEvent::OpenSettingsJson => {
                wb.run_command("workbench.action.openSettingsJson", window, cx);
            }
            SettingsEditorEvent::WriteSetting { key, value } => {
                wb.write_setting(Some(ed.clone()), key, value.as_ref(), window, cx);
            }
            SettingsEditorEvent::EditInSettingsJson { key } => {
                wb.edit_setting_in_json(key, window, cx);
            }
            SettingsEditorEvent::OpenGearMenu { key, at } => {
                wb.open_setting_gear_menu(ed.clone(), key.clone(), *at, cx);
            }
        })
        .detach();
        let id = self.area.model.open_custom("Settings".to_string());
        self.area.content.insert(id, TabContent::Settings(editor));
        self.tabs_changed(true, window, cx);
    }

    pub fn open_keybindings_filtered(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_keybindings(window, cx);
        if let Some(TabContent::Keybindings(ed)) = self.area.content.values().find(|c| matches!(c, TabContent::Keybindings(_))) {
            let ed = ed.clone();
            ed.update(cx, |ed, cx| ed.search(query, cx));
        }
    }

    /// Opens the Keyboard Shortcuts editor tab, or activates and focuses it if already open.
    pub fn open_keybindings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((&id, _)) = self.area.content.iter().find(|(_, c)| matches!(c, TabContent::Keybindings(_))) {
            self.area.model.activate(id);
            return self.tabs_changed(true, window, cx);
        }
        let editor = cx.new(|cx| KeybindingsEditor::new(window, cx));
        cx.subscribe_in(&editor, window, |wb, ed, ev: &KeybindingsEditorEvent, window, cx| match ev {
            KeybindingsEditorEvent::OpenContextMenu { row, at } => {
                wb.open_keybinding_context_menu(ed.clone(), row.clone(), *at, cx);
            }
            KeybindingsEditorEvent::Edit { row, new_key, new_when, op } => {
                wb.edit_keybindings(
                    row.clone(),
                    new_key.as_deref(),
                    new_when.as_ref().map(|w| w.as_deref()),
                    *op,
                    window,
                    cx,
                );
            }
        })
        .detach();
        let id = self.area.model.open_custom("Keyboard Shortcuts".to_string());
        self.area.content.insert(id, TabContent::Keybindings(editor));
        self.tabs_changed(true, window, cx);
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                this.update_in(cx, |wb, window, cx| paths.into_iter().for_each(|p| wb.open_path(p, false, window, cx))).ok();
            }
        })
        .detach();
    }

    /// The tab list changed: drop what no tab shows any more and hand focus to the active tab if asked.
    pub(crate) fn tabs_changed(&mut self, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Opening an editor closes the modal one (`editorGroupFinder.ts`), unless focus stays.
        if focus {
            self.modal = None;
        }
        let model = &self.area.model;
        let mut removed_views: Vec<gpui::Entity<EditorView>> = Vec::new();
        let mut removed_settings: Vec<gpui::Entity<SettingsEditor>> = Vec::new();
        let mut removed_terminals: Vec<gpui::Entity<crate::terminal::TerminalView>> = Vec::new();
        for (id, c) in &self.area.content {
            if model.get(*id).is_none() {
                match c {
                    TabContent::Text(v) => removed_views.push(v.clone()),
                    TabContent::Settings(ed) => removed_settings.push(ed.clone()),
                    TabContent::Terminal(v) => removed_terminals.push(v.clone()),
                    TabContent::Keybindings(_) | TabContent::Extension(_) | TabContent::RunningExtensions | TabContent::Notice { .. } => {}
                }
            }
        }
        self.area.content.retain(|id, _| model.get(*id).is_some());
        // Code-OSS drops the problem zone when the editor shows another file.
        let active = self.area.active_view().cloned();
        for c in self.area.content.values() {
            if let TabContent::Text(v) = c
                && Some(v) != active.as_ref()
            {
                v.update(cx, |v, cx| v.close_marker(cx));
            }
        }
        self.drop_closed_extension_pages();
        for v in removed_views {
            v.update(cx, |v, cx| v.close_lsp(cx));
        }
        for ed in removed_settings {
            if let Some(pending) = ed.update(cx, |ed, _| ed.take_pending_write()) {
                self.write_setting(None, &pending.key, pending.value.as_ref(), window, cx);
            }
        }
        // Code-OSS `terminalEditorInput.ts:168-176`: closing a non-detached terminal editor kills its PTY.
        for v in removed_terminals {
            v.update(cx, |v, _| v.kill());
        }
        // Code-OSS `auxiliaryEditorPart.ts:254`: closing the last editor in an auxiliary window closes the window.
        if self.auxiliary && self.area.model.tabs().is_empty() {
            window.remove_window();
            return;
        }
        // Code-OSS `auxiliaryEditorPart.ts:319-323`: leave compact mode when more than 1 editor is open.
        if self.auxiliary && self.area.model.tabs().len() > 1 {
            self.auxiliary_compact = false;
        }
        if let Some(path) = self.area.model.active().and_then(|id| self.area.model.get(id)).and_then(|t| t.path.clone()) {
            self.area.record_history(path);
        }
        if focus {
            self.focus_active_editor(window, cx);
        }
        crate::exthost::documents::sync_workbench(self, cx);
        cx.notify();
    }

    /// Gives the keyboard to the active tab, or to the workbench when no tab takes it.
    pub(crate) fn focus_active_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.area.model.active().and_then(|id| self.area.content.get(&id)) {
            Some(TabContent::Text(v)) => window.focus(&v.focus_handle(cx), cx),
            Some(TabContent::Settings(ed)) => window.focus(&ed.read(cx).query.focus_handle(cx), cx),
            Some(TabContent::Keybindings(ed)) => window.focus(&ed.read(cx).query.focus_handle(cx), cx),
            Some(TabContent::Terminal(v)) => window.focus(&v.focus_handle(cx), cx),
            _ => window.focus(&self.focus, cx),
        }
    }

    /// Copies each text tab's unsaved state into the model (a dirty preview tab becomes pinned).
    /// Render calls it, and so does every action that reads the flag, because input can arrive before the next frame.
    pub(crate) fn sync_dirty(&mut self, cx: &Context<Self>) {
        for (id, c) in &self.area.content {
            match c {
                TabContent::Text(v) => {
                    let ed = v.read(cx);
                    self.area.model.set_dirty(*id, !ed.read_only && ed.state.buffer.is_dirty());
                }
                // Code-OSS `terminalEditorInput.ts:161,194-196`: keep editor tab title synced with live terminal title.
                TabContent::Terminal(v) => self.area.model.set_title(*id, v.read(cx).title()),
                _ => {}
            }
        }
    }

    pub(crate) fn show_error(&mut self, message: String, detail: String, window: &mut Window, cx: &mut Context<Self>) {
        let rx = window.prompt(PromptLevel::Critical, &message, Some(&detail), &[PromptButton::ok("OK")], cx);
        cx.spawn(async move |_, _| {
            let _ = rx.await;
        })
        .detach();
    }

    // ---- closing ---------------------------------------------------------------------------

    pub fn close_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_dirty(cx);
        if self.area.model.request_close(id) == CloseDecision::Closed {
            return self.tabs_changed(true, window, cx);
        }
        cx.spawn_in(window, async move |this, cx| {
            if settle_all(&[id], async |id| ask_about(&this, id, cx).await).await {
                this.update_in(cx, |wb, window, cx| {
                    wb.area.model.force_close(id);
                    wb.tabs_changed(true, window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// The window's close button. False keeps the window open while the user is asked about unsaved tabs.
    pub fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.sync_dirty(cx);
        if self.area.exit_confirmed || self.area.model.dirty_tabs().is_empty() {
            self.kill_all_terminals(cx);
            return true;
        }
        self.confirm_exit(false, window, cx);
        false
    }

    pub fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_dirty(cx);
        if self.area.model.dirty_tabs().is_empty() {
            crate::app::quit_with_lsp_shutdown(cx);
        } else {
            self.confirm_exit(true, window, cx);
        }
    }

    /// Asks about every unsaved tab; closes the window (or quits) only if none of the answers was Cancel.
    fn confirm_exit(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.area.model.dirty_tabs();
        cx.spawn_in(window, async move |this, cx| {
            if settle_all(&ids, async |id| ask_about(&this, id, cx).await).await {
                this.update_in(cx, |wb, window, cx| {
                    wb.area.exit_confirmed = true;
                    wb.kill_all_terminals(cx);
                    if quit { crate::app::quit_with_lsp_shutdown(cx) } else { window.remove_window() }
                })
                .ok();
            }
        })
        .detach();
    }

    // ---- saving ----------------------------------------------------------------------------

    pub fn save_active(&mut self, as_new: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.area.active_view().and(self.area.model.active()) else { return };
        cx.spawn_in(window, async move |this, cx| {
            save_tab(&this, id, as_new, cx).await;
        })
        .detach();
    }

    /// Commands that belong to the editor area; false for anything else.
    pub(crate) fn run_area_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match id {
            "workbench.action.files.newUntitledFile" => self.new_untitled(window, cx),
            "workbench.action.files.openFile" => self.pick_files(window, cx),
            "workbench.action.files.save" => self.save_active(false, window, cx),
            "workbench.action.files.saveAs" => self.save_active(true, window, cx),
            "workbench.action.closeActiveEditor" => {
                if let Some(a) = self.area.model.active() {
                    self.close_tab(a, window, cx);
                }
            }
            _ if crate::references::GotoKind::from_command(id).is_some() => {
                if let (Some(kind), Some(view)) = (crate::references::GotoKind::from_command(id), self.area.active_view().cloned()) {
                    view.update(cx, |v, cx| {
                        let at = v.state.primary().head;
                        v.go_to(kind, at, cx);
                    });
                }
            }
            "editor.action.formatDocument" => {
                if let Some(view) = self.area.active_view().cloned() {
                    crate::lsp::apply::format_document(view, cx).detach();
                }
            }
            "editor.action.formatSelection" => {
                if let Some(view) = self.area.active_view().cloned() {
                    crate::lsp::apply::format_selection(view, cx).detach();
                }
            }
            _ => return false,
        }
        true
    }
}

/// Asks "Do you want to save the changes you made to <name>?" and acts on Save. A failed save counts as Cancel.
async fn ask_about(this: &WeakEntity<Workbench>, id: u64, cx: &mut AsyncWindowContext) -> Answer {
    let asked = this.update_in(cx, |wb, window, cx| {
        wb.area.model.activate(id);
        wb.tabs_changed(false, window, cx);
        let name = wb.area.model.get(id).map(|t| t.title.clone()).unwrap_or_default();
        window.prompt(
            PromptLevel::Warning,
            &format!("Do you want to save the changes you made to {name}?"),
            Some("Your changes will be lost if you don't save them."),
            &[PromptButton::ok("Save"), PromptButton::new("Don't Save"), PromptButton::cancel("Cancel")],
            cx,
        )
    });
    let Ok(rx) = asked else { return Answer::Cancel };
    match rx.await {
        Ok(0) if save_tab(this, id, false, cx).await => Answer::Save,
        Ok(1) => Answer::DontSave,
        _ => Answer::Cancel,
    }
}

/// Saves a tab (asking for a file name when it has none or `as_new`). Shows an error and returns false when the
/// write fails; the buffer stays dirty and the original file is untouched.
async fn save_tab(this: &WeakEntity<Workbench>, id: u64, as_new: bool, cx: &mut AsyncWindowContext) -> bool {
    let Ok(Some((view, path, name, dir))) = this.update_in(cx, |wb, _, _| match wb.area.content.get(&id) {
        Some(TabContent::Text(v)) => {
            let t = wb.area.model.get(id)?;
            let dir = t.path.as_ref().and_then(|p| p.parent().map(PathBuf::from)).or_else(|| wb.folder.clone()).or_else(|| std::env::current_dir().ok());
            Some((v.clone(), t.path.clone(), t.title.clone(), dir.unwrap_or_default()))
        }
        _ => None,
    }) else {
        return false;
    };
    let target = match path {
        Some(p) if !as_new => p,
        _ => {
            let Ok(rx) = this.update_in(cx, |_, _, cx| cx.prompt_for_new_path(&dir, Some(&name))) else { return false };
            match rx.await {
                Ok(Ok(Some(p))) => p,
                _ => return false,
            }
        }
    };
    let format_settings = cx
        .update(|_, cx| cx.try_global::<crate::settings::FormatSettings>().copied().unwrap_or_default())
        .unwrap_or_default();
    if format_settings.format_on_save {
        let timeout = std::time::Duration::from_millis(format_settings.participants_timeout_ms);
        if let Ok(task) = cx.update(|_, cx| {
            crate::lsp::apply::format_document_with_timeout(view.clone(), Some(timeout), cx)
        }) {
            task.await;
        }
    }
    let saved = this.update_in(cx, |wb, window, cx| {
        let bytes = view.read(cx).state.buffer.to_bytes();
        match save_atomic(&target, &bytes) {
            Ok(()) => {
                view.update(cx, |v, cx| {
                    v.state.buffer.mark_saved();
                    v.on_saved(target.clone(), cx);
                    cx.notify();
                });
                wb.area.model.set_path(id, target.clone());
                wb.area.record_history(target);
                wb.area.model.set_dirty(id, false);
                cx.notify();
                true
            }
            Err(e) => {
                let shown = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                wb.show_error(format!("Failed to save '{shown}'"), e.to_string(), window, cx);
                false
            }
        }
    });
    saved.unwrap_or(false)
}
