//! Settings editor (view and search).
mod render;
pub mod search;

use crate::app::{ContributionsGlobal, UserSettingsJson};
use crate::controls::{SelectBox, SelectOption};
use crate::settings::load_user_settings_json;
use crate::settings_schema::{Control, SettingDef, TocNode, def, schema};
use crate::text_input::{TextInput, TextInputEvent};
use gpui::{
    App, AppContext, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, ScrollHandle, Task, Window,
};
use search::{search_settings, search_settings_with_user};
use serde_json::{Map, Value};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

pub(crate) const SEARCH_DEBOUNCE: Duration = Duration::from_millis(200);
pub(crate) const TOC_DEFAULT_WIDTH: f32 = 200.0;
pub(crate) const TOC_MIN_WIDTH: f32 = 100.0;
pub(crate) const NARROW_TOTAL_WIDTH: f32 = 200.0 + 500.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsEditorEvent {
    OpenSettingsJson,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TocEntry {
    pub id: String,
    pub label: String,
    pub level: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ListRow {
    GroupTitle { toc_id: String, label: String, level: u8 },
    Setting { key: &'static str, commonly_used: bool },
}

pub struct SettingsEditor {
    pub query: Entity<TextInput>,
    pub user: Map<String, Value>,
    pub(crate) active_query: String,
    pub(crate) search_results: Vec<&'static str>,
    pub(crate) toc_entries: Vec<TocEntry>,
    pub(crate) selected_toc: String,
    pub(crate) rows: Vec<ListRow>,
    pub(crate) scroll: ScrollHandle,
    pub(crate) toc_width: f32,
    pub(crate) resizing_toc: bool,
    pub(crate) editor_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) hovered_row: Option<usize>,
    pub(crate) focused_row: Option<usize>,
    pub(crate) text_inputs: HashMap<(bool, &'static str), Entity<TextInput>>,
    pub(crate) select_boxes: HashMap<(bool, &'static str), Entity<SelectBox>>,
    focus: FocusHandle,
    search_task: Option<Task<()>>,
}

impl EventEmitter<SettingsEditorEvent> for SettingsEditor {}

impl Focusable for SettingsEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn collect_toc(nodes: &[TocNode], level: u8, out: &mut Vec<TocEntry>) {
    for node in nodes {
        out.push(TocEntry { id: node.id.clone(), label: node.label.clone(), level });
        collect_toc(&node.children, level + 1, out);
    }
}

fn build_toc_entries() -> Vec<TocEntry> {
    let mut out = vec![TocEntry {
        id: "commonlyUsed".to_string(),
        label: "Commonly Used".to_string(),
        level: 1,
    }];
    collect_toc(&schema().toc, 1, &mut out);
    out
}

fn collect_toc_rows(nodes: &[TocNode], level: u8, out: &mut Vec<ListRow>) {
    for node in nodes {
        out.push(ListRow::GroupTitle { toc_id: node.id.clone(), label: node.label.clone(), level });
        for key in &node.settings {
            if let Some(d) = def(key) {
                out.push(ListRow::Setting { key: d.key.as_str(), commonly_used: false });
            }
        }
        collect_toc_rows(&node.children, level + 1, out);
    }
}

fn build_grouped_rows() -> Vec<ListRow> {
    let mut out = Vec::new();
    out.push(ListRow::GroupTitle {
        toc_id: "commonlyUsed".to_string(),
        label: "Commonly Used".to_string(),
        level: 1,
    });
    for key in &schema().commonly_used {
        if let Some(d) = def(key) {
            out.push(ListRow::Setting { key: d.key.as_str(), commonly_used: true });
        }
    }
    collect_toc_rows(&schema().toc, 1, &mut out);
    out
}

pub(crate) fn effective_value<'a>(def: &'a SettingDef, user: &'a Map<String, Value>) -> &'a Value {
    user.get(&def.key).unwrap_or(&def.default)
}

pub(crate) fn format_text_or_number(def: &SettingDef, val: &Value) -> String {
    match &def.control {
        Control::Number { .. } => match val {
            Value::Number(n) => n.to_string(),
            Value::Null => String::new(),
            _ => match &def.default {
                Value::Number(n) => n.to_string(),
                _ => String::new(),
            },
        },
        Control::Text => match val {
            Value::String(s) => s.clone(),
            _ => def.default.as_str().unwrap_or_default().to_string(),
        },
        _ => String::new(),
    }
}

pub(crate) fn format_enum_value(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    }
}

fn select_options_and_index(def: &SettingDef, val: &Value, cx: &App) -> (Vec<SelectOption>, usize) {
    match &def.control {
        Control::Enum { values, descriptions, .. } => {
            let options: Vec<SelectOption> = values
                .iter()
                .enumerate()
                .map(|(i, v)| SelectOption {
                    label: format_enum_value(v),
                    description: descriptions.get(i).cloned().unwrap_or_default(),
                })
                .collect();
            let idx = values
                .iter()
                .position(|v| v == val)
                .or_else(|| values.iter().position(|v| v == &def.default))
                .unwrap_or(0);
            (options, idx)
        }
        Control::ColorTheme => {
            let current = val.as_str().or_else(|| def.default.as_str()).unwrap_or("Dark 2026");
            if let Some(contribs) = cx.try_global::<ContributionsGlobal>()
                && !contribs.0.themes.is_empty()
            {
                let options: Vec<SelectOption> = contribs
                    .0
                    .themes
                    .iter()
                    .map(|t| SelectOption { label: t.label.clone(), description: String::new() })
                    .collect();
                let idx = contribs
                    .0
                    .themes
                    .iter()
                    .position(|t| t.id == current || t.label == current)
                    .unwrap_or(0);
                return (options, idx);
            }
            (vec![SelectOption { label: current.to_string(), description: String::new() }], 0)
        }
        Control::IconTheme => {
            let mut options = vec![SelectOption { label: "None".to_string(), description: String::new() }];
            let mut idx = 0usize;
            if let Some(contribs) = cx.try_global::<ContributionsGlobal>() {
                for (i, t) in contribs.0.icon_themes.iter().enumerate() {
                    options.push(SelectOption { label: t.label.clone(), description: String::new() });
                    if let Value::String(s) = val
                        && (t.id == *s || t.label == *s)
                    {
                        idx = i + 1;
                    }
                }
            } else if let Value::String(s) = val
                && !s.is_empty()
            {
                options.push(SelectOption { label: s.clone(), description: String::new() });
                idx = 1;
            }
            (options, idx)
        }
        _ => (Vec::new(), 0),
    }
}

impl SettingsEditor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let user = cx
            .try_global::<UserSettingsJson>()
            .map(|g| g.0.clone())
            .unwrap_or_else(|| load_user_settings_json().as_object().cloned().unwrap_or_default());

        let query = cx.new(|cx| TextInput::new("Search settings", cx));
        cx.subscribe(&query, |this, _, ev: &TextInputEvent, cx| {
            if *ev == TextInputEvent::Changed {
                let q = this.query.read(cx).text();
                this.search_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SEARCH_DEBOUNCE).await;
                    this.update(cx, |ed, cx| ed.apply_search(&q, cx)).ok();
                }));
            }
        })
        .detach();

        cx.observe_global::<UserSettingsJson>(|this, cx| {
            let map = cx.global::<UserSettingsJson>().0.clone();
            this.set_user_values(map, cx);
        })
        .detach();

        let focus = cx.focus_handle();
        window.focus(&query.focus_handle(cx), cx);

        let mut text_inputs = HashMap::new();
        let mut select_boxes = HashMap::new();
        let commonly: std::collections::HashSet<&str> = schema().commonly_used.iter().map(String::as_str).collect();

        for sdef in &schema().settings {
            let key = sdef.key.as_str();
            let slots: &[bool] = if commonly.contains(key) { &[false, true] } else { &[false] };
            let val = effective_value(sdef, &user);
            match &sdef.control {
                Control::Number { .. } | Control::Text => {
                    let initial = format_text_or_number(sdef, val);
                    for &cu in slots {
                        let init = initial.clone();
                        let input = cx.new(|cx| {
                            let mut ti = TextInput::new("", cx);
                            ti.set_text_at_end(&init, cx);
                            ti
                        });
                        text_inputs.insert((cu, key), input);
                    }
                }
                Control::Enum { .. } | Control::ColorTheme | Control::IconTheme => {
                    let (options, selected) = select_options_and_index(sdef, val, cx);
                    for &cu in slots {
                        let opts = options.clone();
                        let sb = cx.new(|cx| SelectBox::new(opts, selected, cx));
                        select_boxes.insert((cu, key), sb);
                    }
                }
                Control::Bool | Control::Complex => {}
            }
        }

        let toc_entries = build_toc_entries();
        let rows = build_grouped_rows();

        Self {
            query,
            user,
            active_query: String::new(),
            search_results: Vec::new(),
            toc_entries,
            selected_toc: "commonlyUsed".to_string(),
            rows,
            scroll: ScrollHandle::new(),
            toc_width: TOC_DEFAULT_WIDTH,
            resizing_toc: false,
            editor_bounds: Rc::new(Cell::new(Bounds::default())),
            hovered_row: None,
            focused_row: None,
            text_inputs,
            select_boxes,
            focus,
            search_task: None,
        }
    }

    pub fn is_searching(&self) -> bool {
        !self.active_query.trim().is_empty()
    }

    pub fn set_user_values(&mut self, user: Map<String, Value>, cx: &mut Context<Self>) {
        self.user = user;
        self.sync_controls(cx);
        if self.is_searching() {
            let q = self.active_query.clone();
            self.apply_search(&q, cx);
        } else {
            cx.notify();
        }
    }

    fn sync_controls(&self, cx: &mut Context<Self>) {
        for (&(_, key), input) in &self.text_inputs {
            if let Some(sdef) = def(key) {
                let text = format_text_or_number(sdef, effective_value(sdef, &self.user));
                input.update(cx, |ti, cx| {
                    if ti.text() != text {
                        ti.set_text_at_end(&text, cx);
                    }
                });
            }
        }
        for (&(_, key), sb) in &self.select_boxes {
            if let Some(sdef) = def(key) {
                let (_, selected) = select_options_and_index(sdef, effective_value(sdef, &self.user), cx);
                sb.update(cx, |s, cx| s.set_selected(selected, cx));
            }
        }
    }

    /// Runs search immediately (cancelling any pending debounce) and syncs the search box.
    pub fn search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.search_task = None;
        if self.query.read(cx).text() != query {
            self.query.update(cx, |ti, cx| ti.set_text_at_end(query, cx));
        }
        self.apply_search(query, cx);
    }

    fn apply_search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.active_query = query.to_string();
        if query.trim().is_empty() {
            self.search_results.clear();
            self.rows = build_grouped_rows();
        } else {
            self.search_results = if self.user.is_empty() {
                search_settings(query)
            } else {
                search_settings_with_user(query, &self.user)
            };
            self.rows = self
                .search_results
                .iter()
                .map(|&key| ListRow::Setting { key, commonly_used: false })
                .collect();
        }
        self.hovered_row = None;
        self.focused_row = None;
        cx.notify();
    }

    /// Returns the setting keys currently listed (in search order when searching, or grouped TOC order otherwise).
    pub fn visible_keys(&self) -> Vec<&'static str> {
        if self.is_searching() {
            self.search_results.clone()
        } else {
            self.rows
                .iter()
                .filter_map(|r| match r {
                    ListRow::Setting { key, .. } => Some(*key),
                    ListRow::GroupTitle { .. } => None,
                })
                .collect()
        }
    }

    /// Selects a TOC node and scrolls the settings list so that group's header sits at the top.
    pub fn select_toc(&mut self, toc_id: &str, cx: &mut Context<Self>) {
        self.selected_toc = toc_id.to_string();
        if let Some(idx) = self
            .rows
            .iter()
            .position(|r| matches!(r, ListRow::GroupTitle { toc_id: id, .. } if id == toc_id))
        {
            self.scroll.scroll_to_top_of_item(idx);
        }
        cx.notify();
    }

    /// Returns the first setting key visible in the list viewport (used after TOC scrolling).
    pub fn first_visible_key(&self) -> Option<&'static str> {
        let viewport = self.scroll.bounds();
        if f32::from(viewport.size.height) > 0.0 {
            let visible_top = viewport.top() - self.scroll.offset().y;
            for (i, row) in self.rows.iter().enumerate() {
                if let ListRow::Setting { key, .. } = row
                    && let Some(b) = self.scroll.bounds_for_item(i)
                    && b.bottom() > visible_top
                {
                    return Some(*key);
                }
            }
        }
        // Fallback before layout: first setting after the selected TOC header.
        let start = self
            .rows
            .iter()
            .position(|r| matches!(r, ListRow::GroupTitle { toc_id, .. } if toc_id == &self.selected_toc))
            .unwrap_or(0);
        self.rows[start..].iter().find_map(|r| match r {
            ListRow::Setting { key, .. } => Some(*key),
            ListRow::GroupTitle { .. } => None,
        })
    }

    /// Reveals a setting referenced by a `#key#` link in a description.
    pub fn reveal_setting(&mut self, key: &'static str, cx: &mut Context<Self>) {
        if self.is_searching() && !self.search_results.contains(&key) {
            self.search("", cx);
        }
        if let Some(idx) = self
            .rows
            .iter()
            .position(|r| matches!(r, ListRow::Setting { key: k, commonly_used: false } if *k == key))
            .or_else(|| self.rows.iter().position(|r| matches!(r, ListRow::Setting { key: k, .. } if *k == key)))
        {
            self.focused_row = Some(idx);
            self.scroll.scroll_to_top_of_item(idx);
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Workbench;
    use crate::colors::ThemeGlobal;
    use crate::editor_area::TabContent;
    use edoctsur_theme::Theme;
    use gpui::{Modifiers, TestAppContext};

    fn set_theme(cx: &mut TestAppContext) {
        let theme = Theme::load(
            &crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
    }

    #[gpui::test]
    fn open_settings_twice_reuses_tab(cx: &mut TestAppContext) {
        set_theme(cx);
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();

        vcx.simulate_keystrokes("ctrl-,");
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.area.model.tabs().len()), 1);
        assert_eq!(wb.read_with(vcx, |wb, _| wb.area.model.tabs()[0].title.clone()), "Settings");

        vcx.simulate_keystrokes("ctrl-,");
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.area.model.tabs().len()), 1);
        assert!(wb.read_with(vcx, |wb, _| {
            wb.area
                .model
                .active()
                .and_then(|id| wb.area.content.get(&id))
                .is_some_and(|c| matches!(c, TabContent::Settings(_)))
        }));
    }

    #[gpui::test]
    fn toc_click_scrolls_to_group(cx: &mut TestAppContext) {
        set_theme(cx);
        let (ed, vcx) = cx.add_window_view(SettingsEditor::new);
        vcx.run_until_parked();

        let find_toc = vcx.debug_bounds("settings-toc-editor/find").expect("Find TOC entry should render");
        vcx.simulate_click(find_toc.center(), Modifiers::none());
        vcx.run_until_parked();

        let first = ed.read_with(vcx, |ed, _| ed.first_visible_key());
        assert!(
            matches!(first, Some("editor.find.loop" | "editor.find.seedSearchStringFromSelection")),
            "expected Find setting at top of list after clicking Find TOC, got {first:?}"
        );
    }

    #[gpui::test]
    fn no_results_hides_toc_and_list_and_user_values_sync_controls(cx: &mut TestAppContext) {
        set_theme(cx);
        let (ed, vcx) = cx.add_window_view(SettingsEditor::new);
        vcx.run_until_parked();

        let mut user = Map::new();
        user.insert("editor.fontSize".into(), serde_json::json!(18));
        user.insert("editor.acceptSuggestionOnEnter".into(), serde_json::json!("off"));
        ed.update(vcx, |ed, cx| ed.set_user_values(user, cx));
        vcx.run_until_parked();

        ed.read_with(vcx, |ed, cx| {
            assert_eq!(ed.text_inputs[&(false, "editor.fontSize")].read(cx).text(), "18");
            // "off" is index 2 in ["on", "smart", "off"]
            assert_eq!(ed.select_boxes[&(false, "editor.acceptSuggestionOnEnter")].read(cx).selected(), 2);
        });

        ed.update(vcx, |ed, cx| ed.search("xyz", cx));
        vcx.run_until_parked();
        assert!(ed.read_with(vcx, |ed, _| ed.visible_keys().is_empty()));
        assert!(vcx.debug_bounds("settings-no-results").is_some());
        assert!(vcx.debug_bounds("settings-toc").is_none());
        assert!(vcx.debug_bounds("settings-list").is_none());
    }
}
