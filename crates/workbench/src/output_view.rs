//! The Output panel view: toolbar, channel picker, filtering and auto scrolling (Code-OSS
//! `contrib/output/browser/{outputView,output.contribution,outputServices}.ts`).
use crate::app::Workbench;
use crate::colors::{color, color_or};
use crate::context_menu::{ContextMenu, MenuEntry};
use crate::controls::{SelectBox, SelectBoxEvent, SelectOption};
use crate::editor_view::EditorFont;
use crate::exthost::output::{OutputChannelsGlobal, notify_visible_channel};
use crate::exthost::{ChannelGroup, ChannelId, ExtHostGlobal, FileSource, OutputChannels};
use crate::find_widget::tooltip;
use crate::icons::icon;
use crate::lsp::LanguageServersGlobal;
use crate::scale::ui_scale;
use crate::text_input::{TextInput, TextInputEvent};
use edoctsur_exthost::uri::file_uri;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, HighlightStyle, InteractiveElement, IntoElement,
    ListAlignment, ListState, MouseButton, ParentElement, PathPromptOptions, StatefulInteractiveElement, Styled,
    StyledText, Task, Window, div, list, prelude::*, px,
};
use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Duration;

const FILTER_PLACEHOLDER: &str = "Filter (e.g. text, !excludeText, text1,text2)";
/// Code-OSS `outputView.ts:90` + `memento.ts:19` + `markers.ts:16` (`StorageScope.WORKSPACE`).
const FILTER_MEMENTO_KEY: &str = "memento/workbench.panel.markers";
/// `output/common/outputChannelModel.ts` `ThrottledDelayer(500)`.
const POLL: Duration = Duration::from_millis(500);
const LEVELS: [(u64, &str, &str); 5] =
    [(1, "trace", "Trace"), (2, "debug", "Debug"), (3, "info", "Info"), (4, "warning", "Warning"), (5, "error", "Error")];

/// A log line's level and category (`outputChannelModel.ts` `LOG_ENTRY_REGEX`).
fn log_entry(line: &str) -> Option<(&str, Option<&str>)> {
    static ENTRY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3}\s\[(info|trace|debug|error|warning)\]\s(?:\[(.*?)\])?")
            .expect("valid regex")
    });
    let found = ENTRY.captures(line)?;
    Some((found.get(1)?.as_str(), found.get(2).map(|c| c.as_str()).filter(|c| !c.is_empty())))
}

/// The filter box's syntax: comma separated patterns, `!` to exclude, commas inside quotes kept.
pub(crate) struct OutputFilter {
    include: Vec<Regex>,
    exclude: Vec<Regex>,
}

impl OutputFilter {
    pub(crate) fn parse(text: &str) -> Self {
        let mut quoted = false;
        let parts = text.split(|c| {
            quoted ^= c == '"';
            c == ',' && !quoted
        });
        let pattern = |p: &str| RegexBuilder::new(&regex::escape(p)).case_insensitive(true).build().ok();
        let (mut include, mut exclude) = (Vec::new(), Vec::new());
        for part in parts.map(str::trim).filter(|p| !p.is_empty()) {
            match part.strip_prefix('!').map(str::trim) {
                Some("") => {}
                Some(negated) => exclude.extend(pattern(negated)),
                None => include.extend(pattern(part)),
            }
        }
        Self { include, exclude }
    }

    /// Indices of the lines to show. `hidden` holds level names and `[category]`s; a log entry is
    /// kept or hidden with all of its lines.
    pub(crate) fn keep(&self, hidden: &[String], lines: &[String]) -> Vec<usize> {
        let mut kept = Vec::with_capacity(lines.len());
        let mut start = 0;
        while start < lines.len() {
            let entry = log_entry(&lines[start]);
            let mut end = start + 1;
            while entry.is_some() && end < lines.len() && log_entry(&lines[end]).is_none() {
                end += 1;
            }
            let block = &lines[start..end];
            let any = |patterns: &[Regex]| patterns.iter().any(|p| block.iter().any(|l| p.is_match(l)));
            let hides = entry.is_some_and(|(level, category)| {
                hidden.iter().any(|h| h == level || category.is_some_and(|c| h.strip_prefix('[').and_then(|h| h.strip_suffix(']')) == Some(c)))
            });
            if !hides && !any(&self.exclude) && (self.include.is_empty() || any(&self.include)) {
                kept.extend(start..end);
            }
            start = end;
        }
        kept
    }

    /// The byte ranges of `line` to highlight, in order and without overlap.
    fn highlights(&self, line: &str) -> Vec<Range<usize>> {
        let mut found: Vec<Range<usize>> = self.include.iter().flat_map(|p| p.find_iter(line).map(|m| m.range())).collect();
        found.sort_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(found.len());
        for range in found {
            match merged.last_mut() {
                Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => merged.push(range),
            }
        }
        merged
    }
}

pub(crate) struct OutputView {
    pub(crate) filter: Entity<TextInput>,
    pub(crate) picker: Entity<SelectBox>,
    /// The channel behind each picker option; `None` for a separator.
    picker_ids: Vec<Option<ChannelId>>,
    list: ListState,
    /// What was last shown `(rev, id/filter/hidden, word_wrap)`, to reset the list and reveal the last line when it changes.
    shown: (u64, String, bool),
    pub(crate) scroll_lock: bool,
    /// Level names and `[category]`s switched off in More Filters.
    hidden: HashSet<String>,
    /// The channel the extension host was last told is visible, and `registrations` then: a new
    /// host has to be told again.
    visible: Option<(ChannelId, u64)>,
    _poll: Option<Task<()>>,
}

