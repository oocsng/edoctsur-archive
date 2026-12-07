//! Keyboard Shortcuts editor (view and search).
mod render;
pub mod search;

use crate::app::keystroke_name;
use crate::keybinding_rows::{KeybindingRow, rows_by_precedence, rows_sorted, user_settings_label};
use crate::keymap::Keymap;
use crate::text_input::{TextInput, TextInputEvent};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Pixels, Point, ScrollHandle,
    Window,
};
use search::{RowMatch, search_rows};

pub(crate) const PLACEHOLDER_SEARCH: &str = "Type to search in keybindings";
pub(crate) const PLACEHOLDER_RECORDING: &str = "Recording Keys. Press Escape to exit";

#[derive(Clone, Debug, PartialEq)]
pub enum KeybindingsEditorEvent {
    OpenContextMenu { row: KeybindingRow, at: Point<Pixels> },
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
    recorded_keys: Vec<String>,
    focus: FocusHandle,
}

impl EventEmitter<KeybindingsEditorEvent> for KeybindingsEditor {}

impl Focusable for KeybindingsEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn build_rows(by_precedence: bool, cx: &App) -> Vec<KeybindingRow> {
    match cx.try_global::<Keymap>() {
        Some(km) if by_precedence => rows_by_precedence(km),
        Some(km) => rows_sorted(km),
        None if by_precedence => rows_by_precedence(&Keymap::default()),
        None => rows_sorted(&Keymap::default()),
    }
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
            recorded_keys: Vec::new(),
            focus,
        }
    }

    pub fn is_focused_within(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window) || self.query.focus_handle(cx).is_focused(window)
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

    pub(crate) fn on_capture_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = keystroke_name(&ev.keystroke);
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

        match key.as_str() {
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
            },
            KeybindingRow {
                command: "workbench.action.togglePanel".into(),
                label: Some("View: Toggle Panel Visibility".into()),
                keys: Some("ctrl-j".into()),
                when: None,
                source: Source::System,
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
            assert!(!ed.rows.iter().any(|r| r.keys.as_deref() == Some("ctrl-alt-r")));
        });

        let (bindings, warnings) = parse(
            r#"[
                { "key": "ctrl+alt+r", "command": "workbench.action.quit", "when": "editorTextFocus" }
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
            assert_eq!(row.keys.as_deref(), Some("ctrl-alt-r"));
            assert_eq!(row.when.as_deref(), Some("editorTextFocus"));
            assert_eq!(row.source, Source::User);
        });
    }
}
