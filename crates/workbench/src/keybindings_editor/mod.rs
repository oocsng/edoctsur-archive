//! Keyboard Shortcuts editor (view, search, and writes).
pub(crate) mod define;
mod render;
pub(crate) use render::render_keybinding_chips;
pub mod search;

use crate::app::keystroke_name;
use crate::app::ContributionsGlobal;
use crate::extensions::InstalledGlobal;
#[cfg(test)]
use crate::keybinding_rows::rows_sorted;
use crate::keybinding_rows::{KeybindingRow, add_contributed, rows_by_precedence, sort_rows, user_settings_label};
use crate::keymap::Keymap;
use crate::text_input::{TextInput, TextInputEvent};
use define::{DefineWidget, Op, format_copy_json};
use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Pixels, Point,
    ScrollHandle, Window,
};
use search::{RowMatch, search_rows};

pub(crate) const PLACEHOLDER_SEARCH: &str = "Type to search in keybindings";
pub(crate) const PLACEHOLDER_RECORDING: &str = "Recording Keys. Press Escape to exit";

#[derive(Clone, Debug, PartialEq)]
pub enum KeybindingsEditorEvent {
    OpenContextMenu { row: KeybindingRow, at: Point<Pixels> },
    Edit {
        row: KeybindingRow,
        new_key: Option<String>,
        new_when: Option<Option<String>>,
        op: Op,
    },
}

pub(crate) struct WhenEdit {
    pub(crate) row: KeybindingRow,
    pub(crate) input: Entity<TextInput>,
}

pub struct KeybindingsEditor {
    pub query: Entity<TextInput>,
    pub recording: bool,
    pub by_precedence: bool,
    pub rows: Vec<KeybindingRow>,
    pub selected: usize,
    pub(crate) filtered: Vec<RowMatch>,
    pub(crate) hovered_row: Option<usize>,
    pub(crate) scroll: ScrollHandle,
    pub(crate) define: Option<DefineWidget>,
    pub(crate) when_edit: Option<WhenEdit>,
    recorded_keys: Vec<String>,
    pending_chord_k: bool,
    focus: FocusHandle,
}

impl EventEmitter<KeybindingsEditorEvent> for KeybindingsEditor {}

impl Focusable for KeybindingsEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn build_rows(by_precedence: bool, cx: &App) -> Vec<KeybindingRow> {
    let defaults = Keymap::default();
    let mut rows = rows_by_precedence(cx.try_global::<Keymap>().unwrap_or(&defaults));
    if let Some(contribs) = cx.try_global::<ContributionsGlobal>() {
        let installed = cx.try_global::<InstalledGlobal>().map(|g| g.0.read(cx));
        add_contributed(&mut rows, &contribs.0.commands, |id| {
            let ext = installed?.all().iter().find(|e| e.id == id)?;
            ext.manifest["displayName"].as_str().map(str::to_string)
        });
    }
    if !by_precedence {
        sort_rows(&mut rows);
    }
    rows
}

fn is_modifier_only(key: &str) -> bool {
    matches!(
        key,
        "" | "control" | "shift" | "alt" | "platform" | "cmd" | "super" | "meta" | "function"
    )
}