impl OutputView {
    pub(crate) fn new(cx: &mut Context<Workbench>) -> Self {
        let (saved_filter, hidden) = load_filter_state(cx);
        let filter = cx.new(|cx| {
            let mut input = TextInput::new(FILTER_PLACEHOLDER, cx).sized(24.0, 24.0);
            if !saved_filter.is_empty() {
                input.set_text(&saved_filter, cx);
            }
            input
        });
        cx.subscribe(&filter, |wb: &mut Workbench, _, _: &TextInputEvent, cx| {
            wb.save_output_filter_state(cx);
            cx.notify();
        })
        .detach();
        let picker = cx.new(|cx| SelectBox::new(Vec::new(), 0, cx));
        cx.subscribe(&picker, |wb: &mut Workbench, _, ev: &SelectBoxEvent, cx| {
            let SelectBoxEvent::Changed(index) = *ev;
            if let Some(Some(id)) = wb.output.picker_ids.get(index).cloned() {
                wb.show_output_channel(&id, cx);
            }
        })
        .detach();
        Self {
            filter,
            picker,
            picker_ids: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(200.0)),
            shown: (0, String::new(), true),
            scroll_lock: false,
            hidden,
            visible: None,
            _poll: None,
        }
    }
}

const LEVEL_STATE_KEYS: [(&str, &str); 5] = [
    ("trace", "showTrace"),
    ("debug", "showDebug"),
    ("info", "showInfo"),
    ("warning", "showWarning"),
    ("error", "showError"),
];

fn load_filter_state(cx: &App) -> (String, HashSet<String>) {
    let raw = cx
        .try_global::<ExtHostGlobal>()
        .and_then(|g| g.0.read(cx).storage().initialize(false, FILTER_MEMENTO_KEY))
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or(Value::Null);
    let filter = raw["filter"].as_str().unwrap_or_default().to_owned();
    let mut hidden = HashSet::new();
    for (level, key) in LEVEL_STATE_KEYS {
        if raw[key].as_bool() == Some(false) {
            hidden.insert(level.to_owned());
        }
    }
    if let Some(cats) = raw["categories"].as_str() {
        for cat in cats.split(',').filter(|s| !s.is_empty()) {
            let name = cat.rsplit_once(':').map_or(cat, |(_, n)| n);
            hidden.insert(format!("[{name}]"));
        }
    }
    (filter, hidden)
}

fn channels(cx: &App) -> Option<Entity<OutputChannels>> {
    cx.try_global::<OutputChannelsGlobal>().map(|g| g.0.clone())
}

pub(crate) fn sync_lsp_output_channels(cx: &mut App) {
    let lsp_lines = cx.try_global::<LanguageServersGlobal>().map(|g| g.0.read(cx).output_lines().to_vec());
    if let (Some(lines), Some(oc)) = (lsp_lines, channels(cx)) {
        oc.update(cx, |channels, _| channels.sync_lsp(&lines));
    }
}

/// Id and label of each channel, `None` between groups.
fn grouped(cx: &App) -> Vec<Option<(ChannelId, String)>> {
    let Some(channels) = channels(cx) else { return Vec::new() };
    let channels = channels.read(cx);
    let mut out = Vec::new();
    let mut last = None;
    for (id, label) in channels.channels() {
        let group = channels.group(&id);
        if last.is_some() && last != group {
            out.push(None);
        }
        last = group;
        out.push(Some((id, label)));
    }
    out
}

fn active_id(cx: &App) -> Option<ChannelId> {
    channels(cx).map(|c| c.read(cx).active_id().to_owned())
}

/// The log level's menu (`output.contribution.ts` `registerConfigureActiveOutputLogLevelAction`);
/// `None` unless the active channel has one logger.
pub(crate) fn log_level_entries(cx: &App) -> Option<Vec<MenuEntry>> {
    let channels = channels(cx)?;
    let channels = channels.read(cx);
    let logger = channels.logger_of(channels.active_id())?;
    let (path, level, extension) = (logger.path.clone(), logger.level, logger.extension_id.clone().unwrap_or_default());
    let mut entries: Vec<MenuEntry> = LEVELS
        .iter()
        .map(|&(value, _, label)| (value, label))
        .chain([(0, "Off")])
        .map(|(value, label)| {
            let path = path.clone();
            MenuEntry::Toggle {
                label: label.into(),
                keys: None,
                checked: value == level,
                enabled: true,
                run: Rc::new(move |_, _, cx| {
                    set_log_level(&path, value, cx);
                    cx.notify();
                }),
            }
        })
        .collect();
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::Action {
        label: "Set As Default".into(),
        keys: None,
        enabled: level != default_log_level(&extension).unwrap_or(crate::exthost::output::LOG_LEVEL_INFO),
        run: Rc::new(move |_, _, _| set_default_log_level(&extension, level)),
    });
    Some(entries)
}

pub(crate) fn set_log_level(path: &Path, level: u64, cx: &mut App) {
    if let Some(channels) = channels(cx) {
        channels.update(cx, |c, _| c.set_level(path, level));
    }
    if let Some(host) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
        let args = vec![json!(level), file_uri(path)];
        host.read(cx).call_detached("ExtHostLogLevelServiceShape", "$setLogLevel", args, cx);
    }
}

