//! Settings editor (view and search).
mod render;
pub mod search;

use crate::app::{ContributionsGlobal, UserSettingsJson};
use crate::controls::{SelectBox, SelectBoxEvent, SelectOption};
use crate::settings::load_user_settings_json;
use crate::settings_schema::{Control, SettingDef, TocNode, def, schema};
use crate::text_input::{TextInput, TextInputEvent};
use gpui::{
    App, AppContext, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, Point, ScrollHandle, Task,
    Window,
};
use search::search_settings_with_extras;
use serde_json::{Map, Value};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

pub(crate) const SEARCH_DEBOUNCE: Duration = Duration::from_millis(200);
pub(crate) const SETTING_UPDATE_FAST_DEBOUNCE: Duration = Duration::from_millis(200);
pub(crate) const SETTING_UPDATE_SLOW_DEBOUNCE: Duration = Duration::from_millis(1000);
pub(crate) const TOC_DEFAULT_WIDTH: f32 = 200.0;
pub(crate) const TOC_MIN_WIDTH: f32 = 100.0;
pub(crate) const NARROW_TOTAL_WIDTH: f32 = 200.0 + 500.0;

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsEditorEvent {
    OpenSettingsJson,
    WriteSetting { key: String, value: Option<Value> },
    EditInSettingsJson { key: String },
    OpenGearMenu { key: String, at: Point<Pixels> },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PendingWrite {
    pub key: String,
    pub value: Option<Value>,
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
    Setting { key: String, commonly_used: bool },
}

pub(crate) type ExtSettingGroup = (String, String, Vec<String>);

pub struct SettingsEditor {
    pub query: Entity<TextInput>,
    pub user: Map<String, Value>,
    pub policy: Map<String, Value>,
    pub(crate) active_query: String,
    pub(crate) search_results: Vec<String>,
    pub(crate) toc_entries: Vec<TocEntry>,
    pub(crate) selected_toc: String,
    pub(crate) rows: Vec<ListRow>,
    pub(crate) scroll: ScrollHandle,
    pub(crate) toc_width: f32,
    pub(crate) resizing_toc: bool,
    pub(crate) editor_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) hovered_row: Option<usize>,
    pub(crate) focused_row: Option<usize>,
    pub(crate) text_inputs: HashMap<(bool, String), Entity<TextInput>>,
    pub(crate) select_boxes: HashMap<(bool, String), Entity<SelectBox>>,
    pub(crate) validation_errors: HashMap<String, String>,
    pub(crate) ext_defs: Vec<SettingDef>,
    pub(crate) ext_index: HashMap<String, usize>,
    pub(crate) ext_groups: Vec<ExtSettingGroup>,
    focused_input: Option<(bool, String)>,
    pending_write: Option<PendingWrite>,
    write_task: Option<Task<()>>,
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

fn build_toc_entries(ext_groups: &[ExtSettingGroup]) -> Vec<TocEntry> {
    let mut out = vec![TocEntry {
        id: "commonlyUsed".to_string(),
        label: "Commonly Used".to_string(),
        level: 1,
    }];
    collect_toc(&schema().toc, 1, &mut out);
    if !ext_groups.is_empty() {
        out.push(TocEntry {
            id: "extensions".to_string(),
            label: "Extensions".to_string(),
            level: 1,
        });
        for (toc_id, title, _) in ext_groups {
            out.push(TocEntry {
                id: toc_id.clone(),
                label: title.clone(),
                level: 2,
            });
        }
    }
    out
}

fn collect_toc_rows(nodes: &[TocNode], level: u8, out: &mut Vec<ListRow>) {
    for node in nodes {
        out.push(ListRow::GroupTitle { toc_id: node.id.clone(), label: node.label.clone(), level });
        for key in &node.settings {
            if let Some(d) = def(key) {
                out.push(ListRow::Setting { key: d.key.clone(), commonly_used: false });
            }
        }
        collect_toc_rows(&node.children, level + 1, out);
    }
}

fn build_grouped_rows(ext_groups: &[ExtSettingGroup]) -> Vec<ListRow> {
    let mut out = Vec::new();
    out.push(ListRow::GroupTitle {
        toc_id: "commonlyUsed".to_string(),
        label: "Commonly Used".to_string(),
        level: 1,
    });
    for key in &schema().commonly_used {
        if let Some(d) = def(key) {
            out.push(ListRow::Setting { key: d.key.clone(), commonly_used: true });
        }
    }
    collect_toc_rows(&schema().toc, 1, &mut out);
    if !ext_groups.is_empty() {
        out.push(ListRow::GroupTitle {
            toc_id: "extensions".to_string(),
            label: "Extensions".to_string(),
            level: 1,
        });
        for (toc_id, title, keys) in ext_groups {
            out.push(ListRow::GroupTitle {
                toc_id: toc_id.clone(),
                label: title.clone(),
                level: 2,
            });
            for key in keys {
                out.push(ListRow::Setting { key: key.clone(), commonly_used: false });
            }
        }
    }
    out
}

fn humanize_setting_label(key: &str) -> String {
    let tail = key.split('.').next_back().unwrap_or(key);
    let words = search::key_to_label(tail);
    words
        .split_whitespace()
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => {
                    let mut out: String = first.to_uppercase().collect();
                    out.push_str(chars.as_str());
                    out
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn control_from_schema(prop: &Value) -> Control {
    if let Some(enum_vals) = prop.get("enum").and_then(Value::as_array)
        && !enum_vals.is_empty()
    {
        let (descs, markdown) = if let Some(arr) = prop.get("markdownEnumDescriptions").and_then(Value::as_array) {
            (
                arr.iter().map(|v| v.as_str().unwrap_or_default().to_owned()).collect(),
                true,
            )
        } else if let Some(arr) = prop.get("enumDescriptions").and_then(Value::as_array) {
            (
                arr.iter().map(|v| v.as_str().unwrap_or_default().to_owned()).collect(),
                false,
            )
        } else {
            (Vec::new(), false)
        };
        return Control::Enum {
            values: enum_vals.clone(),
            descriptions: descs,
            markdown,
        };
    }

    let ty = match prop.get("type") {
        Some(Value::String(s)) => Some(s.as_str()),
        Some(Value::Array(arr)) => arr.first().and_then(Value::as_str),
        _ => None,
    };
    match ty {
        Some("boolean") => Control::Bool,
        Some("string") => Control::Text,
        Some("number") => Control::Number {
            integer: false,
            min: prop.get("minimum").and_then(Value::as_f64),
            max: prop.get("maximum").and_then(Value::as_f64),
        },
        Some("integer") => Control::Number {
            integer: true,
            min: prop.get("minimum").and_then(Value::as_f64),
            max: prop.get("maximum").and_then(Value::as_f64),
        },
        _ => Control::Complex,
    }
}

fn build_extension_settings(
    cx: &App,
) -> (Vec<SettingDef>, HashMap<String, usize>, Vec<ExtSettingGroup>) {
    let Some(contribs) = cx.try_global::<ContributionsGlobal>() else {
        return (Vec::new(), HashMap::new(), Vec::new());
    };
    let mut defs = Vec::new();
    let mut index = HashMap::new();
    let mut groups: Vec<(String, String, Vec<String>)> = Vec::new();
    let mut group_by_ext: HashMap<String, usize> = HashMap::new();
    let base_order = schema().settings.len();

    for cfg in &contribs.0.configuration {
        let g_idx = if let Some(&idx) = group_by_ext.get(&cfg.ext_id) {
            idx
        } else {
            let idx = groups.len();
            let toc_id = format!("ext/{}", cfg.ext_id);
            groups.push((toc_id, cfg.title.clone(), Vec::new()));
            group_by_ext.insert(cfg.ext_id.clone(), idx);
            idx
        };

        for (key, prop) in &cfg.properties {
            if def(key).is_some() || index.contains_key(key) {
                continue;
            }
            let (description, markdown) = if let Some(md) = prop.get("markdownDescription").and_then(Value::as_str) {
                (md.to_owned(), true)
            } else if let Some(d) = prop.get("description").and_then(Value::as_str) {
                (d.to_owned(), false)
            } else {
                (String::new(), false)
            };
            let default = prop
                .get("default")
                .cloned()
                .unwrap_or_else(|| crate::exthost::configuration::default_for_type(prop.get("type")));
            let sdef = SettingDef {
                key: key.clone(),
                category: groups[g_idx].1.clone(),
                label: humanize_setting_label(key),
                description,
                markdown,
                default,
                control: control_from_schema(prop),
                policy: None,
                order: base_order + defs.len(),
            };
            index.insert(key.clone(), defs.len());
            defs.push(sdef);
            groups[g_idx].2.push(key.clone());
        }
    }

    groups.retain(|(_, _, keys)| !keys.is_empty());
    (defs, index, groups)
}

pub(crate) fn effective_value<'a>(
    def: &'a SettingDef,
    user: &'a Map<String, Value>,
    policy: &'a Map<String, Value>,
) -> &'a Value {
    policy
        .get(&def.key)
        .or_else(|| user.get(&def.key))
        .unwrap_or(&def.default)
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

fn format_bound(n: f64) -> String {
    if n.fract() == 0.0 && n.is_finite() {
        format!("{}", n as i64)
    } else {
        n.to_string()
    }
}

fn values_equal(a: &Value, b: &Value) -> bool {
    if a == b {
        return true;
    }
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

pub(crate) fn validate(def: &SettingDef, text: &str) -> Result<Value, String> {
    match &def.control {
        Control::Number { integer, min, max } => {
            let trimmed = text.trim();
            let n: f64 = trimmed
                .parse()
                .ok()
                .filter(|v: &f64| v.is_finite())
                .ok_or_else(|| "Value must be a number.".to_string())?;
            if *integer && n.fract() != 0.0 {
                return Err("Value must be an integer.".to_string());
            }
            if let Some(lo) = min
                && n < *lo
            {
                return Err(format!("Value must be greater than or equal to {}.", format_bound(*lo)));
            }
            if let Some(hi) = max
                && n > *hi
            {
                return Err(format!("Value must be less than or equal to {}.", format_bound(*hi)));
            }
            if n.fract() == 0.0 && n >= i64::MIN as f64 && n <= i64::MAX as f64 {
                Ok(Value::Number(serde_json::Number::from(n as i64)))
            } else {
                serde_json::Number::from_f64(n)
                    .map(Value::Number)
                    .ok_or_else(|| "Value must be a number.".to_string())
            }
        }
        Control::Text => Ok(Value::String(text.to_string())),
        _ => Ok(Value::String(text.to_string())),
    }
}

fn select_value_at(def: &SettingDef, idx: usize, cx: &App) -> Option<Value> {
    match &def.control {
        Control::Enum { values, .. } => values.get(idx).cloned(),
        Control::ColorTheme => sorted_color_themes(cx).get(idx).map(|(id, _)| Value::String(id.clone())),
        Control::IconTheme => {
            if idx == 0 {
                Some(Value::Null)
            } else {
                cx.try_global::<ContributionsGlobal>()
                    .and_then(|c| c.0.icon_themes.get(idx - 1).map(|t| Value::String(t.id.clone())))
            }
        }
        Control::DefaultProfile => {
            if idx == 0 {
                Some(Value::Null)
            } else {
                available_default_profiles(cx)
                    .get(idx - 1)
                    .map(|p| Value::String(p.name.clone()))
            }
        }
        _ => None,
    }
}

fn select_options_and_index(def: &SettingDef, val: &Value, cx: &App) -> (Vec<SelectOption>, usize) {
    // Code-OSS settings tree: detail is the raw value when an item label exists; "default" marks the default value
    let decorator = |v: &Value| if *v == def.default { "default".to_string() } else { String::new() };
    match &def.control {
        Control::Enum { values, descriptions, .. } => {
            let options: Vec<SelectOption> = values
                .iter()
                .enumerate()
                .map(|(i, v)| SelectOption {
                    label: format_enum_value(v),
                    description: descriptions.get(i).cloned().unwrap_or_default(),
                    decorator: decorator(v),
                    ..Default::default()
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
            let themes = sorted_color_themes(cx);
            if !themes.is_empty() {
                let options: Vec<SelectOption> = themes
                    .iter()
                    .map(|(id, label)| SelectOption {
                        label: label.clone(),
                        detail: id.clone(),
                        decorator: decorator(&Value::String(id.clone())),
                        ..Default::default()
                    })
                    .collect();
                let idx = themes.iter().position(|(id, label)| id == current || label == current).unwrap_or(0);
                return (options, idx);
            }
            (vec![SelectOption { label: current.to_string(), ..Default::default() }], 0)
        }
        Control::IconTheme => {
            let mut options =
                vec![SelectOption { label: "None".to_string(), detail: "null".to_string(), decorator: decorator(&Value::Null), ..Default::default() }];
            let mut idx = 0usize;
            if let Some(contribs) = cx.try_global::<ContributionsGlobal>() {
                for (i, t) in contribs.0.icon_themes.iter().enumerate() {
                    options.push(SelectOption {
                        label: t.label.clone(),
                        detail: t.id.clone(),
                        decorator: decorator(&Value::String(t.id.clone())),
                        ..Default::default()
                    });
                    if let Value::String(s) = val
                        && (t.id == *s || t.label == *s)
                    {
                        idx = i + 1;
                    }
                }
            } else if let Value::String(s) = val
                && !s.is_empty()
            {
                options.push(SelectOption { label: s.clone(), ..Default::default() });
                idx = 1;
            }
            (options, idx)
        }
        // Code-OSS `terminalPlatformConfiguration.ts:441-478`, `terminalProfiles.ts:13-39`.
        Control::DefaultProfile => {
            let mut options = vec![SelectOption {
                label: "null".to_string(),
                description: "Automatically detect the default".to_string(),
                decorator: decorator(&Value::Null),
                ..Default::default()
            }];
            let mut idx = 0usize;
            for (i, p) in available_default_profiles(cx).into_iter().enumerate() {
                let name = p.name;
                let desc = format!("path: {}", p.path.display());
                if val.as_str() == Some(name.as_str()) {
                    idx = i + 1;
                }
                options.push(SelectOption {
                    decorator: decorator(&Value::String(name.clone())),
                    label: name,
                    description: desc,
                    ..Default::default()
                });
            }
            if idx == 0
                && let Value::String(s) = val
                && !s.is_empty()
            {
                idx = options.len();
                options.push(SelectOption { label: s.clone(), ..Default::default() });
            }
            (options, idx)
        }
        _ => (Vec::new(), 0),
    }
}

/// (settings id, label) of every color theme, sorted by label (localeCompare) like Code-OSS's color theme enum.
pub(crate) fn sorted_color_themes(cx: &App) -> Vec<(String, String)> {
    let mut themes: Vec<(String, String)> = cx
        .try_global::<ContributionsGlobal>()
        .map(|c| {
            c.0.themes
                .iter()
                .map(|t| (if t.id.is_empty() { t.label.clone() } else { t.id.clone() }, t.label.clone()))
                .collect()
        })
        .unwrap_or_default();
    themes.sort_by(|a, b| crate::keybinding_rows::locale_compare(&a.1, &b.1));
    themes
}

/// Detected terminal profiles for `terminal.integrated.defaultProfile.windows`
/// (Code-OSS `terminalPlatformConfiguration.ts:441-478`, `terminalProfiles.ts:13-39`).
fn available_default_profiles(cx: &App) -> Vec<edoctsur_terminal::Profile> {
    let settings = cx
        .try_global::<crate::settings::TerminalSettings>()
        .cloned()
        .unwrap_or_default();
    let wsl = if settings.use_wsl_profiles {
        edoctsur_terminal::wsl_distros()
    } else {
        Vec::new()
    };
    edoctsur_terminal::windows_profiles(
        settings.profiles.as_ref(),
        &|k| std::env::var(k).ok(),
        &|p| p.exists(),
        &edoctsur_terminal::fs_read_dir_names,
        &wsl,
    )
    .into_iter()
    .filter(|p| p.path.exists())
    .collect()
}

impl SettingsEditor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let user = cx
            .try_global::<UserSettingsJson>()
            .map(|g| g.0.clone())
            .unwrap_or_else(|| load_user_settings_json().as_object().cloned().unwrap_or_default());
        let policy = cx
            .try_global::<crate::policy::PolicyValues>()
            .map(|g| g.0.clone())
            .unwrap_or_default();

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

        cx.observe_global_in::<UserSettingsJson>(window, |this, window, cx| {
            this.refresh_focused_input(window, cx);
            let map = cx.global::<UserSettingsJson>().0.clone();
            this.set_user_values(map, cx);
        })
        .detach();

        cx.observe_global_in::<crate::policy::PolicyValues>(window, |this, window, cx| {
            this.refresh_focused_input(window, cx);
            let map = cx.global::<crate::policy::PolicyValues>().0.clone();
            this.set_policy_values(map, cx);
        })
        .detach();

        let focus = cx.focus_handle();
        window.focus(&query.focus_handle(cx), cx);

        let (ext_defs, ext_index, ext_groups) = build_extension_settings(cx);
        let mut text_inputs = HashMap::new();
        let mut select_boxes = HashMap::new();
        let commonly: std::collections::HashSet<&str> = schema().commonly_used.iter().map(String::as_str).collect();

        for sdef in schema().settings.iter().chain(ext_defs.iter()) {
            let key = sdef.key.as_str();
            let slots: &[bool] = if commonly.contains(key) { &[false, true] } else { &[false] };
            let locked = policy.contains_key(key);
            let val = effective_value(sdef, &user, &policy);
            match &sdef.control {
                Control::Number { .. } | Control::Text => {
                    let initial = format_text_or_number(sdef, val);
                    for &cu in slots {
                        let init = initial.clone();
                        let key_owned = sdef.key.clone();
                        let input = cx.new(|cx| {
                            let mut ti = TextInput::new("", cx);
                            ti.set_text_at_end(&init, cx);
                            ti.set_read_only(locked);
                            ti
                        });
                        cx.subscribe(&input, move |this, input, ev: &TextInputEvent, cx| {
                            if *ev == TextInputEvent::Changed {
                                let text = input.read(cx).text();
                                this.on_text_changed(cu, &key_owned, &text, cx);
                            }
                        })
                        .detach();
                        text_inputs.insert((cu, sdef.key.clone()), input);
                    }
                }
                Control::Enum { .. } | Control::ColorTheme | Control::IconTheme | Control::DefaultProfile => {
                    let (options, selected) = select_options_and_index(sdef, val, cx);
                    for &cu in slots {
                        let opts = options.clone();
                        let key_owned = sdef.key.clone();
                        let sb = cx.new(|cx| {
                            let mut box_ = SelectBox::new(opts, selected, cx);
                            box_.set_disabled(locked, cx);
                            box_
                        });
                        cx.subscribe(&sb, move |this, _, ev: &SelectBoxEvent, cx| {
                            let SelectBoxEvent::Changed(idx) = *ev;
                            this.on_select_changed(cu, &key_owned, idx, cx);
                        })
                        .detach();
                        select_boxes.insert((cu, sdef.key.clone()), sb);
                    }
                }
                Control::Bool | Control::Complex => {}
            }
        }

        let toc_entries = build_toc_entries(&ext_groups);
        let rows = build_grouped_rows(&ext_groups);

        Self {
            query,
            user,
            policy,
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
            validation_errors: HashMap::new(),
            ext_defs,
            ext_index,
            ext_groups,
            focused_input: None,
            pending_write: None,
            write_task: None,
            focus,
            search_task: None,
        }
    }

    pub(crate) fn setting_def(&self, key: &str) -> Option<&SettingDef> {
        def(key).or_else(|| self.ext_index.get(key).map(|&i| &self.ext_defs[i]))
    }

    pub fn is_searching(&self) -> bool {
        !self.active_query.trim().is_empty()
    }

    pub(crate) fn refresh_focused_input(&mut self, window: &Window, cx: &App) {
        self.focused_input = self
            .text_inputs
            .iter()
            .find_map(|(slot, input)| input.focus_handle(cx).is_focused(window).then(|| slot.clone()));
    }

    pub fn has_policy(&self, key: &str) -> bool {
        self.policy.contains_key(key)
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

    pub fn set_policy_values(&mut self, policy: Map<String, Value>, cx: &mut Context<Self>) {
        self.policy = policy;
        self.sync_controls(cx);
        if self.is_searching() {
            let q = self.active_query.clone();
            self.apply_search(&q, cx);
        } else {
            cx.notify();
        }
    }

    fn sync_controls(&self, cx: &mut Context<Self>) {
        for (slot @ (_, key), input) in &self.text_inputs {
            let locked = self.has_policy(key);
            if !locked && self.focused_input.as_ref() == Some(slot) {
                continue;
            }
            if let Some(sdef) = self.setting_def(key) {
                let text = format_text_or_number(sdef, effective_value(sdef, &self.user, &self.policy));
                input.update(cx, |ti, cx| {
                    ti.set_read_only(locked);
                    if ti.text() != text {
                        ti.set_text_at_end(&text, cx);
                    }
                });
            }
        }
        for ((_, key), sb) in &self.select_boxes {
            let locked = self.has_policy(key);
            if let Some(sdef) = self.setting_def(key) {
                let (_, selected) = select_options_and_index(sdef, effective_value(sdef, &self.user, &self.policy), cx);
                sb.update(cx, |s, cx| {
                    s.set_disabled(locked, cx);
                    s.set_selected(selected, cx);
                });
            }
        }
    }

    pub(crate) fn toggle_bool(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.has_policy(key) {
            return;
        }
        let Some(sdef) = self.setting_def(key) else { return };
        let current = effective_value(sdef, &self.user, &self.policy).as_bool().unwrap_or(false);
        self.schedule_write(key, Value::Bool(!current), SETTING_UPDATE_FAST_DEBOUNCE, cx);
    }

    fn on_text_changed(&mut self, source_cu: bool, key: &str, text: &str, cx: &mut Context<Self>) {
        if self.has_policy(key) {
            return;
        }
        let Some(sdef) = self.setting_def(key) else { return };
        match validate(sdef, text) {
            Ok(val) => {
                self.validation_errors.remove(key);
                for &cu in &[false, true] {
                    if let Some(input) = self.text_inputs.get(&(cu, key.to_owned())) {
                        input.update(cx, |ti, cx| {
                            ti.set_error(false, cx);
                            if cu != source_cu && ti.text() != text {
                                ti.set_text_at_end(text, cx);
                            }
                        });
                    }
                }
                self.schedule_write(key, val, SETTING_UPDATE_SLOW_DEBOUNCE, cx);
            }
            Err(msg) => {
                self.validation_errors.insert(key.to_owned(), msg);
                self.cancel_pending_for(key);
                for &cu in &[false, true] {
                    if let Some(input) = self.text_inputs.get(&(cu, key.to_owned())) {
                        input.update(cx, |ti, cx| ti.set_error(true, cx));
                    }
                }
                cx.notify();
            }
        }
    }

    fn on_select_changed(&mut self, source_cu: bool, key: &str, idx: usize, cx: &mut Context<Self>) {
        if self.has_policy(key) {
            return;
        }
        let Some(sdef) = self.setting_def(key) else { return };
        let Some(val) = select_value_at(sdef, idx, cx) else { return };
        if let Some(other) = self.select_boxes.get(&(!source_cu, key.to_owned())) {
            other.update(cx, |sb, cx| sb.set_selected(idx, cx));
        }
        self.schedule_write(key, val, SETTING_UPDATE_FAST_DEBOUNCE, cx);
    }

    fn schedule_write(&mut self, key: &str, new_value: Value, delay: Duration, cx: &mut Context<Self>) {
        if self.has_policy(key) {
            return;
        }
        let Some(default_val) = self.setting_def(key).map(|d| d.default.clone()) else {
            return;
        };
        if self.pending_write.as_ref().is_some_and(|p| p.key != key) {
            self.flush_pending_write(cx);
        }
        let write_val = if values_equal(&new_value, &default_val) { None } else { Some(new_value) };
        match &write_val {
            Some(v) => {
                self.user.insert(key.to_string(), v.clone());
            }
            None => {
                self.user.remove(key);
            }
        }
        self.pending_write = Some(PendingWrite { key: key.to_owned(), value: write_val });
        self.write_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |ed, cx| ed.flush_pending_write(cx)).ok();
        }));
        cx.notify();
    }

    pub(crate) fn flush_pending_write(&mut self, cx: &mut Context<Self>) {
        self.write_task = None;
        if let Some(pending) = self.pending_write.take() {
            cx.emit(SettingsEditorEvent::WriteSetting { key: pending.key, value: pending.value });
        }
    }

    pub(crate) fn take_pending_write(&mut self) -> Option<PendingWrite> {
        self.write_task = None;
        self.pending_write.take()
    }

    pub(crate) fn cancel_pending_for(&mut self, key: &str) {
        if self.pending_write.as_ref().is_some_and(|p| p.key == key) {
            self.pending_write = None;
            self.write_task = None;
        }
    }

    pub(crate) fn apply_reset_local(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.has_policy(key) {
            return;
        }
        self.user.remove(key);
        self.validation_errors.remove(key);
        if let Some(sdef) = self.setting_def(key) {
            let val = effective_value(sdef, &self.user, &self.policy);
            let text = format_text_or_number(sdef, val);
            let selected = select_options_and_index(sdef, val, cx).1;
            for &cu in &[false, true] {
                if let Some(input) = self.text_inputs.get(&(cu, key.to_owned())) {
                    input.update(cx, |ti, cx| {
                        ti.set_error(false, cx);
                        ti.set_text_at_end(&text, cx);
                    });
                }
                if let Some(sb) = self.select_boxes.get(&(cu, key.to_owned())) {
                    sb.update(cx, |s, cx| s.set_selected(selected, cx));
                }
            }
        }
        cx.notify();
    }

    /// Runs search immediately (cancelling any pending debounce) and syncs the search box.
    #[cfg(test)]
    pub(crate) fn results(&self) -> Vec<String> {
        self.search_results.clone()
    }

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
            self.rows = build_grouped_rows(&self.ext_groups);
        } else {
            self.search_results = match crate::extensions::split_ext_filter(query) {
                Some((id, rest)) => {
                    let keys = crate::extensions::contributed_settings(&id, cx);
                    let mut found = if rest.is_empty() {
                        self.ext_defs.iter().map(|d| d.key.to_string()).collect()
                    } else {
                        search_settings_with_extras(&rest, &self.user, &self.policy, &self.ext_defs)
                    };
                    found.retain(|key| keys.iter().any(|k| k == key));
                    found
                }
                None => search_settings_with_extras(query, &self.user, &self.policy, &self.ext_defs),
            };
            self.rows = self
                .search_results
                .iter()
                .map(|key| ListRow::Setting { key: key.clone(), commonly_used: false })
                .collect();
        }
        self.hovered_row = None;
        self.focused_row = None;
        cx.notify();
    }

    /// Returns the setting keys currently listed (in search order when searching, or grouped TOC order otherwise).
    pub fn visible_keys(&self) -> Vec<String> {
        if self.is_searching() {
            self.search_results.clone()
        } else {
            self.rows
                .iter()
                .filter_map(|r| match r {
                    ListRow::Setting { key, .. } => Some(key.clone()),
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
    pub fn first_visible_key(&self) -> Option<String> {
        let viewport = self.scroll.bounds();
        if f32::from(viewport.size.height) > 0.0 {
            let visible_top = viewport.top() - self.scroll.offset().y;
            for (i, row) in self.rows.iter().enumerate() {
                if let ListRow::Setting { key, .. } = row
                    && let Some(b) = self.scroll.bounds_for_item(i)
                    && b.bottom() > visible_top
                {
                    return Some(key.clone());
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
            ListRow::Setting { key, .. } => Some(key.clone()),
            ListRow::GroupTitle { .. } => None,
        })
    }

    /// Reveals a setting referenced by a `#key#` link in a description.
    pub fn reveal_setting(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.is_searching() && !self.search_results.iter().any(|k| k == key) {
            self.search("", cx);
        }
        if let Some(idx) = self
            .rows
            .iter()
            .position(|r| matches!(r, ListRow::Setting { key: k, commonly_used: false } if k == key))
            .or_else(|| self.rows.iter().position(|r| matches!(r, ListRow::Setting { key: k, .. } if k == key)))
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
            matches!(first.as_deref(), Some("editor.find.loop" | "editor.find.seedSearchStringFromSelection")),
            "expected Find setting at top of list after clicking Find TOC, got {first:?}"
        );
    }

    struct NarrowHost(Entity<SettingsEditor>);

    impl gpui::Render for NarrowHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            use gpui::{ParentElement, Styled};
            gpui::div().w(gpui::px(650.)).h_full().child(self.0.clone())
        }
    }

    #[gpui::test]
    fn narrow_editor_hides_toc_on_first_open(cx: &mut TestAppContext) {
        // a narrow editor in a wide window: the first frame only knows the window width
        set_theme(cx);
        let (_host, vcx) = cx.add_window_view(|window, cx| NarrowHost(cx.new(|cx| SettingsEditor::new(window, cx))));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("settings-toc").is_none());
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
            assert_eq!(ed.text_inputs[&(false, "editor.fontSize".into())].read(cx).text(), "18");
            // "off" is index 2 in ["on", "smart", "off"]
            assert_eq!(ed.select_boxes[&(false, "editor.acceptSuggestionOnEnter".into())].read(cx).selected(), 2);
        });

        ed.update(vcx, |ed, cx| ed.search("xyz", cx));
        vcx.run_until_parked();
        assert!(ed.read_with(vcx, |ed, _| ed.visible_keys().is_empty()));
        assert!(vcx.debug_bounds("settings-no-results").is_some());
        assert!(vcx.debug_bounds("settings-toc").is_none());
        assert!(vcx.debug_bounds("settings-list").is_none());
    }

    fn temp_user_dir(tag: &str) -> std::path::PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("edoctsur-settings-test-{}-{tag}-{n}", std::process::id()));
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

    fn open_settings_tab(wb: &Entity<Workbench>, vcx: &mut gpui::VisualTestContext) -> Entity<SettingsEditor> {
        wb.update_in(vcx, |wb, window, cx| wb.open_settings(window, cx));
        vcx.run_until_parked();
        wb.read_with(vcx, |wb, _| {
            wb.area
                .model
                .active()
                .and_then(|id| wb.area.content.get(&id))
                .and_then(|c| match c {
                    TabContent::Settings(ed) => Some(ed.clone()),
                    _ => None,
                })
                .expect("Settings tab should be active")
        })
    }

    #[gpui::test]
    fn long_markdown_description_stays_within_row_width(cx: &mut TestAppContext) {
        set_theme(cx);
        let (_ed, vcx) = cx.add_window_view(SettingsEditor::new);
        vcx.run_until_parked();

        let list = vcx.debug_bounds("settings-list").expect("settings list");
        // Bool setting with long markdown description + inline code + #key# ref (Commonly Used).
        let row_bool = vcx.debug_bounds("setting-row-cu-editor.formatOnSave").expect("formatOnSave row");
        let desc_bool = vcx.debug_bounds("setting-desc-cu-editor.formatOnSave").expect("formatOnSave desc");
        assert!(
            row_bool.right() <= list.right()
                && desc_bool.right() <= row_bool.right()
                && desc_bool.size.width <= row_bool.size.width,
            "bool markdown desc {desc_bool:?} must stay inside row {row_bool:?} and list {list:?}"
        );

        // Complex setting with very long markdown description + links + #key# refs.
        let row_complex = vcx.debug_bounds("setting-row-cu-files.exclude").expect("files.exclude row");
        let desc_complex = vcx.debug_bounds("setting-desc-cu-files.exclude").expect("files.exclude desc");
        assert!(
            row_complex.right() <= list.right()
                && desc_complex.right() <= row_complex.right()
                && desc_complex.size.width <= row_complex.size.width,
            "complex markdown desc {desc_complex:?} must stay inside row {row_complex:?} and list {list:?}"
        );
    }

    #[gpui::test]
    fn open_settings_focuses_search_box(cx: &mut TestAppContext) {
        set_theme(cx);
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();

        vcx.simulate_keystrokes("ctrl-,");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("l o o p");
        vcx.run_until_parked();

        let query = wb.read_with(vcx, |wb, cx| {
            wb.area
                .model
                .active()
                .and_then(|id| wb.area.content.get(&id))
                .and_then(|c| match c {
                    TabContent::Settings(ed) => Some(ed.read(cx).query.read(cx).text()),
                    _ => None,
                })
                .expect("Settings tab should be active")
        });
        assert_eq!(query, "loop");
    }

    #[gpui::test]
    fn toggle_bool_writes_file(cx: &mut TestAppContext) {
        let dir = temp_user_dir("toggle_bool");
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, "{\n}").unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let ed = open_settings_tab(&wb, vcx);

        ed.update(vcx, |ed, cx| ed.search("@id:editor.find.loop", cx));
        vcx.run_until_parked();

        let cb = vcx.debug_bounds("setting-bool-editor.find.loop").expect("editor.find.loop checkbox");
        vcx.simulate_click(cb.center(), Modifiers::none());
        vcx.background_executor.advance_clock(SETTING_UPDATE_FAST_DEBOUNCE);
        vcx.run_until_parked();

        let text = std::fs::read_to_string(&settings_path).unwrap();
        assert!(text.contains("\"editor.find.loop\": false"), "expected false written, got: {text:?}");

        // Clicking again sets it back to default (true), which removes the key.
        vcx.simulate_click(cb.center(), Modifiers::none());
        vcx.background_executor.advance_clock(SETTING_UPDATE_FAST_DEBOUNCE);
        vcx.run_until_parked();

        let text2 = std::fs::read_to_string(&settings_path).unwrap();
        assert!(!text2.contains("editor.find.loop"), "default value must remove key, got: {text2:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn number_validation(cx: &mut TestAppContext) {
        let font_size = def("editor.fontSize").unwrap();
        let delay = def("editor.quickSuggestionsDelay").unwrap();

        assert_eq!(validate(font_size, "abc"), Err("Value must be a number.".to_string()));
        assert_eq!(validate(delay, "1.5"), Err("Value must be an integer.".to_string()));
        assert_eq!(validate(font_size, "2"), Err("Value must be greater than or equal to 6.".to_string()));
        assert_eq!(validate(font_size, "200"), Err("Value must be less than or equal to 100.".to_string()));
        assert_eq!(validate(font_size, "16"), Ok(serde_json::json!(16)));

        // Typing an invalid value into Font Size shows the error and does not write to disk.
        let dir = temp_user_dir("number_validation");
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, "{\n}").unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let ed = open_settings_tab(&wb, vcx);

        let input = ed.read_with(vcx, |ed, _| ed.text_inputs[&(true, "editor.fontSize".into())].clone());
        vcx.update(|window, cx| {
            window.focus(&input.focus_handle(cx), cx);
            input.update(cx, |ti, cx| ti.select_all(cx));
        });
        vcx.simulate_keystrokes("a b c");
        vcx.background_executor.advance_clock(SETTING_UPDATE_SLOW_DEBOUNCE);
        vcx.run_until_parked();

        assert_eq!(
            ed.read_with(vcx, |ed, _| ed.validation_errors.get("editor.fontSize").cloned()),
            Some("Value must be a number.".to_string())
        );
        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), "{\n}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn text_debounce(cx: &mut TestAppContext) {
        let dir = temp_user_dir("text_debounce");
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, "{\n}").unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let ed = open_settings_tab(&wb, vcx);

        let input = ed.read_with(vcx, |ed, _| ed.text_inputs[&(true, "editor.fontSize".into())].clone());
        vcx.update(|window, cx| {
            window.focus(&input.focus_handle(cx), cx);
            input.update(cx, |ti, cx| ti.select_all(cx));
        });
        vcx.simulate_keystrokes("1");
        vcx.background_executor.advance_clock(Duration::from_millis(500));
        vcx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), "{\n}", "must not write before 1000ms");

        vcx.simulate_keystrokes("6");
        vcx.background_executor.advance_clock(Duration::from_millis(500));
        vcx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), "{\n}", "debounce resets on last key");

        vcx.background_executor.advance_clock(Duration::from_millis(500));
        vcx.run_until_parked();
        let after_num = std::fs::read_to_string(&settings_path).unwrap();
        assert!(after_num.contains("\"editor.fontSize\": 16"), "expected 16 written at 1000ms, got: {after_num:?}");

        // Bool writes after 200ms (fast debounce).
        ed.update(vcx, |ed, cx| ed.toggle_bool("editor.formatOnSave", cx));
        vcx.background_executor.advance_clock(Duration::from_millis(100));
        vcx.run_until_parked();
        assert!(!std::fs::read_to_string(&settings_path).unwrap().contains("editor.formatOnSave"));

        vcx.background_executor.advance_clock(Duration::from_millis(100));
        vcx.run_until_parked();
        assert!(std::fs::read_to_string(&settings_path).unwrap().contains("\"editor.formatOnSave\": true"));

        // Enum writes after 200ms (fast debounce).
        let sb = ed.read_with(vcx, |ed, _| ed.select_boxes[&(false, "editor.acceptSuggestionOnEnter".into())].clone());
        vcx.update(|window, cx| window.focus(&sb.focus_handle(cx), cx));
        vcx.simulate_keystrokes("enter down down enter");
        vcx.background_executor.advance_clock(Duration::from_millis(100));
        vcx.run_until_parked();
        assert!(!std::fs::read_to_string(&settings_path).unwrap().contains("editor.acceptSuggestionOnEnter"));

        vcx.background_executor.advance_clock(Duration::from_millis(100));
        vcx.run_until_parked();
        assert!(
            std::fs::read_to_string(&settings_path)
                .unwrap()
                .contains("\"editor.acceptSuggestionOnEnter\": \"off\"")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn pending_write_flushes(cx: &mut TestAppContext) {
        let dir = temp_user_dir("pending_flush");
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, "{\n}").unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let ed = open_settings_tab(&wb, vcx);

        // Start a slow-debounced write on editor.fontSize, then immediately change another key.
        let input = ed.read_with(vcx, |ed, _| ed.text_inputs[&(true, "editor.fontSize".into())].clone());
        vcx.update(|window, cx| {
            window.focus(&input.focus_handle(cx), cx);
            input.update(cx, |ti, cx| ti.select_all(cx));
        });
        vcx.simulate_keystrokes("1 8");
        vcx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), "{\n}");

        // Changing another key flushes editor.fontSize immediately.
        ed.update(vcx, |ed, cx| ed.toggle_bool("editor.formatOnSave", cx));
        vcx.run_until_parked();
        let text = std::fs::read_to_string(&settings_path).unwrap();
        assert!(text.contains("\"editor.fontSize\": 18"), "fontSize should flush immediately, got: {text:?}");
        assert!(!text.contains("editor.formatOnSave"), "new key is still pending");

        // Closing the Settings tab flushes editor.formatOnSave immediately.
        let tab_id = wb.read_with(vcx, |wb, _| wb.area.model.active().unwrap());
        wb.update_in(vcx, |wb, window, cx| wb.close_tab(tab_id, window, cx));
        vcx.run_until_parked();
        let text2 = std::fs::read_to_string(&settings_path).unwrap();
        assert!(text2.contains("\"editor.formatOnSave\": true"), "formatOnSave should flush on close, got: {text2:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn invalid_settings_json_is_not_touched(cx: &mut TestAppContext) {
        let dir = temp_user_dir("invalid_json");
        let settings_path = dir.join("settings.json");
        let broken = "{ \"a\": 1 \"b\": 2 }";
        std::fs::write(&settings_path, broken).unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let ed = open_settings_tab(&wb, vcx);

        ed.update(vcx, |ed, cx| ed.toggle_bool("editor.find.loop", cx));
        vcx.background_executor.advance_clock(SETTING_UPDATE_FAST_DEBOUNCE);
        vcx.run_until_parked();

        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), broken);
        let prompt = vcx.pending_prompt().expect("error prompt should be shown");
        assert_eq!(
            prompt.0,
            "Unable to write into user settings. Please open the user settings to correct errors/warnings in it and try again."
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn dirty_open_settings_json_is_edited_in_buffer(cx: &mut TestAppContext) {
        let dir = temp_user_dir("dirty_buffer");
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, "{\n}").unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());

        // Open settings.json in a tab and make an unsaved edit adding a comment.
        wb.update_in(vcx, |wb, window, cx| wb.open_path(settings_path.clone(), false, window, cx));
        vcx.run_until_parked();
        let view = wb.read_with(vcx, |wb, _| wb.area.active_view().cloned().unwrap());
        view.update(vcx, |v, cx| {
            let full = edoctsur_text::Range {
                start: edoctsur_text::Position { line: 0, column: 0 },
                end: edoctsur_text::Position { line: u32::MAX, column: u32::MAX },
            };
            v.apply_server_edits(
                &[edoctsur_text::Edit { range: full, text: "{\n    // keep me\n}".to_string() }],
                false,
                cx,
            );
        });
        assert!(view.read_with(vcx, |v, _| v.state.buffer.is_dirty()));

        // Toggle a setting in the Settings editor.
        let ed = open_settings_tab(&wb, vcx);
        ed.update(vcx, |ed, cx| ed.toggle_bool("editor.find.loop", cx));
        vcx.background_executor.advance_clock(SETTING_UPDATE_FAST_DEBOUNCE);
        vcx.run_until_parked();

        let disk = std::fs::read_to_string(&settings_path).unwrap();
        assert!(disk.contains("// keep me"), "unsaved comment must be preserved, got: {disk:?}");
        assert!(disk.contains("\"editor.find.loop\": false"), "setting must be written, got: {disk:?}");
        assert!(!view.read_with(vcx, |v, _| v.state.buffer.is_dirty()), "buffer should be saved");

        // Also verify dirty keybindings.json is refused.
        let kb_path = dir.join("keybindings.json");
        std::fs::write(&kb_path, "[\n]").unwrap();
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
        let err = wb.update_in(vcx, |wb, window, cx| {
            wb.edit_user_file(
                crate::app::UserFile::Keybindings,
                &[crate::json_edit::Seg::Index(-1)],
                Some(&serde_json::json!({"key": "ctrl+k", "command": "test"})),
                window,
                cx,
            )
        });
        assert_eq!(
            err,
            Err("Unable to write because the keybindings configuration file has unsaved changes. Please save it first and then try again.".to_string())
        );
        assert_eq!(std::fs::read_to_string(&kb_path).unwrap(), "[\n]");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn reset_of_unset_key_writes_nothing(cx: &mut TestAppContext) {
        let dir = temp_user_dir("noop_reset");
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, "{\n}").unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        wb.update_in(vcx, |wb, window, cx| wb.open_path(settings_path.clone(), false, window, cx));
        vcx.run_until_parked();
        let view = wb.read_with(vcx, |wb, _| wb.area.active_view().cloned().unwrap());
        view.update(vcx, |v, cx| {
            let full = edoctsur_text::Range {
                start: edoctsur_text::Position { line: 0, column: 0 },
                end: edoctsur_text::Position { line: u32::MAX, column: u32::MAX },
            };
            v.apply_server_edits(&[edoctsur_text::Edit { range: full, text: "{\n    // unsaved\n}".to_string() }], false, cx);
        });

        let ok = wb.update_in(vcx, |wb, window, cx| wb.write_setting(None, "editor.fontSize", None, window, cx));
        assert!(ok);
        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), "{\n}");
        assert!(view.read_with(vcx, |v, _| v.state.buffer.is_dirty()), "unsaved edits must stay unsaved");

        // missing file: a no-op reset does not create it
        std::fs::remove_file(&settings_path).unwrap();
        let other = temp_user_dir("noop_reset_missing");
        let (wb2, vcx2) = setup_workbench(cx, other.clone());
        assert!(wb2.update_in(vcx2, |wb, window, cx| wb.write_setting(None, "editor.fontSize", None, window, cx)));
        assert!(!other.join("settings.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[gpui::test]
    fn missing_settings_json_is_created(cx: &mut TestAppContext) {
        let dir = temp_user_dir("missing_file");
        let settings_path = dir.join("settings.json");
        assert!(!settings_path.exists());
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let ed = open_settings_tab(&wb, vcx);

        ed.update(vcx, |ed, cx| ed.toggle_bool("editor.find.loop", cx));
        vcx.background_executor.advance_clock(SETTING_UPDATE_FAST_DEBOUNCE);
        vcx.run_until_parked();

        assert!(settings_path.exists());
        let text = std::fs::read_to_string(&settings_path).unwrap();
        assert!(text.contains("\"editor.find.loop\": false"), "expected created file with setting, got: {text:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn reload_updates_values_but_keeps_focused_input(cx: &mut TestAppContext) {
        set_theme(cx);
        let (ed, vcx) = cx.add_window_view(SettingsEditor::new);
        vcx.run_until_parked();

        // Focus Font Size input and type "1" (invalid/in-progress typing).
        let input = ed.read_with(vcx, |ed, _| ed.text_inputs[&(true, "editor.fontSize".into())].clone());
        vcx.update(|window, cx| {
            window.focus(&input.focus_handle(cx), cx);
            input.update(cx, |ti, cx| ti.select_all(cx));
        });
        vcx.simulate_keystrokes("1");
        vcx.run_until_parked();
        assert_eq!(input.read_with(vcx, |ti, _| ti.text()), "1");

        // Simulate external settings.json reload changing both editor.find.loop and editor.fontSize.
        let mut reloaded = Map::new();
        reloaded.insert("editor.find.loop".into(), serde_json::json!(false));
        reloaded.insert("editor.fontSize".into(), serde_json::json!(20));
        vcx.update(|_, cx| cx.set_global(UserSettingsJson(reloaded)));
        vcx.run_until_parked();

        // Checkbox value updated, unfocused duplicate Font Size updated, focused Font Size kept "1".
        ed.read_with(vcx, |ed, cx| {
            assert_eq!(ed.user.get("editor.find.loop"), Some(&serde_json::json!(false)));
            assert_eq!(ed.text_inputs[&(true, "editor.fontSize".into())].read(cx).text(), "1");
            assert_eq!(ed.text_inputs[&(false, "editor.fontSize".into())].read(cx).text(), "20");
        });
    }

    #[gpui::test]
    fn gear_menu(cx: &mut TestAppContext) {
        let dir = temp_user_dir("gear_menu");
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, "{\n    \"editor.fontSize\": 16\n}").unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let _ed = open_settings_tab(&wb, vcx);

        let gear = vcx.debug_bounds("setting-gear-cu-editor.fontSize").expect("fontSize gear");

        // Copy Setting ID
        vcx.simulate_click(gear.center(), Modifiers::none());
        vcx.run_until_parked();
        let copy_id = vcx.debug_bounds("context-menu-item-2").expect("Copy Setting ID item");
        vcx.simulate_click(copy_id.center(), Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(
            vcx.read_from_clipboard().and_then(|c| c.text()),
            Some("editor.fontSize".to_string())
        );

        // Copy Setting as JSON
        vcx.simulate_click(gear.center(), Modifiers::none());
        vcx.run_until_parked();
        let copy_json = vcx.debug_bounds("context-menu-item-3").expect("Copy Setting as JSON item");
        vcx.simulate_click(copy_json.center(), Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(
            vcx.read_from_clipboard().and_then(|c| c.text()),
            Some("\"editor.fontSize\": 16".to_string())
        );

        // Reset Setting removes the key
        vcx.simulate_click(gear.center(), Modifiers::none());
        vcx.run_until_parked();
        let reset = vcx.debug_bounds("context-menu-item-0").expect("Reset Setting item");
        vcx.simulate_click(reset.center(), Modifiers::none());
        vcx.run_until_parked();
        let text = std::fs::read_to_string(&settings_path).unwrap();
        assert!(!text.contains("editor.fontSize"), "Reset Setting must remove key, got: {text:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn edit_in_settings_json(cx: &mut TestAppContext) {
        let dir = temp_user_dir("edit_in_json");
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, "{\n}").unwrap();
        let (wb, vcx) = setup_workbench(cx, dir.clone());
        let _ed = open_settings_tab(&wb, vcx);

        let link = vcx.debug_bounds("setting-edit-json-cu-files.exclude").expect("Edit in settings.json link");
        vcx.simulate_click(link.center(), Modifiers::none());
        vcx.run_until_parked();

        let text = std::fs::read_to_string(&settings_path).unwrap();
        assert!(text.contains("\"files.exclude\""), "missing key default must be written, got: {text:?}");

        let (active_path, cursor_line, line_text) = wb.read_with(vcx, |wb, cx| {
            let v = wb.area.active_view().expect("settings.json tab should be active").read(cx);
            let line = v.state.primary().head.line;
            (v.path.clone(), line, v.state.buffer.line(line))
        });
        assert_eq!(active_path, Some(settings_path));
        assert!(
            line_text.contains("\"files.exclude\""),
            "cursor on line {cursor_line} should be on files.exclude, got: {line_text:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn extensions_toc_and_controls_from_contributions(cx: &mut TestAppContext) {
        use edoctsur_extensions::{ConfigurationContribution, Contributions};
        use serde_json::json;

        set_theme(cx);
        let contribs = Contributions {
            configuration: vec![ConfigurationContribution {
                ext_id: "acme.lens".into(),
                title: "Error Lens".into(),
                properties: vec![
                    (
                        "errorLens.enabled".into(),
                        json!({ "type": "boolean", "default": true, "description": "Toggle error lens" }),
                    ),
                    (
                        "errorLens.fontWeight".into(),
                        json!({ "type": "string", "default": "normal" }),
                    ),
                    (
                        "errorLens.delay".into(),
                        json!({ "type": "number", "default": 0 }),
                    ),
                    (
                        "errorLens.messageBackgroundMode".into(),
                        json!({ "type": "string", "enum": ["line", "message", "none"], "default": "line" }),
                    ),
                    (
                        "errorLens.excludePatterns".into(),
                        json!({ "type": "array", "default": [] }),
                    ),
                ],
            }],
            ..Default::default()
        };
        cx.update(|cx| cx.set_global(ContributionsGlobal(contribs)));

        let (ed, vcx) = cx.add_window_view(SettingsEditor::new);
        vcx.run_until_parked();

        assert!(vcx.debug_bounds("settings-toc-extensions").is_some(), "Extensions TOC group should render");
        assert!(vcx.debug_bounds("settings-toc-ext/acme.lens").is_some(), "Error Lens TOC child should render");

        ed.update(vcx, |ed, cx| ed.search("errorLens", cx));
        vcx.run_until_parked();

        let keys = ed.read_with(vcx, |ed, _| ed.visible_keys());
        assert_eq!(keys.len(), 5, "all 5 contributed settings should match search: {keys:?}");
        assert!(vcx.debug_bounds("setting-bool-errorLens.enabled").is_some());
        assert!(vcx.debug_bounds("setting-edit-json-errorLens.excludePatterns").is_some());
    }

    #[gpui::test]
    fn policy_managed_settings_show_indicator_lock_controls_and_filter_has_policy(cx: &mut TestAppContext) {
        use crate::policy::{MemoryPolicySource, PolicyValues, RawPolicyValue};

        let dir = temp_user_dir("policy_settings_ui");
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"extensions.autoUpdate": "on", "extensions.autoUpdateDelay": 5}"#,
        )
        .unwrap();

        let mut mem = MemoryPolicySource::new();
        mem.insert("ExtensionsAutoUpdate", RawPolicyValue::String("off".into()))
            .insert("ExtensionsAutoUpdateDelay", RawPolicyValue::Number(24.0))
            .insert("AllowedExtensions", RawPolicyValue::String(r#"{"*": true}"#.into()));
        let policy_vals = PolicyValues::load(&mem);

        let (wb, vcx) = setup_workbench(cx, dir.clone());
        vcx.update(|_, cx| cx.set_global(policy_vals));
        let ed = open_settings_tab(&wb, vcx);

        // Filter to policy-managed settings with @hasPolicy.
        ed.update(vcx, |ed, cx| ed.search("@hasPolicy", cx));
        vcx.run_until_parked();
        let keys = ed.read_with(vcx, |ed, _| ed.visible_keys());
        assert_eq!(
            keys,
            vec!["extensions.allowed", "extensions.autoUpdate", "extensions.autoUpdateDelay"]
        );

        // Policy indicators render and complex "Edit in settings.json" is hidden.
        assert!(vcx.debug_bounds("setting-policy-extensions.autoUpdate").is_some());
        assert!(vcx.debug_bounds("setting-policy-extensions.autoUpdateDelay").is_some());
        assert!(vcx.debug_bounds("setting-policy-extensions.allowed").is_some());
        assert!(vcx.debug_bounds("setting-edit-json-extensions.allowed").is_none());

        // Controls reflect policy values (overriding user settings) and are locked.
        ed.read_with(vcx, |ed, cx| {
            let sb = ed.select_boxes[&(false, "extensions.autoUpdate".into())].read(cx);
            assert_eq!(sb.selected(), 1, "policy 'off' must override user 'on'");
            assert!(sb.is_disabled(), "policy-managed select box must be disabled");

            let ti = ed.text_inputs[&(false, "extensions.autoUpdateDelay".into())].read(cx);
            assert_eq!(ti.text(), "24", "policy 24 must override user 5");
        });

        // Programmatic edit / reset attempts on policy-managed settings are ignored.
        ed.update(vcx, |ed, cx| {
            ed.on_select_changed(false, "extensions.autoUpdate", 0, cx);
            ed.on_text_changed(false, "extensions.autoUpdateDelay", "99", cx);
            ed.apply_reset_local("extensions.autoUpdate", cx);
            assert!(ed.take_pending_write().is_none(), "policy-managed setting must not schedule writes");
        });

        // Gear menu Copy Setting as JSON copies the policy value, and Reset Setting is disabled.
        let gear = vcx
            .debug_bounds("setting-gear-extensions.autoUpdate")
            .expect("autoUpdate gear");
        vcx.simulate_click(gear.center(), Modifiers::none());
        vcx.run_until_parked();
        let copy_json = vcx.debug_bounds("context-menu-item-3").expect("Copy Setting as JSON");
        vcx.simulate_click(copy_json.center(), Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(
            vcx.read_from_clipboard().and_then(|c| c.text()),
            Some("\"extensions.autoUpdate\": \"off\"".to_string())
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