impl KeybindingsEditor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| TextInput::new(PLACEHOLDER_SEARCH, cx));
        cx.subscribe(&query, |this, _, ev: &TextInputEvent, cx| {
            if *ev == TextInputEvent::Changed {
                this.apply_filter(cx);
            }
        })
        .detach();

        cx.observe_global::<Keymap>(|this, cx| {
            this.refresh_rows(cx);
        })
        .detach();

        let focus = cx.focus_handle();
        window.focus(&query.focus_handle(cx), cx);

        let rows = build_rows(false, cx);
        let filtered = search_rows(&rows, "");

        Self {
            query,
            recording: false,
            by_precedence: false,
            rows,
            selected: 0,
            filtered,
            hovered_row: None,
            scroll: ScrollHandle::new(),
            define: None,
            when_edit: None,
            recorded_keys: Vec::new(),
            pending_chord_k: false,
            focus,
        }
    }

    pub fn is_focused_within(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window)
            || self.query.focus_handle(cx).is_focused(window)
            || self.when_edit.as_ref().is_some_and(|w| w.input.focus_handle(cx).is_focused(window))
    }

    pub fn captures_all_keys(&self, window: &Window, cx: &App) -> bool {
        self.define.is_some() || (self.recording && self.is_focused_within(window, cx))
    }

    pub fn selected_row(&self) -> Option<&KeybindingRow> {
        self.filtered.get(self.selected).and_then(|m| self.rows.get(m.index))
    }

    pub(crate) fn open_define(&mut self, row: KeybindingRow, add: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.set_recording(false, cx);
        self.when_edit = None;
        self.pending_chord_k = false;
        self.define = Some(DefineWidget::new(row, add));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn close_define(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.define.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub(crate) fn start_when_edit(&mut self, row: KeybindingRow, window: &mut Window, cx: &mut Context<Self>) {
        if row.keys.is_none() {
            return;
        }
        self.set_recording(false, cx);
        self.define = None;
        self.pending_chord_k = false;
        let initial = row.when.clone().unwrap_or_default();
        let input = cx.new(|cx| {
            let mut ti = TextInput::new("", cx);
            ti.set_text(&initial, cx);
            ti
        });
        window.focus(&input.focus_handle(cx), cx);
        self.when_edit = Some(WhenEdit { row, input });
        cx.notify();
    }

    pub(crate) fn copy_row(&self, row: &KeybindingRow, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(format_copy_json(row)));
    }

    pub(crate) fn handle_chord(&mut self, chord: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.when_edit.is_some() {
            return false;
        }
        let Some(row) = self.selected_row().cloned() else {
            return false;
        };
        match chord {
            "ctrl-k ctrl-k" => {
                let add = row.keys.is_none();
                self.open_define(row, add, window, cx);
                true
            }
            "ctrl-k ctrl-a" => {
                self.open_define(row, true, window, cx);
                true
            }
            "ctrl-k ctrl-e" => {
                if row.keys.is_some() {
                    self.start_when_edit(row, window, cx);
                }
                true
            }
            _ => false,
        }
    }

    pub fn refresh_rows(&mut self, cx: &mut Context<Self>) {
        self.rows = build_rows(self.by_precedence, cx);
        self.apply_filter(cx);
    }

    pub fn apply_filter(&mut self, cx: &mut Context<Self>) {
        let q = self.query.read(cx).text();
        self.filtered = search_rows(&self.rows, &q);
        self.selected = if self.filtered.is_empty() { 0 } else { self.selected.min(self.filtered.len() - 1) };
        self.hovered_row = None;
        cx.notify();
    }

    pub fn search(&mut self, query: &str, cx: &mut Context<Self>) {
        if self.query.read(cx).text() != query {
            self.query.update(cx, |ti, cx| ti.set_text_at_end(query, cx));
        }
        self.apply_filter(cx);
    }

    pub fn visible_rows(&self) -> Vec<&KeybindingRow> {
        self.filtered.iter().filter_map(|m| self.rows.get(m.index)).collect()
    }

    pub fn set_recording(&mut self, recording: bool, cx: &mut Context<Self>) {
        if self.recording == recording {
            return;
        }
        self.recording = recording;
        self.recorded_keys.clear();
        let placeholder = if recording { PLACEHOLDER_RECORDING } else { PLACEHOLDER_SEARCH };
        self.query.update(cx, |ti, cx| {
            ti.set_read_only(recording);
            ti.set_placeholder(placeholder, cx);
        });
        cx.notify();
    }

    pub fn toggle_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = !self.recording;
        self.set_recording(next, cx);
        if next {
            window.focus(&self.query.focus_handle(cx), cx);
        }
    }

    pub fn toggle_by_precedence(&mut self, cx: &mut Context<Self>) {
        self.by_precedence = !self.by_precedence;
        self.refresh_rows(cx);
    }

    pub fn select_row(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.filtered.is_empty() {
            return;
        }
        let next = idx.min(self.filtered.len() - 1);
        if self.selected != next {
            self.selected = next;
            self.scroll.scroll_to_item(next);
            cx.notify();
        }
    }

    /// Code-OSS shows modifiers pressed alone ("ctrl+shift") as a chord the next key replaces; it records key-downs only, so releases are skipped.
    pub(crate) fn on_modifiers_changed(&mut self, ev: &gpui::ModifiersChangedEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = &mut self.define else { return };
        let (old, new) = (std::mem::replace(&mut w.held, ev.modifiers), ev.modifiers);
        let pressed = (new.control && !old.control) || (new.shift && !old.shift) || (new.alt && !old.alt);
        if !pressed || new.platform {
            return;
        }
        let held = [(new.control, "ctrl"), (new.shift, "shift"), (new.alt, "alt")];
        let name = held.iter().filter(|(on, _)| *on).map(|(_, n)| *n).collect::<Vec<_>>().join("-");
        w.record_key(name, true, &self.rows);
        cx.notify();
    }

    pub(crate) fn on_capture_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = keystroke_name(&ev.keystroke);
        if self.define.is_some() {
            cx.stop_propagation();
            if key == "escape" {
                self.close_define(window, cx);
                return;
            }
            if key == "enter" {
                if let Some(new_key) = self.define.as_ref().and_then(DefineWidget::user_key) {
                    let w = self.define.take().unwrap();
                    let op = if w.add { Op::Add } else { Op::Define };
                    cx.emit(KeybindingsEditorEvent::Edit {
                        row: w.row,
                        new_key: Some(new_key),
                        new_when: None,
                        op,
                    });
                    window.focus(&self.focus, cx);
                    cx.notify();
                }
                return;
            }
            // modifier-only presses come as ModifiersChangedEvent (on_modifiers_changed)
            if is_modifier_only(&ev.keystroke.key) {
                return;
            }
            if let Some(w) = &mut self.define {
                w.record_key(key, false, &self.rows);
                cx.notify();
            }
            return;
        }

        if self.when_edit.is_some() {
            if key == "enter" {
                cx.stop_propagation();
                if let Some(we) = self.when_edit.take() {
                    let text = we.input.read(cx).text();
                    let trimmed = text.trim();
                    let new_when = (!trimmed.is_empty()).then(|| trimmed.to_string());
                    cx.emit(KeybindingsEditorEvent::Edit {
                        row: we.row,
                        new_key: None,
                        new_when: Some(new_when),
                        op: Op::SetWhen,
                    });
                    window.focus(&self.focus, cx);
                    cx.notify();
                }
                return;
            }
            if key == "escape" {
                cx.stop_propagation();
                self.when_edit = None;
                window.focus(&self.focus, cx);
                cx.notify();
                return;
            }
            return;
        }

        if self.recording {
            cx.stop_propagation();
            if key == "escape" || key == "alt-k" {
                self.set_recording(false, cx);
                return;
            }
            if is_modifier_only(&ev.keystroke.key) {
                return;
            }
            if self.recorded_keys.len() >= 2 {
                self.recorded_keys.clear();
            }
            self.recorded_keys.push(user_settings_label(&key));
            let q = format!("\"{}\"", self.recorded_keys.join(" "));
            self.search(&q, cx);
            return;
        }

        if self.pending_chord_k {
            self.pending_chord_k = false;
            if self.handle_chord(&format!("ctrl-k {key}"), window, cx) {
                cx.stop_propagation();
                return;
            }
        }

        let query_focused = self.query.focus_handle(cx).is_focused(window);
        match key.as_str() {
            "ctrl-k" => {
                self.pending_chord_k = true;
                cx.stop_propagation();
            }
            "alt-k" => {
                self.toggle_recording(window, cx);
                cx.stop_propagation();
            }
            "alt-p" => {
                self.toggle_by_precedence(cx);
                cx.stop_propagation();
            }
            "ctrl-f" => {
                window.focus(&self.query.focus_handle(cx), cx);
                self.query.update(cx, |ti, cx| ti.select_all(cx));
                cx.stop_propagation();
            }
            "up" if !self.filtered.is_empty() => {
                self.select_row(self.selected.saturating_sub(1), cx);
                cx.stop_propagation();
            }
            "down" if !self.filtered.is_empty() => {
                self.select_row((self.selected + 1).min(self.filtered.len() - 1), cx);
                cx.stop_propagation();
            }
            "enter" => {
                if let Some(row) = self.selected_row().cloned() {
                    let add = row.keys.is_none();
                    self.open_define(row, add, window, cx);
                    cx.stop_propagation();
                }
            }
            "delete" if !query_focused => {
                if let Some(row) = self.selected_row().cloned()
                    && row.keys.is_some()
                {
                    cx.emit(KeybindingsEditorEvent::Edit {
                        row,
                        new_key: None,
                        new_when: None,
                        op: Op::Remove,
                    });
                    cx.stop_propagation();
                }
            }
            "ctrl-c" if !query_focused => {
                if let Some(row) = self.selected_row().cloned() {
                    self.copy_row(&row, cx);
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Workbench;
    use crate::colors::ThemeGlobal;
    use crate::editor_area::TabContent;
    use crate::keybinding_rows::Source;
    use crate::keybindings::parse;
    use edoctsur_theme::Theme;
    use gpui::TestAppContext;
    use search::filter_rows;

    fn set_theme(cx: &mut TestAppContext) {
        let theme = Theme::load(
            &crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
    }

    #[test]
    fn filter_by_words() {
        let (bindings, warnings) = parse(
            r#"[
                { "key": "ctrl+alt+z", "command": "workbench.action.quit", "when": "editorTextFocus" }
            ]"#,
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        let km = Keymap::new(bindings);
        let rows = rows_sorted(&km);

        let by_label = filter_rows(&rows, "toggle panel");
        assert!(by_label.iter().any(|&i| rows[i].command == "workbench.action.togglePanel"));

        let by_id = filter_rows(&rows, "togglePanel");
        assert!(by_id.iter().any(|&i| rows[i].command == "workbench.action.togglePanel"));

        let by_key = filter_rows(&rows, "ctrl+j");
        assert!(by_key.iter().any(|&i| rows[i].command == "workbench.action.togglePanel"));

        let by_source = filter_rows(&rows, "User");
        assert!(by_source.iter().any(|&i| rows[i].command == "workbench.action.quit" && rows[i].source == Source::User));
        assert!(!by_source.iter().any(|&i| rows[i].command == "workbench.action.togglePanel"));

        let subset = vec![
            KeybindingRow {
                command: "workbench.action.quit".into(),
                label: Some("Quit".into()),
                keys: Some("ctrl-alt-z".into()),
                when: None,
                source: Source::User,
                extension: None,
            },
            KeybindingRow {
                command: "workbench.action.togglePanel".into(),
                label: Some("View: Toggle Panel Visibility".into()),
                keys: Some("ctrl-j".into()),
                when: None,
                source: Source::System,
                extension: None,
            },
        ];
        assert_eq!(filter_rows(&subset, "User"), vec![0]);
    }

    #[test]
    fn quoted_query_is_exact_key() {
        let (bindings, warnings) = parse(
            r#"[
                { "key": "ctrl+shift+b", "command": "workbench.action.quit" }
            ]"#,
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        let km = Keymap::new(bindings);
        let rows = rows_sorted(&km);

        let exact = filter_rows(&rows, "\"ctrl+b\"");
        assert!(!exact.is_empty());
        assert!(exact.iter().all(|&i| rows[i].keys.as_deref() == Some("ctrl-b")));
        assert!(!exact.iter().any(|&i| rows[i].command == "workbench.action.quit"));

        let loose = filter_rows(&rows, "ctrl+b");
        assert!(loose.iter().any(|&i| rows[i].keys.as_deref() == Some("ctrl-b")));
        assert!(loose.iter().any(|&i| rows[i].command == "workbench.action.quit"));
    }

    #[gpui::test]
    fn record_keys(cx: &mut TestAppContext) {
        set_theme(cx);
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();

        vcx.simulate_keystrokes("ctrl-k ctrl-s");
        vcx.run_until_parked();

        let ed = wb.read_with(vcx, |wb, _| {
            wb.area
                .model
                .active()
                .and_then(|id| wb.area.content.get(&id))
                .and_then(|c| match c {
                    TabContent::Keybindings(ed) => Some(ed.clone()),
                    _ => None,
                })
                .expect("Keyboard Shortcuts tab should be active")
        });

        vcx.simulate_keystrokes("alt-k");
        vcx.run_until_parked();
        ed.read_with(vcx, |ed, cx| {
            assert!(ed.recording);
            assert_eq!(ed.query.read(cx).placeholder(), PLACEHOLDER_RECORDING);
        });
        assert!(vcx.debug_bounds("kb-recording-badge").is_some());

        vcx.simulate_keystrokes("ctrl-b");
        vcx.run_until_parked();
        ed.read_with(vcx, |ed, cx| {
            assert_eq!(ed.query.read(cx).text(), "\"ctrl+b\"");
            assert!(!ed.visible_rows().is_empty());
            assert!(ed.visible_rows().iter().all(|r| r.keys.as_deref() == Some("ctrl-b")));
        });

        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        ed.read_with(vcx, |ed, cx| {
            assert!(!ed.recording);
            assert_eq!(ed.query.read(cx).placeholder(), PLACEHOLDER_SEARCH);
        });
    }

    #[gpui::test]
    fn sort_by_precedence_toggle(cx: &mut TestAppContext) {
        set_theme(cx);
        let (bindings, warnings) = parse(r#"[{ "key": "ctrl+alt+p", "command": "workbench.action.togglePanel" }]"#);
        assert!(warnings.is_empty());
        let km = Keymap::new(bindings);
        cx.update(|cx| cx.set_global(km.clone()));

        let (ed, vcx) = cx.add_window_view(KeybindingsEditor::new);
        vcx.run_until_parked();

        ed.read_with(vcx, |ed, _| {
            assert!(!ed.by_precedence);
            assert_eq!(ed.rows, rows_sorted(&km));
        });

        vcx.simulate_keystrokes("alt-p");
        vcx.run_until_parked();
        ed.read_with(vcx, |ed, _| {
            assert!(ed.by_precedence);
            assert_eq!(ed.rows, rows_by_precedence(&km));
        });

        vcx.simulate_keystrokes("alt-p");
        vcx.run_until_parked();
        ed.read_with(vcx, |ed, _| {
            assert!(!ed.by_precedence);
            assert_eq!(ed.rows, rows_sorted(&km));
        });
    }

    #[gpui::test]
    fn open_twice_reuses_tab(cx: &mut TestAppContext) {
        set_theme(cx);
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();

        vcx.simulate_keystrokes("ctrl-k ctrl-s");
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.area.model.tabs().len()), 1);
        assert_eq!(wb.read_with(vcx, |wb, _| wb.area.model.tabs()[0].title.clone()), "Keyboard Shortcuts");

        // Search box has focus when the tab opens.
        let search_focused = wb
            .update_in(vcx, |wb, window, cx| {
                wb.area
                    .model
                    .active()
                    .and_then(|id| wb.area.content.get(&id))
                    .is_some_and(|c| match c {
                        TabContent::Keybindings(ed) => ed.read(cx).query.focus_handle(cx).is_focused(window),
                        _ => false,
                    })
            });
        assert!(search_focused, "Keyboard Shortcuts search box should be focused on open");

        vcx.simulate_keystrokes("ctrl-k ctrl-s");
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.area.model.tabs().len()), 1);
        assert!(wb.read_with(vcx, |wb, _| {
            wb.area
                .model
                .active()
                .and_then(|id| wb.area.content.get(&id))
                .is_some_and(|c| matches!(c, TabContent::Keybindings(_)))
        }));
    }

    #[gpui::test]
    fn file_change_refreshes_rows(cx: &mut TestAppContext) {
        set_theme(cx);
        let (ed, vcx) = cx.add_window_view(KeybindingsEditor::new);
        vcx.run_until_parked();

        ed.read_with(vcx, |ed, _| {
            assert!(!ed.rows.iter().any(|r| r.keys.as_deref() == Some("ctrl-alt-shift-q")));
        });

        let (bindings, warnings) = parse(
            r#"[
                { "key": "ctrl+alt+shift+q", "command": "workbench.action.quit", "when": "editorTextFocus" }
            ]"#,
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        vcx.update(|_, cx| cx.set_global(Keymap::new(bindings)));
        vcx.run_until_parked();

        ed.read_with(vcx, |ed, _| {
            let row = ed
                .rows
                .iter()
                .find(|r| r.command == "workbench.action.quit" && r.source == Source::User)
                .expect("reloaded user row should appear");
            assert_eq!(row.keys.as_deref(), Some("ctrl-alt-shift-q"));
            assert_eq!(row.when.as_deref(), Some("editorTextFocus"));
            assert_eq!(row.source, Source::User);
        });
    }

    fn temp_user_dir(tag: &str) -> std::path::PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("edoctsur-kb-test-{}-{tag}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn setup_workbench(
        cx: &mut TestAppContext,
        dir: std::path::PathBuf,
    ) -> (Entity<Workbench>, &mut gpui::VisualTestContext) {
        set_theme(cx);
        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(None, window, cx);
            wb.user_dir_override = Some(dir);
            wb
        });
        vcx.run_until_parked();
        (wb, vcx)
    }

    fn open_kb_tab(wb: &Entity<Workbench>, vcx: &mut gpui::VisualTestContext) -> Entity<KeybindingsEditor> {
        wb.update_in(vcx, |wb, window, cx| wb.open_keybindings(window, cx));
        vcx.run_until_parked();
        wb.read_with(vcx, |wb, _| {
            wb.area
                .model
                .active()
                .and_then(|id| wb.area.content.get(&id))
                .and_then(|c| match c {
                    TabContent::Keybindings(ed) => Some(ed.clone()),
                    _ => None,
                })
                .expect("Keyboard Shortcuts tab should be active")
        })
    }

    fn parse_json(text: &str) -> serde_json::Value {
        jsonc_parser::parse_to_serde_value(text, &Default::default()).unwrap()
    }

    fn sample_system_panel_row() -> KeybindingRow {
        KeybindingRow {
            command: "workbench.action.togglePanel".into(),
            label: Some("View: Toggle Panel Visibility".into()),
            keys: Some("ctrl-j".into()),
            when: None,
            source: Source::System,
            extension: None,
        }
    }

    #[test]
    fn define_system_row_appends_and_removes_default() {
        let row = sample_system_panel_row();
        let out = define::edit_ops("[\n]", &row, Some("ctrl+b"), None, Op::Define).unwrap();
        let val = parse_json(&out);
        assert_eq!(
            val,
            serde_json::json!([
                { "key": "ctrl+b", "command": "workbench.action.togglePanel" },
                { "key": "ctrl+j", "command": "-workbench.action.togglePanel" }
            ])
        );
    }

    #[test]
    fn define_user_row_sets_key() {
        let initial = "[\n    {\n        \"key\": \"ctrl+b\",\n        \"command\": \"workbench.action.togglePanel\"\n    }\n]";
        let row = KeybindingRow {
            command: "workbench.action.togglePanel".into(),
            label: Some("View: Toggle Panel Visibility".into()),
            keys: Some("ctrl-b".into()),
            when: None,
            source: Source::User,
            extension: None,
        };
        let out = define::edit_ops(initial, &row, Some("ctrl+shift+j"), None, Op::Define).unwrap();
        let val = parse_json(&out);
        assert_eq!(
            val,
            serde_json::json!([
                { "key": "ctrl+shift+j", "command": "workbench.action.togglePanel" }
            ])
        );
    }

    #[test]
    fn add_keeps_existing() {
        let initial = "[\n    {\n        \"key\": \"ctrl+b\",\n        \"command\": \"workbench.action.togglePanel\"\n    }\n]";
        let row = KeybindingRow {
            command: "workbench.action.togglePanel".into(),
            label: Some("View: Toggle Panel Visibility".into()),
            keys: Some("ctrl-b".into()),
            when: None,
            source: Source::User,
            extension: None,
        };
        let out = define::edit_ops(initial, &row, Some("ctrl+alt+p"), None, Op::Add).unwrap();
        let val = parse_json(&out);
        assert_eq!(
            val,
            serde_json::json!([
                { "key": "ctrl+b", "command": "workbench.action.togglePanel" },
                { "key": "ctrl+alt+p", "command": "workbench.action.togglePanel" }
            ])
        );
    }

    #[test]
    fn remove_system_and_user() {
        let sys = sample_system_panel_row();
        let after_sys = define::edit_ops("[\n]", &sys, None, None, Op::Remove).unwrap();
        let val_sys = parse_json(&after_sys);
        assert_eq!(
            val_sys,
            serde_json::json!([
                { "key": "ctrl+j", "command": "-workbench.action.togglePanel" }
            ])
        );

        let user_row = KeybindingRow {
            command: "workbench.action.togglePanel".into(),
            label: Some("View: Toggle Panel Visibility".into()),
            keys: Some("ctrl-b".into()),
            when: None,
            source: Source::User,
            extension: None,
        };
        let initial_user = "[\n    {\n        \"key\": \"ctrl+b\",\n        \"command\": \"workbench.action.togglePanel\"\n    }\n]";
        let after_user = define::edit_ops(initial_user, &user_row, None, None, Op::Remove).unwrap();
        assert_eq!(after_user, "[]");
    }

    #[test]
    fn reset_user_row_deletes_removals() {
        let initial = "[\n    {\n        \"key\": \"ctrl+b\",\n        \"command\": \"workbench.action.togglePanel\"\n    },\n    {\n        \"key\": \"ctrl+j\",\n        \"command\": \"-workbench.action.togglePanel\"\n    },\n    {\n        \"key\": \"ctrl+alt+z\",\n        \"command\": \"workbench.action.quit\"\n    }\n]";
        let user_row = KeybindingRow {
            command: "workbench.action.togglePanel".into(),
            label: Some("View: Toggle Panel Visibility".into()),
            keys: Some("ctrl-b".into()),
            when: None,
            source: Source::User,
            extension: None,
        };
        let out = define::edit_ops(initial, &user_row, None, None, Op::Reset).unwrap();
        let val = parse_json(&out);
        assert_eq!(
            val,
            serde_json::json!([
                { "key": "ctrl+alt+z", "command": "workbench.action.quit" }
            ])
        );
    }

    #[test]
    fn set_when_and_clear_when() {
        let sys = sample_system_panel_row();
        let with_when = define::edit_ops("[\n]", &sys, None, Some(Some("editorTextFocus")), Op::SetWhen).unwrap();
        let val1 = parse_json(&with_when);
        assert_eq!(
            val1,
            serde_json::json!([
                { "key": "ctrl+j", "command": "workbench.action.togglePanel", "when": "editorTextFocus" },
                { "key": "ctrl+j", "command": "-workbench.action.togglePanel" }
            ])
        );

        let user_row = KeybindingRow {
            command: "workbench.action.togglePanel".into(),
            label: Some("View: Toggle Panel Visibility".into()),
            keys: Some("ctrl-j".into()),
            when: Some("editorTextFocus".into()),
            source: Source::User,
            extension: None,
        };
        let cleared = define::edit_ops(&with_when, &user_row, None, Some(Some("")), Op::SetWhen).unwrap();
        let val2 = parse_json(&cleared);
        assert_eq!(
            val2,
            serde_json::json!([
                { "key": "ctrl+j", "command": "workbench.action.togglePanel" },
                { "key": "ctrl+j", "command": "-workbench.action.togglePanel" }
            ])
        );
    }

    #[test]
    fn copy_formats() {
        let row = KeybindingRow {
            command: "workbench.action.togglePanel".into(),
            label: Some("View: Toggle Panel Visibility".into()),
            keys: Some("ctrl-j".into()),
            when: Some("editorTextFocus".into()),
            source: Source::User,
            extension: None,
        };
        assert_eq!(
            define::format_copy_json(&row),
            "{\n  \"key\": \"ctrl+j\",\n  \"command\": \"workbench.action.togglePanel\",\n  \"when\": \"editorTextFocus\"\n}"
        );
        let no_when = KeybindingRow { when: None, ..row.clone() };
        assert_eq!(
            define::format_copy_json(&no_when),
            "{\n  \"key\": \"ctrl+j\",\n  \"command\": \"workbench.action.togglePanel\"\n}"
        );
    }

    #[test]
    fn define_modifier_only_is_an_incomplete_chord() {
        // Code-OSS printKeybinding: a modifier-only press shows, and the next key replaces it
        let mut w = DefineWidget::new(sample_system_panel_row(), false);
        w.record_key("ctrl".into(), true, &[]);
        w.record_key("ctrl-shift".into(), true, &[]);
        assert_eq!(w.keys, vec!["ctrl-shift"]);
        assert_eq!(w.user_key().as_deref(), Some("ctrl+shift"));
        w.record_key("ctrl-shift-j".into(), false, &[]);
        assert_eq!(w.user_key().as_deref(), Some("ctrl+shift+j"));
        w.record_key("alt".into(), true, &[]);
        assert_eq!(w.keys, vec!["ctrl-shift-j", "alt"]);
        w.record_key("alt-x".into(), false, &[]);
        assert_eq!(w.user_key().as_deref(), Some("ctrl+shift+j alt+x"));
    }

    #[gpui::test]
    fn define_widget_shows_modifiers_pressed_alone(cx: &mut TestAppContext) {
        let dir = temp_user_dir("define_mods");
        let dir_kb = dir.clone();
        let (wb, vcx) = setup_workbench(cx, dir);
        let ed = open_kb_tab(&wb, vcx);
        ed.update(vcx, |ed, cx| ed.search("workbench.action.togglePanel", cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        let ctrl_shift = gpui::Modifiers { control: true, shift: true, ..Default::default() };
        vcx.simulate_modifiers_change(gpui::Modifiers { control: true, ..Default::default() });
        vcx.simulate_modifiers_change(ctrl_shift);
        vcx.run_until_parked();
        ed.read_with(vcx, |ed, _| assert_eq!(ed.define.as_ref().unwrap().keys, vec!["ctrl-shift"]));
        // releasing keeps what was shown
        vcx.simulate_modifiers_change(gpui::Modifiers::default());
        vcx.run_until_parked();
        ed.read_with(vcx, |ed, _| assert_eq!(ed.define.as_ref().unwrap().keys, vec!["ctrl-shift"]));
        vcx.simulate_modifiers_change(gpui::Modifiers { alt: true, ..Default::default() });
        vcx.run_until_parked();
        ed.read_with(vcx, |ed, _| assert_eq!(ed.define.as_ref().unwrap().user_key().as_deref(), Some("alt")));
        // VS Code saves a modifier-only chord as the key and removes the old default
        vcx.simulate_modifiers_change(gpui::Modifiers::default());
        vcx.simulate_modifiers_change(gpui::Modifiers { control: true, ..Default::default() });
        vcx.simulate_modifiers_change(ctrl_shift);
        vcx.simulate_modifiers_change(gpui::Modifiers::default());
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        let text = std::fs::read_to_string(dir_kb.join("keybindings.json")).unwrap();
        assert!(text.contains(r#""key": "ctrl+shift",
        "command": "workbench.action.togglePanel""#), "{text}");
        assert!(text.contains(r#""command": "-workbench.action.togglePanel""#), "{text}");
    }

    #[gpui::test]
    fn menu_open_flag_follows_context_menu(cx: &mut TestAppContext) {
        let dir = temp_user_dir("menu_flag");
        let (wb, vcx) = setup_workbench(cx, dir);
        let ed = open_kb_tab(&wb, vcx);
        let row = ed.read_with(vcx, |ed, _| ed.rows[0].clone());
        wb.update(vcx, |wb, cx| wb.open_keybinding_context_menu(ed.clone(), row, gpui::Point::default(), cx));
        vcx.run_until_parked();
        assert!(vcx.update(|_, cx| crate::context_menu::menu_open(cx)));
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(!vcx.update(|_, cx| crate::context_menu::menu_open(cx)));
    }

    #[gpui::test]
    fn define_widget_records_win_keys(cx: &mut TestAppContext) {
        let dir = temp_user_dir("define_win");
        let kb_path = dir.join("keybindings.json");
        std::fs::write(&kb_path, "[\n]").unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let ed = open_kb_tab(&wb, vcx);
        ed.update(vcx, |ed, cx| ed.search("workbench.action.togglePanel", cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("win-j");
        vcx.run_until_parked();
        ed.read_with(vcx, |ed, _| assert_eq!(ed.define.as_ref().unwrap().user_key().as_deref(), Some("win+j")));
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        let text = std::fs::read_to_string(&kb_path).unwrap();
        assert!(text.contains(r#""key": "win+j""#), "{text}");
    }

    #[gpui::test]
    fn define_widget(cx: &mut TestAppContext) {
        let dir = temp_user_dir("define_widget");
        let kb_path = dir.join("keybindings.json");
        std::fs::write(&kb_path, "[\n]").unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let ed = open_kb_tab(&wb, vcx);

        ed.update(vcx, |ed, cx| ed.search("workbench.action.togglePanel", cx));
        vcx.run_until_parked();

        // Enter opens the define widget.
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("kb-define-widget").is_some());
        ed.read_with(vcx, |ed, _| {
            assert!(ed.define.is_some());
            assert_eq!(define::DEFINE_MESSAGE, "Press desired key combination and then press ENTER.");
        });

        // Ctrl+K then Ctrl+X records a chord without starting a workbench chord.
        vcx.simulate_keystrokes("ctrl-k");
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.chord_message.is_none()));
        vcx.simulate_keystrokes("ctrl-x");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("kb-define-chips").is_some());
        ed.read_with(vcx, |ed, _| {
            let w = ed.define.as_ref().unwrap();
            assert_eq!(w.keys, vec!["ctrl-k", "ctrl-x"]);
            assert_eq!(w.user_key().as_deref(), Some("ctrl+k ctrl+x"));
        });

        // Escape cancels and writes nothing.
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(ed.read_with(vcx, |ed, _| ed.define.is_none()));
        assert_eq!(std::fs::read_to_string(&kb_path).unwrap(), "[\n]");

        // Open again; pressing a key used by 1 command (ctrl-j) shows "1 existing command has this keybinding".
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("ctrl-j");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("kb-define-existing").is_some());
        ed.read_with(vcx, |ed, _| {
            let w = ed.define.as_ref().unwrap();
            assert_eq!(w.existing, 1);
            assert_eq!(w.existing_message().as_deref(), Some("1 existing command has this keybinding"));
        });

        // Press ctrl-k ctrl-x and Enter to write.
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("ctrl-k");
        vcx.simulate_keystrokes("ctrl-x");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();

        assert!(ed.read_with(vcx, |ed, _| ed.define.is_none()));
        let text = std::fs::read_to_string(&kb_path).unwrap();
        let val = parse_json(&text);
        assert_eq!(
            val,
            serde_json::json!([
                { "key": "ctrl+k ctrl+x", "command": "workbench.action.togglePanel" },
                { "key": "ctrl+j", "command": "-workbench.action.togglePanel" }
            ])
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn context_menu_entries(cx: &mut TestAppContext) {
        use crate::context_menu::MenuEntry;

        let dir = temp_user_dir("ctx_menu");
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let ed = open_kb_tab(&wb, vcx);

        let describe = |entries: &[MenuEntry]| -> Vec<(&'static str, String, bool)> {
            entries
                .iter()
                .map(|e| match e {
                    MenuEntry::Separator => ("sep", String::new(), true),
                    MenuEntry::Action { label, enabled, .. } | MenuEntry::Toggle { label, enabled, .. } => ("act", label.clone(), *enabled),
                    MenuEntry::Submenu { label, .. } => ("sub", label.clone(), true),
                })
                .collect()
        };

        // 1. Bound System row.
        let sys_row = sample_system_panel_row();
        wb.update(vcx, |wb, cx| {
            wb.open_keybinding_context_menu(ed.clone(), sys_row.clone(), gpui::Point::default(), cx);
        });
        let sys_items = wb.read_with(vcx, |wb, _| describe(&wb.context_menu.as_ref().unwrap().entries));
        assert_eq!(
            sys_items,
            vec![
                ("act", "Copy".into(), true),
                ("act", "Copy Command ID".into(), true),
                ("act", "Copy Command Title".into(), true),
                ("sep", String::new(), true),
                ("act", "Change Keybinding...".into(), true),
                ("act", "Add Keybinding...".into(), true),
                ("sep", String::new(), true),
                ("act", "Remove Keybinding".into(), true),
                ("act", "Reset Keybinding".into(), false),
                ("sep", String::new(), true),
                ("act", "Change When Expression".into(), true),
                ("sep", String::new(), true),
                ("act", "Show Same Keybindings".into(), true),
            ]
        );

        // 2. Bound User row: Reset Keybinding is enabled.
        let user_row = KeybindingRow { source: Source::User, ..sys_row.clone() };
        wb.update(vcx, |wb, cx| {
            wb.open_keybinding_context_menu(ed.clone(), user_row, gpui::Point::default(), cx);
        });
        let user_items = wb.read_with(vcx, |wb, _| describe(&wb.context_menu.as_ref().unwrap().entries));
        assert_eq!(user_items[8], ("act", "Reset Keybinding".into(), true));

        // 3. Unbound row: only "Add Keybinding...", Remove/Reset/ChangeWhen/ShowSame disabled.
        let unbound_row = KeybindingRow {
            command: "workbench.action.quit".into(),
            label: Some("Quit".into()),
            keys: None,
            when: None,
            source: Source::System,
            extension: None,
        };
        wb.update(vcx, |wb, cx| {
            wb.open_keybinding_context_menu(ed.clone(), unbound_row, gpui::Point::default(), cx);
        });
        let unbound_items = wb.read_with(vcx, |wb, _| describe(&wb.context_menu.as_ref().unwrap().entries));
        assert_eq!(
            unbound_items,
            vec![
                ("act", "Copy".into(), true),
                ("act", "Copy Command ID".into(), true),
                ("act", "Copy Command Title".into(), true),
                ("sep", String::new(), true),
                ("act", "Add Keybinding...".into(), true),
                ("sep", String::new(), true),
                ("act", "Remove Keybinding".into(), false),
                ("act", "Reset Keybinding".into(), false),
                ("sep", String::new(), true),
                ("act", "Change When Expression".into(), false),
                ("sep", String::new(), true),
                ("act", "Show Same Keybindings".into(), false),
            ]
        );

        // Copy Command ID & Copy Command Title write to clipboard.
        wb.update(vcx, |wb, cx| {
            wb.open_keybinding_context_menu(ed.clone(), sys_row.clone(), gpui::Point::default(), cx);
        });
        let copy_id_run = wb.read_with(vcx, |wb, _| match &wb.context_menu.as_ref().unwrap().entries[1] {
            MenuEntry::Action { run, .. } => run.clone(),
            _ => panic!("expected action"),
        });
        wb.update_in(vcx, |wb, window, cx| copy_id_run(wb, window, cx));
        assert_eq!(
            vcx.read_from_clipboard().and_then(|c| c.text()),
            Some("workbench.action.togglePanel".to_string())
        );

        let copy_title_run = wb.read_with(vcx, |wb, _| match &wb.context_menu.as_ref().unwrap().entries[2] {
            MenuEntry::Action { run, .. } => run.clone(),
            _ => panic!("expected action"),
        });
        wb.update_in(vcx, |wb, window, cx| copy_title_run(wb, window, cx));
        assert_eq!(
            vcx.read_from_clipboard().and_then(|c| c.text()),
            Some("View: Toggle Panel Visibility".to_string())
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn keyboard_shortcuts_for_rows(cx: &mut TestAppContext) {
        let dir = temp_user_dir("row_shortcuts");
        let kb_path = dir.join("keybindings.json");
        std::fs::write(&kb_path, "[\n]").unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let ed = open_kb_tab(&wb, vcx);

        ed.update(vcx, |ed, cx| ed.search("workbench.action.togglePanel", cx));
        vcx.run_until_parked();
        // Focus the row list (not the search input) as if clicking the row.
        let row_bounds = vcx.debug_bounds("kb-row-0").expect("row 0");
        vcx.simulate_click(row_bounds.center(), gpui::Modifiers::none());
        vcx.run_until_parked();

        // Ctrl+K Ctrl+K -> Define.
        vcx.simulate_keystrokes("ctrl-k ctrl-k");
        vcx.run_until_parked();
        ed.read_with(vcx, |ed, _| {
            let w = ed.define.as_ref().expect("define widget should open on Ctrl+K Ctrl+K");
            assert!(!w.add);
        });
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();

        // Ctrl+K Ctrl+A -> Add.
        vcx.simulate_keystrokes("ctrl-k ctrl-a");
        vcx.run_until_parked();
        ed.read_with(vcx, |ed, _| {
            let w = ed.define.as_ref().expect("define widget should open on Ctrl+K Ctrl+A");
            assert!(w.add);
        });
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();

        // Ctrl+K Ctrl+E -> Change When.
        vcx.simulate_keystrokes("ctrl-k ctrl-e");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("kb-when-input").is_some());
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(ed.read_with(vcx, |ed, _| ed.when_edit.is_none()));

        // Ctrl+C -> Copy.
        vcx.simulate_keystrokes("ctrl-c");
        vcx.run_until_parked();
        assert_eq!(
            vcx.read_from_clipboard().and_then(|c| c.text()),
            Some("{\n  \"key\": \"ctrl+j\",\n  \"command\": \"workbench.action.togglePanel\"\n}".to_string())
        );

        // Delete -> Remove.
        vcx.simulate_keystrokes("delete");
        vcx.run_until_parked();
        let text = std::fs::read_to_string(&kb_path).unwrap();
        let val = parse_json(&text);
        assert_eq!(
            val,
            serde_json::json!([
                { "key": "ctrl+j", "command": "-workbench.action.togglePanel" }
            ])
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn invalid_keybindings_json_is_not_touched(cx: &mut TestAppContext) {
        let dir = temp_user_dir("invalid_kb_json");
        let kb_path = dir.join("keybindings.json");
        let broken = "[ { \"key\": \"ctrl+b\" \"command\": \"x\" } ]";
        std::fs::write(&kb_path, broken).unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let ed = open_kb_tab(&wb, vcx);

        ed.update(vcx, |ed, cx| ed.search("workbench.action.togglePanel", cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.simulate_keystrokes("ctrl-b");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();

        assert_eq!(std::fs::read_to_string(&kb_path).unwrap(), broken);
        let prompt = vcx.pending_prompt().expect("error prompt should be shown");
        assert!(
            prompt.0.starts_with("Error '")
                && prompt
                    .0
                    .ends_with("' while editing the keybinding. Please open 'keybindings.json' file and check for errors."),
            "unexpected error prompt: {:?}",
            prompt.0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn missing_keybindings_json_is_created(cx: &mut TestAppContext) {
        let dir = temp_user_dir("missing_kb_json");
        let kb_path = dir.join("keybindings.json");
        assert!(!kb_path.exists());
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let ed = open_kb_tab(&wb, vcx);

        ed.update(vcx, |ed, cx| ed.search("workbench.action.togglePanel", cx));
        vcx.run_until_parked();
        // Use Add (Ctrl+K Ctrl+A) to append a single entry and compare with golden `kbAppendEmpty`.
        let row_bounds = vcx.debug_bounds("kb-row-0").expect("row 0");
        vcx.simulate_click(row_bounds.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        vcx.simulate_keystrokes("ctrl-k ctrl-a");
        vcx.simulate_keystrokes("ctrl-b");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();

        let expected = "// Place your key bindings in this file to override the defaults\n[\n    {\n        \"key\": \"ctrl+b\",\n        \"command\": \"workbench.action.togglePanel\"\n    }\n]";
        assert_eq!(std::fs::read_to_string(&kb_path).unwrap(), expected);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn dirty_keybindings_json_is_refused(cx: &mut TestAppContext) {
        let dir = temp_user_dir("dirty_kb_json");
        let kb_path = dir.join("keybindings.json");
        std::fs::write(&kb_path, "[\n]").unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());

        // Open keybindings.json and make an unsaved edit.
        wb.update_in(vcx, |wb, window, cx| wb.open_path(kb_path.clone(), false, window, cx));
        vcx.run_until_parked();
        let kb_view = wb.read_with(vcx, |wb, _| wb.area.active_view().cloned().unwrap());
        kb_view.update(vcx, |v, cx| {
            let full = edoctsur_text::Range {
                start: edoctsur_text::Position { line: 0, column: 0 },
                end: edoctsur_text::Position { line: u32::MAX, column: u32::MAX },
            };
            v.apply_server_edits(
                &[edoctsur_text::Edit { range: full, text: "[\n    // dirty\n]".to_string() }],
                false,
                cx,
            );
        });
        assert!(kb_view.read_with(vcx, |v, _| v.state.buffer.is_dirty()));

        let ed = open_kb_tab(&wb, vcx);
        ed.update(vcx, |ed, cx| ed.search("workbench.action.togglePanel", cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.simulate_keystrokes("ctrl-b");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();

        let prompt = vcx.pending_prompt().expect("dirty error prompt should be shown");
        assert_eq!(
            prompt.0,
            "Unable to write because the keybindings configuration file has unsaved changes. Please save it first and then try again."
        );
        assert_eq!(std::fs::read_to_string(&kb_path).unwrap(), "[\n]");
        let buf_text = kb_view.read_with(vcx, |v, _| {
            v.state.buffer.text_in(edoctsur_text::Range {
                start: edoctsur_text::Position { line: 0, column: 0 },
                end: edoctsur_text::Position { line: u32::MAX, column: u32::MAX },
            })
        });
        assert_eq!(buf_text, "[\n    // dirty\n]");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