fn levels_path() -> PathBuf {
    crate::exthost::data_dir().join("log-levels.json")
}

fn read_default_levels() -> serde_json::Map<String, Value> {
    std::fs::read_to_string(levels_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// The level "Set As Default" stored for an extension (`""` for the workbench's own logs).
pub(crate) fn default_log_level(extension: &str) -> Option<u64> {
    read_default_levels().get(extension)?.as_u64()
}

fn set_default_log_level(extension: &str, level: u64) {
    let mut levels = read_default_levels();
    levels.insert(extension.to_owned(), json!(level));
    let path = levels_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, Value::Object(levels).to_string()) {
        eprintln!("failed to save the default log level: {e}");
    }
}

impl Workbench {
    pub(crate) fn show_output_channel(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(channels) = channels(cx) {
            channels.update(cx, |c, cx| {
                c.set_active(id);
                cx.notify();
            });
        }
        cx.notify();
    }

    /// Tells the extension host which channel is on screen and tails its files while it is.
    pub(crate) fn sync_output_view(&mut self, cx: &mut Context<Self>) {
        let shown = self.layout.panel_visible && self.panel_tab == 1;
        let registrations = channels(cx).map_or(0, |c| c.read(cx).registrations());
        let now = if shown { active_id(cx).map(|id| (id, registrations)) } else { None };
        if now == self.output.visible {
            return;
        }
        self.output.visible = now.clone();
        let visible = now.map(|(id, _)| id);
        notify_visible_channel(visible.as_deref(), cx);
        self.output._poll = visible.map(|id| {
            cx.spawn(async move |this, cx| {
                loop {
                    let alive = this.update(cx, |_, cx| {
                        if let Some(channels) = channels(cx) {
                            channels.update(cx, |c, cx| {
                                if c.poll(&id) {
                                    cx.notify();
                                }
                            });
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                    cx.background_executor().timer(POLL).await;
                }
            })
        });
    }

    /// The picker's options follow the channels.
    pub(crate) fn sync_output_picker(&mut self, window: &Window, cx: &mut Context<Self>) {
        sync_lsp_output_channels(cx);
        if let Some(oc) = channels(cx) {
            let ctx = self.context_keys(window, cx);
            oc.update(cx, |c, _| {
                c.sync_when(&ctx);
            });
        }
        let active = active_id(cx);
        let entries = grouped(cx);
        let options = entries
            .iter()
            .map(|e| match e {
                Some((_, label)) => SelectOption { label: label.clone(), ..Default::default() },
                None => SelectOption { separator: true, ..Default::default() },
            })
            .collect();
        self.output.picker_ids = entries.into_iter().map(|e| e.map(|(id, _)| id)).collect();
        let selected = self.output.picker_ids.iter().position(|id| *id == active).unwrap_or(0);
        self.output.picker.update(cx, |p, cx| p.set_options(options, selected, cx));
    }

    /// The overflow menu's "Switch Output" submenu.
    pub(crate) fn switch_output_entries(&self, cx: &App) -> Vec<MenuEntry> {
        let active = active_id(cx);
        grouped(cx)
            .into_iter()
            .map(|entry| match entry {
                Some((id, label)) => MenuEntry::Toggle {
                    label,
                    keys: None,
                    checked: active.as_deref() == Some(id.as_str()),
                    enabled: true,
                    run: Rc::new(move |wb, _, cx| wb.show_output_channel(&id, cx)),
                },
                None => MenuEntry::Separator,
            })
            .collect()
    }

    /// The view's secondary actions: the navigation items hidden by default, then export and add.
    pub(crate) fn output_menu_entries(&self) -> Vec<MenuEntry> {
        let entry = |label: &str, command: &'static str| MenuEntry::Action {
            label: label.into(),
            keys: None,
            enabled: true,
            run: Rc::new(move |wb, window, cx| {
                wb.run_command(command, window, cx);
            }),
        };
        vec![
            entry("Open Output in Editor", "workbench.action.openActiveLogOutputFile"),
            entry("Open Output in New Window", "workbench.action.openActiveLogOutputFileInNewWindow"),
            MenuEntry::Separator,
            entry("Save Output As...", "workbench.action.saveActiveLogOutputAs"),
            entry("Export Logs...", "workbench.action.exportLogs"),
            MenuEntry::Separator,
            entry("Add Compound Log...", "workbench.action.output.addCompoundLog"),
            entry("Import Log...", "workbench.action.importLog"),
        ]
    }

    pub(crate) fn clear_output(&mut self, cx: &mut Context<Self>) {
        if let Some(channels) = channels(cx) {
            channels.update(cx, |c, cx| {
                let id = c.active_id().to_owned();
                c.clear(&id);
                cx.notify();
            });
        }
        cx.notify();
    }

    pub(crate) fn toggle_output_scroll_lock(&mut self, cx: &mut Context<Self>) {
        self.output.scroll_lock = !self.output.scroll_lock;
        self.output.shown = (0, String::new(), !self.output.shown.2);
        cx.notify();
    }

    pub(crate) fn toggle_output_filter_hidden(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.output.hidden.remove(&key) {
            self.output.hidden.insert(key);
        }
        self.output.shown = (0, String::new(), !self.output.shown.2);
        self.save_output_filter_state(cx);
        cx.notify();
    }

    fn save_output_filter_state(&self, cx: &mut App) {
        let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) else { return };
        let filter = self.output.filter.read(cx).text();
        let active = active_id(cx).unwrap_or_default();
        let mut categories: Vec<String> = self
            .output
            .hidden
            .iter()
            .filter_map(|k| k.strip_prefix('[').and_then(|k| k.strip_suffix(']')))
            .map(|cat| format!("{active}:{cat}"))
            .collect();
        categories.sort();
        let categories_str = if categories.is_empty() {
            String::new()
        } else {
            format!(",{},", categories.join(","))
        };
        let mut obj = eh
            .read(cx)
            .storage()
            .initialize(false, FILTER_MEMENTO_KEY)
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        obj.insert("filter".into(), json!(filter));
        for (level, key) in LEVEL_STATE_KEYS {
            obj.insert(key.into(), json!(!self.output.hidden.contains(level)));
        }
        obj.insert("categories".into(), json!(categories_str));
        eh.update(cx, |svc, _| {
            svc.storage_mut().set_value(false, FILTER_MEMENTO_KEY.to_owned(), Value::Object(obj));
            svc.flush_storage();
        });
    }

    fn output_user_settings(&self) -> Value {
        #[cfg(test)]
        if let Some(dir) = &self.user_dir_override {
            return std::fs::read_to_string(dir.join("settings.json"))
                .ok()
                .map(|t| crate::settings::parse_settings_json(&t))
                .unwrap_or_else(|| json!({}));
        }
        crate::settings::load_user_settings_json()
    }

    /// Code-OSS `outputView.ts:258, 279-287`: output editors wrap by default unless
    /// `"[Log]"["editor.wordWrap"] == "off"`.
    fn output_word_wrap(&self) -> bool {
        let settings = self.output_user_settings();
        settings["[Log]"]["editor.wordWrap"].as_str() != Some("off")
    }

    /// The whole text of the active channel, after reading what its files gained.
    fn output_text(&self, id: &str, cx: &mut App) -> String {
        channels(cx).map_or_else(String::new, |channels| {
            channels.update(cx, |c, _| {
                c.poll(id);
                c.lines(id).iter().map(|l| format!("{l}\n")).collect()
            })
        })
    }

    pub(crate) fn open_output_in_editor(&mut self, new_window: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channels) = channels(cx) else { return };
        let (id, label, is_log) = {
            let c = channels.read(cx);
            let id = c.active_id().to_owned();
            (id.clone(), c.active_name().to_owned(), c.is_log(&id))
        };
        if new_window {
            self.open_auxiliary_window("Output", window, cx, move |wb, window, cx| {
                wb.open_output_channel_editor(id, label, is_log, window, cx);
            });
        } else {
            self.open_output_channel_editor(id, label, is_log, window, cx);
        }
    }

    fn save_output(&mut self, name: String, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
        let dir = self.folder.clone().or_else(|| home.map(PathBuf::from)).unwrap_or_default();
        let picked = cx.prompt_for_new_path(&dir, Some(&format!("{name}.log")));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else { return };
            if let Err(e) = std::fs::write(&path, text) {
                let _ = this.update_in(cx, |wb, window, cx| {
                    let message = format!("Unable to save output: {e}");
                    wb.notify(crate::notifications::Severity::Error, message, vec![], window, cx);
                });
            }
        })
        .detach();
    }

    pub(crate) fn save_active_output_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channels) = channels(cx) else { return };
        let (id, name) = {
            let c = channels.read(cx);
            (c.active_id().to_owned(), c.active_name().to_owned())
        };
        let text = self.output_text(&id, cx);
        self.save_output(name, text, window, cx);
    }

    /// Log channels as `(id, label, extension's)`, by label, the workbench's first.
    fn log_channels(&self, user: bool, cx: &App) -> Vec<(ChannelId, String, bool)> {
        let Some(channels) = channels(cx) else { return Vec::new() };
        let c = channels.read(cx);
        let mut logs: Vec<(ChannelGroup, ChannelId, String)> = c
            .channels()
            .into_iter()
            .filter(|(id, _)| c.is_log(id))
            .filter_map(|(id, label)| Some((c.group(&id)?, id, label)))
            .filter(|(group, ..)| user || *group != ChannelGroup::User)
            .collect();
        logs.sort_by_cached_key(|(group, _, label)| {
            let rank = match group {
                ChannelGroup::Core => 0,
                ChannelGroup::Extension => 1,
                ChannelGroup::User => 2,
            };
            (rank, label.to_lowercase())
        });
        logs.into_iter().map(|(group, id, label)| (id, label, group == ChannelGroup::Extension)).collect()
    }

    pub(crate) fn add_compound_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let logs = self.log_channels(false, cx);
        self.pick_channels(logs, ChannelPick::Compound, window, cx);
    }

    pub(crate) fn export_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let logs = self.log_channels(true, cx);
        self.pick_channels(logs, ChannelPick::Export, window, cx);
    }

    /// Adds (or finds) the channel merging `ids` by timestamp.
    fn compound_of(&mut self, ids: &[ChannelId], cx: &mut Context<Self>) -> Option<ChannelId> {
        let channels = channels(cx)?;
        Some(channels.update(cx, |c, cx| {
            let mut picked: Vec<(String, ChannelId)> = c.channels().into_iter().filter(|(id, _)| ids.contains(id)).map(|(id, l)| (l, id)).collect();
            picked.sort();
            let label = picked.iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>().join(", ");
            let files = picked
                .iter()
                .flat_map(|(label, id)| c.files(id).iter().map(move |f| FileSource::new(f.path.clone(), if f.name.is_empty() { label.clone() } else { f.name.clone() })))
                .collect();
            let existing = c.channels().into_iter().find(|(id, l)| *l == label && c.group(id) == Some(ChannelGroup::User));
            cx.notify();
            existing.map_or_else(|| c.add_user_channel(&label, files, true), |(id, _)| id)
        }))
    }

    pub(crate) fn accept_channel_pick(&mut self, pick: ChannelPick, ids: Vec<ChannelId>, window: &mut Window, cx: &mut Context<Self>) {
        match (pick, ids.as_slice()) {
            (_, []) => {}
            (ChannelPick::Compound, _) => {
                if let Some(id) = self.compound_of(&ids, cx) {
                    self.show_output_channel(&id, cx);
                }
            }
            (ChannelPick::Export, [id]) => {
                let name = channels(cx).and_then(|c| c.read(cx).channels().into_iter().find(|(i, _)| i == id)).map_or_else(|| "output".into(), |c| c.1);
                let text = self.output_text(id, cx);
                self.save_output(name, text, window, cx);
            }
            (ChannelPick::Export, _) => {
                // Code-OSS merges them in a compound channel it removes again.
                let Some(id) = self.compound_of(&ids, cx) else { return };
                let text = self.output_text(&id, cx);
                if let Some(channels) = channels(cx) {
                    channels.update(cx, |c, _| c.remove(&id));
                }
                self.save_output("output".into(), text, window, cx);
            }
        }
    }

    pub(crate) fn import_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Import Log File".into()) };
        let picked = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update(cx, |wb, cx| wb.add_imported_log(&paths, cx));
        })
        .detach();
    }

    fn add_imported_log(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let (Some(channels), Some(first)) = (channels(cx), paths.first()) else { return };
        let name = first.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let files = paths
            .iter()
            .map(|p| {
                let stem = p.file_name().unwrap_or_default().to_string_lossy();
                FileSource::new(p.clone(), stem.split('.').next().unwrap_or_default())
            })
            .collect();
        let id = channels.update(cx, |c, _| c.add_user_channel(&name, files, true));
        self.show_output_channel(&id, cx);
    }

    pub(crate) fn render_output_filter(&mut self, width: Option<f32>, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let entries = !self.more_filter_entries(cx).is_empty();
        let checked = !self.output.hidden.is_empty();
        let fg = color_or(cx, &["icon.foreground", "foreground"]);
        let checked_bg = color(cx, "inputOption.activeBackground");
        let hover = color(cx, "toolbar.hoverBackground");
        div()
            .debug_selector(|| "output-filter".into())
            .relative()
            .flex_none()
            .map(|d| match width {
                // `views.css:343`: in the panel title even a focused (`.grow`) filter stays within max-width 200px.
                Some(w) => d.w(px(w)),
                None => d.w_full(),
            })
            .on_key_down(cx.listener(|wb, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && !wb.output.filter.read(cx).text().is_empty() {
                    wb.output.filter.update(cx, |f, cx| f.set_text("", cx));
                    wb.save_output_filter_state(cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(self.output.filter.clone())
            .when(entries, |d| {
                d.child(
                    div()
                        .id("output-more-filters")
                        .debug_selector(|| "output-more-filters".into())
                        .absolute()
                        .right(px(2.0 * s))
                        .top(px(2.0 * s))
                        .size(px(20.0 * s))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.0 * s))
                        .cursor_pointer()
                        .when(checked, |d| d.bg(checked_bg))
                        .hover(move |d| d.bg(hover))
                        .tooltip(tooltip("More Filters..."))
                        .child(icon("filter", 16. * s, fg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|wb, ev: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let entries = wb.more_filter_entries(cx);
                                wb.show_context_menu(ContextMenu { at: ev.position, entries, above: false, open_submenu: None, anchor: None }, cx);
                            }),
                        ),
                )
            })
            .into_any_element()
    }

    /// The categories of the active channel, then the level toggles of a log channel.
    fn more_filter_entries(&self, cx: &App) -> Vec<MenuEntry> {
        let Some(channels) = channels(cx) else { return Vec::new() };
        let c = channels.read(cx);
        let id = c.active_id();
        let toggle = |label: &str, key: String| MenuEntry::Toggle {
            label: label.into(),
            keys: None,
            checked: !self.output.hidden.contains(&key),
            enabled: true,
            run: Rc::new(move |wb, _, cx| {
                wb.toggle_output_filter_hidden(key.clone(), cx);
            }),
        };
        let mut categories: Vec<&str> = Vec::new();
        for category in c.lines(id).iter().filter_map(|l| log_entry(l)?.1) {
            if !categories.contains(&category) {
                categories.push(category);
            }
        }
        let mut entries: Vec<MenuEntry> = categories.iter().map(|name| toggle(name, format!("[{name}]"))).collect();
        if c.is_log(id) {
            if !entries.is_empty() {
                entries.push(MenuEntry::Separator);
            }
            entries.extend(LEVELS.iter().map(|&(_, key, label)| toggle(label, key.to_owned())));
        }
        entries
    }

    /// `filter_in_body`: a narrow panel shows the filter over the text instead of in the title.
    pub(crate) fn render_output_tab(&mut self, filter_in_body: bool, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let font = cx.try_global::<EditorFont>().cloned().unwrap_or_default();
        sync_lsp_output_channels(cx);
        let text = self.output.filter.read(cx).text();
        let filter = Rc::new(OutputFilter::parse(&text));
        let mut hidden: Vec<String> = self.output.hidden.iter().cloned().collect();
        hidden.sort();
        let wrap = self.output_word_wrap();
        // shortcut: filters every line each frame; cache by revision if long logs stutter.
        let (rows, rev, id) = channels(cx).map_or_else(Default::default, |channels| {
            let c = channels.read(cx);
            let id = c.active_id().to_owned();
            (Rc::new(filter.keep(&hidden, c.lines(&id))), c.rev(), id)
        });
        let count = rows.len();
        let shown = (rev, format!("{id}\n{text}\n{}", hidden.join(",")), wrap);
        if shown != self.output.shown {
            self.output.list.reset(count);
            if count > 0 && !self.output.scroll_lock {
                self.output.list.scroll_to_reveal_item(count - 1);
            }
            self.output.shown = shown;
        }
        let list_state = self.output.list.clone();
        let wb = cx.entity();
        let match_bg = color_or(cx, &["editor.findMatchHighlightBackground", "editor.findMatchBackground"]);
        let filter_row = filter_in_body.then(|| {
            div().flex_none().px(px(20.0 * s)).py(px(10.0 * s)).child(self.render_output_filter(None, cx))
        });
        div()
            .debug_selector(|| "panel-output".into())
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .children(filter_row)
            .child(
                list(list_state, move |row, _window, cx| {
                    let Some(channels) = channels(cx) else {
                        return div().into_any_element();
                    };
                    let lines = channels.read(cx).lines(&id);
                    let Some(line) = rows.get(row).and_then(|&i| lines.get(i)) else {
                        return div().into_any_element();
                    };
                    let highlights = filter.highlights(line).into_iter().map(|r| {
                        (r, HighlightStyle { background_color: Some(match_bg), ..Default::default() })
                    });
                    let wb = wb.clone();
                    let row_el = div()
                        .id(("output-line", row))
                        .debug_selector(move || format!("output-line-{row}"))
                        .px(px(12. * s))
                        .font(font.font.clone())
                        .text_size(px(font.size))
                        .line_height(px(font.line_height))
                        .map(|d| {
                            if wrap {
                                d.w_full().min_w_0().min_h(px(font.line_height))
                            } else {
                                d.h(px(font.line_height)).flex().items_center().whitespace_nowrap()
                            }
                        })
                        .child(StyledText::new(line.clone()).with_highlights(highlights))
                        // Smart scroll: leaving the last line locks, returning unlocks.
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            wb.update(cx, |wb, cx| {
                                let settings = wb.output_user_settings();
                                if settings["output.smartScroll.enabled"].as_bool() != Some(false) {
                                    wb.output.scroll_lock = row + 1 != count;
                                    cx.notify();
                                }
                            });
                        });
                    row_el.into_any_element()
                })
                .flex_1()
                .min_h_0()
                .w_full(),
            )
            .into_any_element()
    }
}

/// What the channel multi-pick is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelPick {
    Compound,
    Export,
}

#[cfg(test)]
mod tests {
    use super::OutputFilter;
    use crate::app::Workbench;
    use crate::colors::ThemeGlobal;
    use edoctsur_theme::Theme;
    use crate::context_menu::MenuEntry;
    use crate::exthost::{ChannelSource, OutputChannels, OutputChannelsGlobal};
    use crate::scale::UiScale;
    use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};

    fn open(cx: &mut TestAppContext) -> (Entity<Workbench>, Entity<OutputChannels>, &mut VisualTestContext) {
        let oc = cx.new(|_| OutputChannels::new());
        cx.update(|cx| {
            let theme = crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json");
            cx.set_global(ThemeGlobal(Theme::load(&theme, "vs-dark").unwrap()));
            cx.set_global(UiScale(1.0));
            cx.set_global(OutputChannelsGlobal(oc.clone()));
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        wb.update(vcx, |wb, cx| {
            wb.layout.panel_visible = true;
            wb.panel_tab = 1;
            cx.notify();
        });
        vcx.run_until_parked();
        (wb, oc, vcx)
    }

    fn click(vcx: &mut VisualTestContext, selector: &'static str) {
        let at = vcx.debug_bounds(selector).unwrap_or_else(|| panic!("no {selector}")).center();
        vcx.simulate_click(at, Modifiers::default());
        vcx.run_until_parked();
    }

    #[test]
    fn output_filter_syntax() {
        let lines: Vec<String> = [
            "2026-01-02 03:04:05.006 [info] Alpha one",
            "  at beta frame",
            "2026-01-02 03:04:05.007 [error] gamma, two",
            "2026-01-02 03:04:05.008 [debug] delta",
        ]
        .map(String::from)
        .to_vec();
        let keep = |text: &str, hidden: &[&str]| OutputFilter::parse(text).keep(&hidden.iter().map(|h| h.to_string()).collect::<Vec<_>>(), &lines);
        assert_eq!(keep("", &[]), [0, 1, 2, 3]);
        // Whole log entries: a continuation line goes with its first line.
        assert_eq!(keep("BETA", &[]), [0, 1]);
        assert_eq!(keep("alpha, delta", &[]), [0, 1, 3]);
        assert_eq!(keep("!alpha", &[]), [2, 3]);
        assert_eq!(keep("2026,!delta,!gamma", &[]), [0, 1]);
        assert_eq!(keep("", &["info", "debug"]), [2]);
        // A comma inside quotes does not split.
        assert_eq!(keep("\"a,b\"", &[]), [] as [usize; 0]);
    }

    #[gpui::test]
    fn toolbar_and_channel_picker(cx: &mut TestAppContext) {
        let (_wb, oc, vcx) = open(cx);
        oc.update(vcx, |c, cx| {
            c.append("Extension Host", "host line\n");
            c.add("Zed Channel", ChannelSource::Memory);
            cx.notify();
        });
        vcx.run_until_parked();
        for selector in ["output-filter", "select-box", "panel-action:Clear Output", "panel-action:Turn Auto Scrolling Off", "panel-action:More Actions...", "output-line-0"] {
            assert!(vcx.debug_bounds(selector).is_some(), "{selector}");
        }
        // Code-OSS caps the toolbar's select box at 170px; a wider one pushes actions off the panel.
        let picker = vcx.debug_bounds("panel-action:output-channel").expect("picker");
        assert!(picker.size.width <= gpui::px(170.0), "{picker:?}");

        click(vcx, "panel-action:Turn Auto Scrolling Off");
        assert!(vcx.debug_bounds("panel-action:Turn Auto Scrolling On").is_some());

        click(vcx, "panel-action:Clear Output");
        assert!(oc.read_with(vcx, |c, _| c.lines("Extension Host").is_empty()));
        assert!(vcx.debug_bounds("output-line-0").is_none());

        click(vcx, "select-box");
        assert!(vcx.debug_bounds("select-dropdown").is_some());
        click(vcx, "select-option-1");
        assert_eq!(oc.read_with(vcx, |c, _| c.active_id().to_owned()), "Zed Channel");
    }

    #[gpui::test]
    fn the_filter_shrinks_before_the_output_tab_leaves(cx: &mut TestAppContext) {
        let (_wb, _oc, vcx) = open(cx);
        // Panel widths just above the 600px header-filter threshold, as in a 1200px window.
        for w in [1000.0, 1040.0, 1080.0, 1120.0] {
            vcx.simulate_resize(gpui::size(gpui::px(w), gpui::px(700.0)));
            vcx.run_until_parked();
            let filter = vcx.debug_bounds("output-filter").map(|b| b.size.width);
            assert!(vcx.debug_bounds("panel-tab:Output").is_some(), "{w}px: Output tab dropped, filter {filter:?}");
        }
    }

    #[gpui::test]
    fn narrow_panel_overflows_into_switch_output(cx: &mut TestAppContext) {
        let (wb, oc, vcx) = open(cx);
        oc.update(vcx, |c, cx| {
            c.add("Zed Channel", ChannelSource::Memory);
            c.set_active("Zed Channel");
            cx.notify();
        });
        vcx.simulate_resize(gpui::size(gpui::px(520.0), gpui::px(700.0)));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("panel-action:output-channel").is_none(), "the picker still fits");

        click(vcx, "panel-action:More Actions...");
        wb.read_with(vcx, |wb, _| {
            let entries = &wb.context_menu.as_ref().expect("menu").entries;
            let switch = entries
                .iter()
                .find_map(|e| match e {
                    MenuEntry::Submenu { label, entries } if label == "Switch Output" => Some(entries),
                    _ => None,
                })
                .expect("Switch Output submenu");
            let toggles: Vec<(&str, bool)> = switch
                .iter()
                .filter_map(|e| match e {
                    MenuEntry::Toggle { label, checked, .. } => Some((label.as_ref(), *checked)),
                    _ => None,
                })
                .collect();
            assert!(toggles.contains(&("Zed Channel", true)) && toggles.contains(&("Extension Host", false)), "{toggles:?}");
        });
    }

    #[gpui::test]
    fn open_output_in_editor_is_live_and_read_only(cx: &mut TestAppContext) {
        let (wb, oc, vcx) = open(cx);
        oc.update(vcx, |c, cx| {
            c.append("Extension Host", "first");
            cx.notify();
        });
        vcx.run_until_parked();

        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.action.openActiveLogOutputFile", window, cx);
        });
        vcx.run_until_parked();

        let view = wb.read_with(vcx, |wb, _| {
            let tab = wb.area.model.tabs().last().expect("editor tab");
            assert_eq!(tab.title, "Extension Host - Output");
            assert!(!tab.dirty);
            wb.area.active_view().expect("active editor").clone()
        });
        let text = |vcx: &mut VisualTestContext| {
            view.read_with(vcx, |v, _| String::from_utf8(v.state.buffer.to_bytes()).unwrap())
        };
        assert_eq!(text(vcx), "first\n");

        // Read-only: typing and deleting do not change text or dirty state.
        view.update(vcx, |v, cx| {
            v.run(edoctsur_editor::Command::Type("hack".into()), cx);
            v.run(edoctsur_editor::Command::DeleteLeft, cx);
        });
        vcx.run_until_parked();
        assert_eq!(text(vcx), "first\n");
        wb.update(vcx, |wb, cx| wb.sync_dirty(cx));
        assert!(!wb.read_with(vcx, |wb, _| wb.area.model.tabs().last().unwrap().dirty));

        // Live: new lines and clear flow into the editor.
        oc.update(vcx, |c, cx| {
            c.append("Extension Host", "second");
            cx.notify();
        });
        vcx.run_until_parked();
        assert_eq!(text(vcx), "first\nsecond\n");

        oc.update(vcx, |c, cx| {
            c.clear("Extension Host");
            cx.notify();
        });
        vcx.run_until_parked();
        assert_eq!(text(vcx), "");

        // Open Output in New Window opens an auxiliary window with a live, read-only editor.
        let before = vcx.windows().len();
        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.action.openActiveLogOutputFileInNewWindow", window, cx);
        });
        vcx.run_until_parked();
        assert_eq!(vcx.windows().len(), before + 1);
        let aux_win = *vcx.windows().last().unwrap();
        let aux_wb = aux_win.downcast::<Workbench>().unwrap();
        let aux_view = aux_wb
            .read_with(vcx, |wb, _| {
                assert!(wb.auxiliary);
                let tab = wb.area.model.tabs().last().expect("aux tab");
                assert_eq!(tab.title, "Extension Host - Output");
                wb.area.active_view().expect("aux editor").clone()
            })
            .unwrap();
        oc.update(vcx, |c, cx| {
            c.append("Extension Host", "in-aux");
            cx.notify();
        });
        vcx.run_until_parked();
        aux_view.update(vcx, |v, cx| {
            v.run(edoctsur_editor::Command::Type("nope".into()), cx);
        });
        assert_eq!(
            aux_view.read_with(vcx, |v, _| String::from_utf8(v.state.buffer.to_bytes()).unwrap()),
            "in-aux\n"
        );
    }

    #[gpui::test]
    fn output_filter_and_levels_persist_in_workspace_storage(cx: &mut TestAppContext) {
        let data = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let oc = cx.new(|_| OutputChannels::new());
        let eh = cx.new(|_| crate::exthost::ExtHostService::new().with_data_dir(data.path().to_path_buf()));
        cx.update(|cx| {
            let theme = crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json");
            cx.set_global(ThemeGlobal(Theme::load(&theme, "vs-dark").unwrap()));
            cx.set_global(UiScale(1.0));
            cx.set_global(OutputChannelsGlobal(oc.clone()));
            cx.set_global(crate::exthost::ExtHostGlobal(eh.clone()));
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(Some(folder.path().to_path_buf()), window, cx));
        wb.update(vcx, |wb, cx| {
            wb.layout.panel_visible = true;
            wb.panel_tab = 1;
            wb.output.filter.update(cx, |f, cx| f.set_text("warn", cx));
            wb.toggle_output_filter_hidden("info".into(), cx);
            cx.notify();
        });
        vcx.run_until_parked();

        // Stored under Code-OSS's workspace memento key.
        let ws_state = data
            .path()
            .join("workspaceStorage")
            .join(crate::exthost::workspace_id(folder.path()))
            .join("state.json");
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&ws_state).expect("state.json")).unwrap();
        let memento = &saved["memento/workbench.panel.markers"];
        assert_eq!(memento["filter"], "warn");
        assert_eq!(memento["showInfo"], false);
        assert_eq!(memento["showError"], true);

        // Restored in a fresh workbench for the same workspace.
        let (wb2, vcx2) = cx.add_window_view(|window, cx| Workbench::new(Some(folder.path().to_path_buf()), window, cx));
        vcx2.run_until_parked();
        wb2.read_with(vcx2, |wb, cx| {
            assert_eq!(wb.output.filter.read(cx).text(), "warn");
            assert!(wb.output.hidden.contains("info"));
            assert!(!wb.output.hidden.contains("error"));
        });
    }

    #[gpui::test]
    fn output_rows_wrap_by_default_and_respect_log_word_wrap_setting(cx: &mut TestAppContext) {
        let (wb, oc, vcx) = open(cx);
        let user_dir = tempfile::tempdir().unwrap();
        wb.update(vcx, |wb, _| wb.user_dir_override = Some(user_dir.path().to_path_buf()));
        vcx.simulate_resize(gpui::size(gpui::px(360.0), gpui::px(700.0)));
        oc.update(vcx, |c, cx| {
            c.append("Extension Host", &"longword ".repeat(40));
            cx.notify();
        });
        vcx.run_until_parked();
        let line_h = crate::editor_view::EditorFont::default().line_height;
        let wrapped = vcx.debug_bounds("output-line-0").expect("wrapped row");
        assert!(f32::from(wrapped.size.height) > line_h + 1.0, "expected wrapped row > {line_h}, got {:?}", wrapped.size.height);

        std::fs::write(user_dir.path().join("settings.json"), r#"{"[Log]": {"editor.wordWrap": "off"}}"#).unwrap();
        wb.update(vcx, |_, cx| cx.notify());
        vcx.run_until_parked();
        let unwrapped = vcx.debug_bounds("output-line-0").expect("unwrapped row");
        assert!((f32::from(unwrapped.size.height) - line_h).abs() <= 1.0, "expected unwrapped row ~{line_h}, got {:?}", unwrapped.size.height);
    }
}
