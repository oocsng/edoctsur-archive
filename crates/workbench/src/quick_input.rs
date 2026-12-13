//! Quick input overlay (`QuickInput`) serving the command palette (`>`), Quick Open (``) and Go to Line (`:`).
use crate::app::{ContributionsGlobal, Workbench};
use crate::colors::{color, color_or};
use crate::commands::{COMMANDS, palette_label};
use crate::controls::checkbox;
use crate::editor_view::EditorView;
use crate::exthost::{ChannelId, ExtHostGlobal};
use crate::exthost::quick_open::{self, ExtPickItem, QuickSession};
use crate::file_icons;
use crate::icons::icon;
use crate::keybinding_rows::effective_keys;
use crate::keymap::{Keymap, key_label};
use crate::layout::LIST_ROW_HEIGHT;
use crate::notifications::Severity;
use crate::output_view::ChannelPick;
use crate::scale::ui_scale;
use crate::settings::SearchSettings;
use crate::text_input::{TextInput, TextInputEvent};
use crate::when::{ContextKeys, Expr};
use edoctsur_exthost::host::{HostHandle, Reply};
use serde_json::{Value, json};
use std::time::Duration;
use edoctsur_editor::{
    col_from_visible, col_len, col_to_byte,
    filters::matches_words_or_substring,
    fuzzy_scorer::{ItemScore, compare_items, prepare_query, score_item},
    visible_col,
};
use edoctsur_search::list_files;
use edoctsur_text::{Position, Range};
use gpui::{
    AnyElement, App, BoxShadow, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, SharedString, Size, StatefulInteractiveElement, Styled, StyledText, Subscription, Task, TextRun, Window, div,
    font, point, prelude::*, px,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

// source: .cache/code-oss/src/vs/platform/quickinput/browser/quickInputController.ts & media/quickInput.css
const QUICK_INPUT_TOP: f32 = 6.0;
const MAX_WIDTH: f32 = 600.0;
const WIDTH_RATIO: f32 = 0.62;
const LIST_HEIGHT_RATIO: f32 = 0.4;
const HEADER_PAD_TOP: f32 = 6.0;
const HEADER_PAD_X: f32 = 6.0;
const HEADER_PAD_BOTTOM: f32 = 4.0;
const LIST_PAD_X: f32 = 6.0;
const LIST_PAD_BOTTOM: f32 = 7.0;
const ROW_PAD_X: f32 = 6.0;
const ROW_RADIUS: f32 = 3.0;
// source: Modern UI --vscode-cornerRadius-xLarge (12px) and --vscode-shadow-xl (0 0 20px)
const CORNER_RADIUS: f32 = 12.0;
const SHADOW_BLUR: f32 = 20.0;
// source: AnythingQuickAccessProvider.MAX_RESULTS
const MAX_FILE_RESULTS: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuickAction {
    Run(&'static str),
    RunContributed(String),
    Open(PathBuf, Option<Position>),
    GotoLine(u32, Option<u32>),
    SetDefaultProfile(edoctsur_terminal::Profile),
    SetDefaultFormatter {
        lang_id: String,
        formatter_id: String,
        then_format: Option<crate::lsp::apply::FormatKind>,
    },
    TerminalSendText(String),
    SetDecorationsEnabled(String),
    RunTask(usize),
    ConfigureTaskTemplate(usize),
    ConfigureOpenTasksJson,
    TerminateTask(u64),
    RestartTask(u64),
    FocusTaskTerminal(u64),
    PickTaskInput(String),
    InstallExtensionVersion { id: String, version: String },
    SetTheme { key: &'static str, value: serde_json::Value },
    ExtPick(u32),
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickItem {
    pub label: String,
    pub label_hits: Vec<(u32, u32)>,
    pub description: Option<String>,
    pub description_hits: Vec<(u32, u32)>,
    pub keybinding: Option<String>,
    pub icon: Option<SharedString>,
    pub action: QuickAction,
    pub separator: Option<SharedString>,
}

pub trait QuickProvider {
    fn items(&mut self, filter: &str, cx: &mut App) -> Vec<QuickItem>;
}

/// Session-only history of recently executed commands, most recent first.
pub struct CommandHistory {
    recent: Vec<String>,
    limit: usize,
}

impl CommandHistory {
    pub fn new(limit: usize) -> Self {
        Self { recent: Vec::new(), limit }
    }

    pub fn record(&mut self, id: impl Into<String>) {
        if self.limit == 0 {
            return;
        }
        let id = id.into();
        self.recent.retain(|x| x != &id);
        self.recent.insert(0, id);
        self.recent.truncate(self.limit);
    }

    pub fn recent(&self) -> &[String] {
        &self.recent
    }
}

struct CommandsProvider {
    recent: Vec<String>,
    ctx: ContextKeys,
}

impl QuickProvider for CommandsProvider {
    fn items(&mut self, filter: &str, cx: &mut App) -> Vec<QuickItem> {
        let query = filter.trim_start();
        let default_km = Keymap::default();
        let keymap = cx.try_global::<Keymap>().unwrap_or(&default_km);
        let mut ctx = self.ctx.clone();
        if let Some(eh) = cx.try_global::<ExtHostGlobal>() {
            ctx.extend(eh.0.read(cx).commands().context());
        }
        let mut recent_items: Vec<(usize, QuickItem)> = Vec::new();
        let mut other_items: Vec<QuickItem> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        for cmd in COMMANDS {
            seen.insert(cmd.id.to_owned());
            let label = palette_label(cmd);
            let label_hits = if query.is_empty() {
                Vec::new()
            } else {
                let Some(hits) = matches_words_or_substring(query, &label) else { continue };
                hits
            };
            let keybinding = effective_keys(keymap, cmd.id).map(|k| key_label(&k));
            let item = QuickItem {
                label,
                label_hits,
                description: None,
                description_hits: Vec::new(),
                keybinding,
                icon: None,
                action: QuickAction::Run(cmd.id),
                separator: None,
            };
            if let Some(pos) = self.recent.iter().position(|id| id == cmd.id) {
                recent_items.push((pos, item));
            } else {
                other_items.push(item);
            }
        }

        if let Some(contribs) = cx.try_global::<ContributionsGlobal>() {
            let palette_menu = contribs.0.menus.get("commandPalette");
            for cmd in &contribs.0.commands {
                if !seen.insert(cmd.command.clone()) {
                    continue;
                }
                if let Some(entries) = palette_menu {
                    let matching: Vec<_> = entries.iter().filter(|m| m.command == cmd.command).collect();
                    if !matching.is_empty() {
                        let visible = matching.iter().any(|m| {
                            m.when
                                .as_deref()
                                .is_none_or(|w| Expr::parse(w).is_ok_and(|e| e.eval(&ctx)))
                        });
                        if !visible {
                            continue;
                        }
                    }
                }
                if let Some(enablement) = cmd.enablement.as_deref()
                    && !Expr::parse(enablement).is_ok_and(|e| e.eval(&ctx))
                {
                    continue;
                }
                let label = match &cmd.category {
                    Some(cat) => format!("{cat}: {}", cmd.title),
                    None => cmd.title.clone(),
                };
                let label_hits = if query.is_empty() {
                    Vec::new()
                } else {
                    let Some(hits) = matches_words_or_substring(query, &label) else { continue };
                    hits
                };
                let keybinding = effective_keys(keymap, &cmd.command).map(|k| key_label(&k));
                let item = QuickItem {
                    label,
                    label_hits,
                    description: None,
                    description_hits: Vec::new(),
                    keybinding,
                    icon: None,
                    action: QuickAction::RunContributed(cmd.command.clone()),
                    separator: None,
                };
                if let Some(pos) = self.recent.iter().position(|id| id == &cmd.command) {
                    recent_items.push((pos, item));
                } else {
                    other_items.push(item);
                }
            }
        }

        recent_items.sort_by_key(|(pos, _)| *pos);
        other_items.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()).then_with(|| a.label.cmp(&b.label)));

        let mut out = Vec::with_capacity(recent_items.len() + other_items.len());
        let has_recent = !recent_items.is_empty();
        for (i, (_, mut item)) in recent_items.into_iter().enumerate() {
            if i == 0 {
                item.separator = Some("recently used".into());
            }
            out.push(item);
        }
        for (i, mut item) in other_items.into_iter().enumerate() {
            if i == 0 && has_recent {
                item.separator = Some("other commands".into());
            }
            out.push(item);
        }
        out
    }
}

#[derive(Clone)]
struct FileCandidate {
    full_path: PathBuf,
    label: String,
    description: String,
    path_str: String,
}

impl FileCandidate {
    fn from_rel(root: &Path, rel: &Path) -> Self {
        let full_path = root.join(rel);
        let label = rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let description = rel
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let path_str = rel.to_string_lossy().into_owned();
        Self { full_path, label, description, path_str }
    }

    fn from_full(folder: Option<&Path>, full: &Path) -> Self {
        if let Some(root) = folder
            && let Ok(rel) = full.strip_prefix(root)
        {
            return Self::from_rel(root, rel);
        }
        let label = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let description = full
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let path_str = full.to_string_lossy().into_owned();
        Self { full_path: full.to_path_buf(), label, description, path_str }
    }
}

/// Splits a Quick Open file query into `(file_query, optional_line_suffix)` at the first `:`.
fn split_file_query(raw: &str) -> (&str, Option<&str>) {
    match raw.split_once(':') {
        Some((file, rest)) => (file.trim(), Some(rest)),
        None => (raw.trim(), None),
    }
}

/// Parses a Go to Line specification (`line`, `line:col`, `line,col`, `line#col`, negative numbers).
/// Returns `Some((raw_line, optional_raw_col, had_separator))` when the line number parses.
fn parse_goto_spec(raw: &str) -> Option<(i64, Option<i64>, bool)> {
    let mut parts = raw.trim().split([':', ',', '#']);
    let line_part = parts.next().unwrap_or("").trim();
    if line_part.is_empty() {
        return None;
    }
    let raw_line = line_part.parse::<i64>().ok()?;
    let col_part = parts.next().map(str::trim);
    let has_sep = col_part.is_some();
    let raw_col = col_part.and_then(|s| (!s.is_empty()).then(|| s.parse::<i64>().ok()).flatten());
    Some((raw_line, raw_col, has_sep))
}

struct FilesProvider<'a> {
    recent: Vec<FileCandidate>,
    files: &'a [FileCandidate],
}

impl QuickProvider for FilesProvider<'_> {
    fn items(&mut self, filter: &str, _cx: &mut App) -> Vec<QuickItem> {
        let (file_query, line_suffix) = split_file_query(filter);
        let target_pos = line_suffix.and_then(parse_goto_spec).map(|(line, col, _)| Position {
            line: (line.max(1) - 1) as u32,
            column: col.map_or(0, |c| (c.max(1) - 1) as u32),
        });

        let to_item = |c: &FileCandidate, s: Option<&ItemScore>, sep: Option<&'static str>| QuickItem {
            label: c.label.clone(),
            label_hits: s.map_or_else(Vec::new, |s| s.label_match.clone()),
            description: (!c.description.is_empty()).then(|| c.description.clone()),
            description_hits: s.map_or_else(Vec::new, |s| s.description_match.clone()),
            keybinding: None,
            icon: None,
            action: QuickAction::Open(c.full_path.clone(), target_pos),
            separator: sep.map(Into::into),
        };

        if file_query.is_empty() {
            return self
                .recent
                .iter()
                .take(MAX_FILE_RESULTS)
                .enumerate()
                .map(|(i, c)| to_item(c, None, (i == 0).then_some("recently opened")))
                .collect();
        }

        let pq = prepare_query(file_query);
        let mut seen = HashSet::new();
        let mut recent_hits: Vec<(&FileCandidate, ItemScore)> = self
            .recent
            .iter()
            .filter_map(|c| {
                let s = score_item(&pq, &c.label, &c.description, &c.path_str, true);
                if s.score > 0 {
                    seen.insert(c.full_path.clone());
                    Some((c, s))
                } else {
                    None
                }
            })
            .collect();
        recent_hits.sort_by(|(ca, sa), (cb, sb)| {
            compare_items(
                (sa, &ca.label, &ca.description, &ca.path_str),
                (sb, &cb.label, &cb.description, &cb.path_str),
                &pq,
            )
        });

        let mut file_hits: Vec<(&FileCandidate, ItemScore)> = self
            .files
            .iter()
            .filter(|c| !seen.contains(&c.full_path))
            .filter_map(|c| {
                let s = score_item(&pq, &c.label, &c.description, &c.path_str, true);
                (s.score > 0).then_some((c, s))
            })
            .collect();
        file_hits.sort_by(|(ca, sa), (cb, sb)| {
            compare_items(
                (sa, &ca.label, &ca.description, &ca.path_str),
                (sb, &cb.label, &cb.description, &cb.path_str),
                &pq,
            )
        });

        let mut out = Vec::with_capacity((recent_hits.len() + file_hits.len()).min(MAX_FILE_RESULTS));
        for (i, (c, s)) in recent_hits.into_iter().enumerate() {
            if out.len() >= MAX_FILE_RESULTS {
                break;
            }
            out.push(to_item(c, Some(&s), (i == 0).then_some("recently opened")));
        }
        for (i, (c, s)) in file_hits.into_iter().enumerate() {
            if out.len() >= MAX_FILE_RESULTS {
                break;
            }
            out.push(to_item(c, Some(&s), (i == 0).then_some("file results")));
        }
        out
    }
}

struct GotoLineProvider {
    active_view: Option<Entity<EditorView>>,
}

impl GotoLineProvider {
    fn row(label: String, action: QuickAction) -> Vec<QuickItem> {
        vec![QuickItem {
            label,
            label_hits: Vec::new(),
            description: None,
            description_hits: Vec::new(),
            keybinding: None,
            icon: None,
            action,
            separator: None,
        }]
    }
}

impl QuickProvider for GotoLineProvider {
    fn items(&mut self, filter: &str, cx: &mut App) -> Vec<QuickItem> {
        let Some(view) = &self.active_view else {
            return Self::row("Open a text editor first to go to a line or an offset.".to_string(), QuickAction::None);
        };
        let (line_count, tab_size) = {
            let v = view.read(cx);
            (v.state.buffer.line_count().max(1), v.state.options.tab_size)
        };
        let Some((raw_line, raw_col, has_sep)) = parse_goto_spec(filter) else {
            return Self::row(format!("Type a line number to go to (from 1 to {line_count})."), QuickAction::None);
        };

        let line_count_i = line_count as i64;
        let line_1 = if raw_line < 0 {
            (line_count_i + 1 + raw_line).clamp(1, line_count_i) as u32
        } else {
            raw_line.clamp(1, line_count_i) as u32
        };

        let line_text = view.read(cx).state.buffer.line(line_1 - 1);
        let max_vis_col = visible_col(&line_text, col_len(&line_text), tab_size) + 1;

        let (label, action) = match raw_col {
            Some(rc) => {
                let max_i = max_vis_col as i64;
                let vis_col_1 = if rc < 0 {
                    (max_i + 1 + rc).clamp(1, max_i) as u32
                } else {
                    rc.clamp(1, max_i) as u32
                };
                let real_col_1 = col_from_visible(&line_text, vis_col_1 - 1, tab_size) + 1;
                (
                    format!("Press 'Enter' to go to line {line_1} at column {vis_col_1}."),
                    QuickAction::GotoLine(line_1, Some(real_col_1)),
                )
            }
            None if has_sep => (
                format!("Press 'Enter' to go to line {line_1} or enter a column number (from 1 to {max_vis_col})."),
                QuickAction::GotoLine(line_1, None),
            ),
            None => (
                format!("Press 'Enter' to go to line {line_1} or enter colon : to add a column number."),
                QuickAction::GotoLine(line_1, None),
            ),
        };

        Self::row(label, action)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuickMode {
    Commands,
    Files,
    GotoLine,
}

impl QuickMode {
    fn parse(raw: &str) -> (Self, &str) {
        if let Some(rest) = raw.strip_prefix('>') {
            (Self::Commands, rest)
        } else if let Some(rest) = raw.strip_prefix(':') {
            (Self::GotoLine, rest)
        } else {
            (Self::Files, raw)
        }
    }

    fn placeholder(self) -> &'static str {
        // source: .cache/code-oss/src/vs/workbench/contrib/quickaccess/browser/quickAccess.contribution.ts
        match self {
            Self::Commands => "Type the name of a command to run.",
            Self::Files => "Search files by name (append : to go to line or @ to go to symbol)",
            Self::GotoLine => "Type a line number to go to.",
        }
    }
}

struct ExtItemsProvider<'a> {
    items: &'a [ExtPickItem],
    match_on_description: bool,
    match_on_detail: bool,
}

impl QuickProvider for ExtItemsProvider<'_> {
    fn items(&mut self, filter: &str, _cx: &mut App) -> Vec<QuickItem> {
        let query = filter.trim();
        let mut out = Vec::new();
        for item in self.items {
            if query.is_empty() {
                out.push(QuickItem {
                    label: item.label.clone(),
                    label_hits: Vec::new(),
                    description: item.description.clone().or_else(|| item.detail.clone()),
                    description_hits: Vec::new(),
                    keybinding: None,
                    icon: None,
                    action: QuickAction::ExtPick(item.handle),
                    separator: item.separator.as_deref().map(|s| SharedString::from(s.to_owned())),
                });
                continue;
            }
            let label_hits = matches_words_or_substring(query, &item.label);
            let desc_hits = if self.match_on_description {
                item.description
                    .as_deref()
                    .and_then(|d| matches_words_or_substring(query, d))
            } else {
                None
            };
            let detail_match = self.match_on_detail
                && item
                    .detail
                    .as_deref()
                    .is_some_and(|d| matches_words_or_substring(query, d).is_some());
            if label_hits.is_some() || desc_hits.is_some() || detail_match || item.always_show {
                out.push(QuickItem {
                    label: item.label.clone(),
                    label_hits: label_hits.unwrap_or_default(),
                    description: item.description.clone().or_else(|| item.detail.clone()),
                    description_hits: desc_hits.unwrap_or_default(),
                    keybinding: None,
                    icon: None,
                    action: QuickAction::ExtPick(item.handle),
                    separator: item.separator.as_deref().map(|s| SharedString::from(s.to_owned())),
                });
            }
        }
        out
    }
}

pub(crate) enum ExtQuickMode {
    /// The workbench's own multi-pick of output channels; an item's handle indexes `ids`.
    Channels {
        pick: ChannelPick,
        ids: Vec<ChannelId>,
        items: Vec<ExtPickItem>,
    },
    ShowPick {
        instance: u32,
        req_id: u32,
        handle: HostHandle,
        can_pick_many: bool,
        match_on_description: bool,
        match_on_detail: bool,
        items: Vec<ExtPickItem>,
    },
    ShowInput {
        req_id: u32,
        handle: HostHandle,
        validate_input: bool,
        _validate_task: Option<Task<()>>,
    },
    Session {
        session_id: u32,
        is_input_box: bool,
        can_pick_many: bool,
        match_on_description: bool,
        match_on_detail: bool,
        items: Vec<ExtPickItem>,
    },
}

pub(crate) struct QuickInput {
    pub(crate) input: Entity<TextInput>,
    pub(crate) items: Vec<QuickItem>,
    pub(crate) empty_message: Option<String>,
    pub(crate) focus: usize,
    scroll: usize,
    visible_rows: usize,
    prev_focus: Option<FocusHandle>,
    context_keys: ContextKeys,
    custom_pick: Option<(String, Vec<QuickItem>)>,
    prompt_box: Option<String>,
    title: Option<String>,
    prompt: Option<String>,
    pub(crate) validation: Option<(Severity, String)>,
    pub(crate) checked: HashSet<u32>,
    ignore_focus_out: bool,
    last_emitted_value: Option<String>,
    ext: Option<ExtQuickMode>,
    files: Vec<FileCandidate>,
    files_cancel: Arc<AtomicBool>,
    _files_task: Option<Task<()>>,
    _sub: Subscription,
}

/// Converts UTF-16 `(start, end)` hit ranges on `text` into gpui `TextRun`s.
fn highlighted_runs(text: &str, hits: &[(u32, u32)], normal_fg: Hsla, hi_fg: Hsla) -> Vec<TextRun> {
    let mut base_font = font("Segoe UI");
    base_font.weight = FontWeight::NORMAL;
    let mut bold_font = base_font.clone();
    bold_font.weight = FontWeight::BOLD;

    let make = |len: usize, hi: bool| TextRun {
        len,
        font: if hi { bold_font.clone() } else { base_font.clone() },
        color: if hi { hi_fg } else { normal_fg },
        background_color: None,
        underline: None,
        strikethrough: None,
    };

    if hits.is_empty() {
        return if text.is_empty() { Vec::new() } else { vec![make(text.len(), false)] };
    }

    let mut runs = Vec::new();
    let mut cursor = 0usize;
    for &(s, e) in hits {
        let start = col_to_byte(text, s).max(cursor).min(text.len());
        let end = col_to_byte(text, e).max(start).min(text.len());
        if start > cursor {
            runs.push(make(start - cursor, false));
        }
        if end > start {
            runs.push(make(end - start, true));
        }
        cursor = end;
    }
    if cursor < text.len() {
        runs.push(make(text.len() - cursor, false));
    }
    runs
}

/// Renders a Windows keybinding string like `"Ctrl+Shift+P"` or `"Ctrl+K Ctrl+O"` as keycap chips.
fn render_keybinding_chips(label: &str, focused: bool, s: f32, cx: &App) -> AnyElement {
    let chip_bg = if focused { gpui::transparent_black() } else { color(cx, "keybindingLabel.background") };
    let chip_fg = if focused { color(cx, "quickInputList.focusForeground") } else { color(cx, "keybindingLabel.foreground") };
    let chip_border = color(cx, "keybindingLabel.border");
    let chip_bottom = color(cx, "keybindingLabel.bottomBorder");

    let mut row = div().flex().items_center().gap(px(3.0 * s)).mr(px(8.0 * s)).flex_none();
    for (ci, chord) in label.split(' ').enumerate() {
        if ci > 0 {
            row = row.child(div().w(px(4.0 * s)));
        }
        for (ki, key) in chord.split('+').enumerate() {
            if ki > 0 {
                row = row.child(div().text_size(px(11.0 * s)).text_color(chip_fg).child("+"));
            }
            row = row.child(
                div()
                    .px(px(4.0 * s))
                    .py(px(1.0 * s))
                    .rounded(px(3.0 * s))
                    .bg(chip_bg)
                    .text_color(chip_fg)
                    .text_size(px(11.0 * s))
                    .border_1()
                    .border_color(chip_border)
                    .border_b_2()
                    .border_color(chip_bottom)
                    .child(key.to_string()),
            );
        }
    }
    row.into_any_element()
}

impl QuickInput {
    fn can_pick_many(&self) -> bool {
        matches!(
            self.ext,
            Some(
                ExtQuickMode::Channels { .. }
                    | ExtQuickMode::ShowPick { can_pick_many: true, .. }
                    | ExtQuickMode::Session { can_pick_many: true, is_input_box: false, .. }
            )
        )
    }

    fn move_focus(&mut self, to: usize) {
        if self.items.is_empty() {
            self.focus = 0;
            self.scroll = 0;
            return;
        }
        let max_rows = self.visible_rows.max(1);
        self.focus = to.min(self.items.len() - 1);
        if self.focus < self.scroll {
            self.scroll = self.focus;
        } else if self.focus >= self.scroll + max_rows {
            self.scroll = self.focus + 1 - max_rows;
        }
    }
}

fn cancel_ext_mode(ext: ExtQuickMode, cx: &App) {
    match ext {
        ExtQuickMode::Channels { .. } => {}
        ExtQuickMode::ShowPick { req_id, handle, .. }
        | ExtQuickMode::ShowInput { req_id, handle, .. } => {
            handle.reply(req_id, Ok(Reply::Json(Value::Null)));
        }
        ExtQuickMode::Session { session_id, .. } => {
            quick_open::notify_did_hide(session_id, cx);
        }
    }
}

impl Workbench {
    /// Code-OSS "Select Log" multi-pick; `channels` are `(id, label, extension's)`.
    pub(crate) fn pick_channels(
        &mut self,
        channels: Vec<(ChannelId, String, bool)>,
        pick: ChannelPick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut ids = Vec::new();
        let mut items = Vec::new();
        let mut extensions = false;
        for (id, label, extension) in channels {
            let separator = (extension && !extensions && !items.is_empty()).then(|| "Extension Logs".to_owned());
            extensions |= extension;
            let handle = ids.len() as u32;
            ids.push(id);
            items.push(ExtPickItem { handle, label, description: None, detail: None, picked: false, always_show: false, separator });
        }
        self.open_quick_mode("Select Log".into(), ExtQuickMode::Channels { pick, ids, items }, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open_ext_quick_pick(
        &mut self,
        instance: u32,
        req_id: u32,
        handle: HostHandle,
        title: Option<String>,
        placeholder: String,
        prompt: Option<String>,
        can_pick_many: bool,
        ignore_focus_out: bool,
        match_on_description: bool,
        match_on_detail: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = ExtQuickMode::ShowPick {
            instance,
            req_id,
            handle,
            can_pick_many,
            match_on_description,
            match_on_detail,
            items: Vec::new(),
        };
        self.open_quick_mode(placeholder, mode, window, cx);
        if let Some(q) = &mut self.quick {
            (q.title, q.prompt, q.ignore_focus_out) = (title, prompt, ignore_focus_out);
        }
    }

    fn open_quick_mode(&mut self, placeholder: String, mode: ExtQuickMode, window: &mut Window, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.end_theme_preview(cx);
        if let Some(prev) = self.quick.take()
            && let Some(prev_ext) = prev.ext
        {
            cancel_ext_mode(prev_ext, cx);
        }
        let prev_focus = window.focused(cx);
        let input = cx.new(|cx| TextInput::new(placeholder, cx));
        let sub = cx.subscribe(&input, |wb, _, _: &TextInputEvent, cx| wb.quick_refresh(cx));
        window.focus(&input.focus_handle(cx), cx);
        self.quick = Some(QuickInput {
            context_keys: ContextKeys::new(),
            input,
            items: Vec::new(),
            empty_message: None,
            focus: 0,
            scroll: 0,
            visible_rows: 16,
            prev_focus,
            custom_pick: None,
            prompt_box: None,
            title: None,
            prompt: None,
            validation: None,
            checked: HashSet::new(),
            ignore_focus_out: false,
            last_emitted_value: None,
            ext: Some(mode),
            files: Vec::new(),
            files_cancel: Arc::new(AtomicBool::new(false)),
            _files_task: None,
            _sub: sub,
        });
        self.quick_refresh(cx);
    }

    pub(crate) fn set_ext_quick_pick_items(
        &mut self,
        instance: u32,
        items: Vec<ExtPickItem>,
        cx: &mut Context<Self>,
    ) {
        let Some(q) = &mut self.quick else { return };
        if let Some(ExtQuickMode::ShowPick {
            instance: inst,
            items: slot,
            ..
        }) = &mut q.ext
            && *inst == instance
        {
            q.checked = items
                .iter()
                .filter(|i| i.picked)
                .map(|i| i.handle)
                .collect();
            *slot = items;
            self.quick_refresh(cx);
        }
    }

    pub(crate) fn fail_ext_quick_pick(
        &mut self,
        instance: u32,
        error: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matches = matches!(
            self.quick.as_ref().and_then(|q| q.ext.as_ref()),
            Some(ExtQuickMode::ShowPick { instance: inst, .. }) if *inst == instance
        );
        if matches && let Some(mut q) = self.quick.take() {
            q.files_cancel.store(true, Ordering::Relaxed);
            if let Some(ExtQuickMode::ShowPick { req_id, handle, .. }) = q.ext.take() {
                handle.reply(req_id, Err(error));
            }
            if let Some(prev) = q.prev_focus {
                window.focus(&prev, cx);
            }
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open_ext_input_box(
        &mut self,
        req_id: u32,
        handle: HostHandle,
        title: Option<String>,
        placeholder: String,
        prompt: Option<String>,
        value: String,
        validate_input: bool,
        ignore_focus_out: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu = None;
        self.end_theme_preview(cx);
        if let Some(prev) = self.quick.take()
            && let Some(prev_ext) = prev.ext
        {
            cancel_ext_mode(prev_ext, cx);
        }
        let prev_focus = window.focused(cx);
        let input = cx.new(|cx| {
            let mut ti = TextInput::new(placeholder, cx);
            if !value.is_empty() {
                ti.set_text_at_end(&value, cx);
            }
            ti
        });
        let sub = cx.subscribe(&input, |wb, _, _: &TextInputEvent, cx| wb.quick_refresh(cx));
        window.focus(&input.focus_handle(cx), cx);
        self.quick = Some(QuickInput {
            context_keys: ContextKeys::new(),
            input,
            items: Vec::new(),
            empty_message: None,
            focus: 0,
            scroll: 0,
            visible_rows: 16,
            prev_focus,
            custom_pick: None,
            prompt_box: None,
            title,
            prompt,
            validation: None,
            checked: HashSet::new(),
            ignore_focus_out,
            last_emitted_value: None,
            ext: Some(ExtQuickMode::ShowInput {
                req_id,
                handle,
                validate_input,
                _validate_task: None,
            }),
            files: Vec::new(),
            files_cancel: Arc::new(AtomicBool::new(false)),
            _files_task: None,
            _sub: sub,
        });
        self.quick_refresh(cx);
    }

    pub(crate) fn apply_ext_quick_session(
        &mut self,
        session: &QuickSession,
        force_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same_session = matches!(
            self.quick.as_ref().and_then(|q| q.ext.as_ref()),
            Some(ExtQuickMode::Session { session_id, .. }) if *session_id == session.id
        );
        if !same_session {
            if !force_open {
                return;
            }
            self.open_menu = None;
            self.end_theme_preview(cx);
            if let Some(prev) = self.quick.take()
                && let Some(prev_ext) = prev.ext
            {
                cancel_ext_mode(prev_ext, cx);
            }
            let prev_focus = window.focused(cx);
            let placeholder = session.placeholder.clone().unwrap_or_default();
            let initial_val = session.value.clone();
            let input = cx.new(|cx| {
                let mut ti = TextInput::new(placeholder, cx);
                if !initial_val.is_empty() {
                    ti.set_text_at_end(&initial_val, cx);
                }
                ti
            });
            let sub = cx.subscribe(&input, |wb, _, _: &TextInputEvent, cx| wb.quick_refresh(cx));
            window.focus(&input.focus_handle(cx), cx);
            self.quick = Some(QuickInput {
                context_keys: ContextKeys::new(),
                input,
                items: Vec::new(),
                empty_message: None,
                focus: 0,
                scroll: 0,
                visible_rows: 16,
                prev_focus,
                custom_pick: None,
                prompt_box: None,
                title: session.title.clone(),
                prompt: session.prompt.clone(),
                validation: session.validation.clone(),
                checked: session.selected_handles.clone(),
                ignore_focus_out: session.ignore_focus_out,
                last_emitted_value: Some(session.value.clone()),
                ext: Some(ExtQuickMode::Session {
                    session_id: session.id,
                    is_input_box: session.is_input_box,
                    can_pick_many: session.can_select_many,
                    match_on_description: session.match_on_description,
                    match_on_detail: session.match_on_detail,
                    items: session.items.clone(),
                }),
                files: Vec::new(),
                files_cancel: Arc::new(AtomicBool::new(false)),
                _files_task: None,
                _sub: sub,
            });
            self.quick_refresh(cx);
            return;
        }

        if let Some(q) = &mut self.quick {
            q.title = session.title.clone();
            q.prompt = session.prompt.clone();
            q.validation = session.validation.clone();
            q.ignore_focus_out = session.ignore_focus_out;
            if !session.selected_handles.is_empty() {
                q.checked = session.selected_handles.clone();
            }
            let input = q.input.clone();
            let current_text = input.read(cx).text();
            let placeholder = session.placeholder.clone().unwrap_or_default();
            input.update(cx, |i, cx| {
                i.set_placeholder(placeholder, cx);
                if current_text != session.value && !session.value.is_empty() {
                    i.set_text_at_end(&session.value, cx);
                }
            });
            if current_text != session.value && !session.value.is_empty() {
                q.last_emitted_value = Some(session.value.clone());
            }
            q.ext = Some(ExtQuickMode::Session {
                session_id: session.id,
                is_input_box: session.is_input_box,
                can_pick_many: session.can_select_many,
                match_on_description: session.match_on_description,
                match_on_detail: session.match_on_detail,
                items: session.items.clone(),
            });
        }
        self.quick_refresh(cx);
    }

    pub(crate) fn hide_ext_quick_session(
        &mut self,
        session_id: u32,
        emit_hide: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matches = matches!(
            self.quick.as_ref().and_then(|q| q.ext.as_ref()),
            Some(ExtQuickMode::Session { session_id: sid, .. }) if *sid == session_id
        );
        if matches && let Some(q) = self.quick.take() {
            q.files_cancel.store(true, Ordering::Relaxed);
            if let Some(prev) = q.prev_focus {
                window.focus(&prev, cx);
            }
            if emit_hide {
                quick_open::notify_did_hide(session_id, cx);
            }
            cx.notify();
        }
    }

    fn quick_toggle_checked(&mut self, handle: u32, cx: &mut Context<Self>) {
        let Some(q) = &mut self.quick else { return };
        if !q.checked.remove(&handle) {
            q.checked.insert(handle);
        }
        if let Some(ExtQuickMode::Session {
            session_id, items, ..
        }) = &q.ext
        {
            let selected: Vec<u32> = items
                .iter()
                .filter(|i| q.checked.contains(&i.handle))
                .map(|i| i.handle)
                .collect();
            quick_open::notify_did_change_selection(*session_id, selected, cx);
        }
        cx.notify();
    }

    fn quick_accept_multi(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(q) = &self.quick else { return };
        match &q.ext {
            Some(ExtQuickMode::Channels { .. }) => {
                let mut checked = q.checked.iter().copied().collect::<Vec<_>>();
                checked.sort_unstable();
                if let Some(mut closed) = self.quick.take()
                    && let Some(ExtQuickMode::Channels { pick, ids, .. }) = closed.ext.take()
                {
                    if let Some(prev) = closed.prev_focus {
                        window.focus(&prev, cx);
                    }
                    let ids = checked.into_iter().filter_map(|i| ids.get(i as usize).cloned()).collect();
                    self.accept_channel_pick(pick, ids, window, cx);
                }
                cx.notify();
            }
            Some(ExtQuickMode::ShowPick { items, .. }) => {
                let handles: Vec<u32> = items
                    .iter()
                    .filter(|i| q.checked.contains(&i.handle))
                    .map(|i| i.handle)
                    .collect();
                if let Some(mut closed) = self.quick.take() {
                    closed.files_cancel.store(true, Ordering::Relaxed);
                    if let Some(ExtQuickMode::ShowPick { req_id, handle, .. }) = closed.ext.take() {
                        handle.reply(req_id, Ok(Reply::Json(json!(handles))));
                    }
                    if let Some(prev) = closed.prev_focus {
                        window.focus(&prev, cx);
                    }
                }
                cx.notify();
            }
            Some(ExtQuickMode::Session { session_id, .. }) => {
                let sid = *session_id;
                quick_open::notify_did_accept(sid, cx);
            }
            _ => {}
        }
    }

    pub(crate) fn quick_notify_focus(&mut self, cx: &mut Context<Self>) {
        let Some(q) = &self.quick else { return };
        if let Some(QuickAction::SetTheme { key, value }) = q.items.get(q.focus).map(|i| &i.action) {
            let (key, value) = (*key, value.clone());
            return self.preview_theme(key, &value, cx);
        }
        let Some(QuickAction::ExtPick(handle)) = q.items.get(q.focus).map(|i| &i.action) else {
            return;
        };
        match &q.ext {
            Some(ExtQuickMode::ShowPick { .. }) => quick_open::notify_item_selected(*handle, cx),
            Some(ExtQuickMode::Session { session_id, .. }) => {
                quick_open::notify_did_change_active(*session_id, vec![*handle], cx);
            }
            _ => {}
        }
    }

    /// Opens the Quick Input overlay with `prefix` (`">"` commands, `":"` go to line, `""` files).
    pub fn open_quick(&mut self, prefix: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_menu = None;
        let (mode, _) = QuickMode::parse(prefix);
        let context_keys = self.context_keys(window, cx);
        if let Some(q) = &mut self.quick {
            q.context_keys = context_keys;
            if let Some(prev_ext) = q.ext.take() {
                cancel_ext_mode(prev_ext, cx);
            }
            q.custom_pick = None;
            q.prompt_box = None;
            q.title = None;
            q.prompt = None;
            q.validation = None;
            q.checked.clear();
            q.ignore_focus_out = false;
            q.last_emitted_value = None;
            let input = q.input.clone();
            input.update(cx, |i, cx| {
                i.set_placeholder(mode.placeholder(), cx);
                i.set_text_at_end(prefix, cx);
            });
            window.focus(&input.focus_handle(cx), cx);
            self.start_quick_file_walk(cx);
            self.quick_refresh(cx);
            return;
        }
        let prev_focus = window.focused(cx);
        let input = cx.new(|cx| {
            let mut ti = TextInput::new(mode.placeholder(), cx);
            ti.set_text_at_end(prefix, cx);
            ti
        });
        let sub = cx.subscribe(&input, |wb, _, _: &TextInputEvent, cx| wb.quick_refresh(cx));
        window.focus(&input.focus_handle(cx), cx);
        self.quick = Some(QuickInput {
            input,
            items: Vec::new(),
            empty_message: None,
            focus: 0,
            scroll: 0,
            visible_rows: 16,
            prev_focus,
            context_keys,
            custom_pick: None,
            prompt_box: None,
            title: None,
            prompt: None,
            validation: None,
            checked: HashSet::new(),
            ignore_focus_out: false,
            last_emitted_value: None,
            ext: None,
            files: Vec::new(),
            files_cancel: Arc::new(AtomicBool::new(false)),
            _files_task: None,
            _sub: sub,
        });
        self.start_quick_file_walk(cx);
        self.quick_refresh(cx);
    }

    /// Opens Quick Input as a static picker (e.g. Select Default Profile).
    pub(crate) fn open_quick_pick(
        &mut self,
        placeholder: &'static str,
        items: Vec<QuickItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_quick_pick_owned(placeholder.to_string(), items, window, cx);
    }

    /// Opens Quick Input over a fixed list filtered with the command filter
    /// (`src/vs/platform/quickinput/browser/quickInputService.ts:170-173`).
    pub(crate) fn open_pick(
        &mut self,
        placeholder: &str,
        items: Vec<QuickItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_quick_pick_owned(placeholder.to_string(), items, window, cx);
    }

    /// Opens Quick Input as a static picker with an owned placeholder string.
    pub(crate) fn open_quick_pick_owned(
        &mut self,
        placeholder: String,
        items: Vec<QuickItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu = None;
        self.end_theme_preview(cx);
        if let Some(prev) = self.quick.take()
            && let Some(prev_ext) = prev.ext
        {
            cancel_ext_mode(prev_ext, cx);
        }
        let prev_focus = window.focused(cx);
        let input = cx.new(|cx| TextInput::new(placeholder.clone(), cx));
        let sub = cx.subscribe(&input, |wb, _, _: &TextInputEvent, cx| wb.quick_refresh(cx));
        window.focus(&input.focus_handle(cx), cx);
        self.quick = Some(QuickInput {
            input,
            items: Vec::new(),
            empty_message: None,
            focus: 0,
            scroll: 0,
            visible_rows: 16,
            prev_focus,
            context_keys: ContextKeys::new(),
            custom_pick: Some((placeholder, items)),
            prompt_box: None,
            title: None,
            prompt: None,
            validation: None,
            checked: HashSet::new(),
            ignore_focus_out: false,
            last_emitted_value: None,
            ext: None,
            files: Vec::new(),
            files_cancel: Arc::new(AtomicBool::new(false)),
            _files_task: None,
            _sub: sub,
        });
        self.quick_refresh(cx);
    }

    /// Opens Quick Input as a free-text input box (e.g. `${input:...}` `promptString`).
    pub(crate) fn open_quick_input_box(
        &mut self,
        placeholder: String,
        default: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu = None;
        self.end_theme_preview(cx);
        if let Some(prev) = self.quick.take()
            && let Some(prev_ext) = prev.ext
        {
            cancel_ext_mode(prev_ext, cx);
        }
        let prev_focus = window.focused(cx);
        let input = cx.new(|cx| {
            let mut ti = TextInput::new(placeholder.clone(), cx);
            if let Some(d) = default {
                ti.set_text_at_end(d, cx);
            }
            ti
        });
        let sub = cx.subscribe(&input, |wb, _, _: &TextInputEvent, cx| wb.quick_refresh(cx));
        window.focus(&input.focus_handle(cx), cx);
        self.quick = Some(QuickInput {
            input,
            items: Vec::new(),
            empty_message: None,
            focus: 0,
            scroll: 0,
            visible_rows: 16,
            prev_focus,
            context_keys: ContextKeys::new(),
            custom_pick: None,
            prompt_box: Some(placeholder),
            title: None,
            prompt: None,
            validation: None,
            checked: HashSet::new(),
            ignore_focus_out: false,
            last_emitted_value: None,
            ext: None,
            files: Vec::new(),
            files_cancel: Arc::new(AtomicBool::new(false)),
            _files_task: None,
            _sub: sub,
        });
        self.quick_refresh(cx);
    }

    fn start_quick_file_walk(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.folder.clone() else { return };
        let Some(q) = &mut self.quick else { return };
        q.files_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        q.files_cancel = cancel.clone();
        let opts = cx.try_global::<SearchSettings>().cloned().unwrap_or_default().search_options();
        let task = cx.spawn(async move |this, cx| {
            let root_for_walk = root.clone();
            let rels = cx
                .background_spawn(async move { list_files(&root_for_walk, &opts, &cancel) })
                .await;
            let candidates: Vec<FileCandidate> = rels.iter().map(|rel| FileCandidate::from_rel(&root, rel)).collect();
            this.update(cx, |wb, cx| {
                if let Some(q) = &mut wb.quick {
                    q.files = candidates;
                    wb.quick_refresh(cx);
                }
            })
            .ok();
        });
        q._files_task = Some(task);
    }

    #[cfg(test)]
    pub(crate) fn quick_items(&self) -> &[QuickItem] {
        self.quick.as_ref().map_or(&[], |q| q.items.as_slice())
    }

    #[cfg(test)]
    pub(crate) fn quick_focus(&self) -> Option<usize> {
        self.quick.as_ref().map(|q| q.focus)
    }

    #[cfg(test)]
    pub(crate) fn quick_placeholder(&self) -> Option<&str> {
        self.quick
            .as_ref()
            .and_then(|q| q.custom_pick.as_ref())
            .map(|(p, _)| p.as_str())
    }

    fn quick_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(q) = &self.quick else { return };
        let raw = q.input.read(cx).text();
        if let Some(ext) = &q.ext {
            match ext {
                ExtQuickMode::ShowPick { .. } | ExtQuickMode::Channels { .. } => {
                    let (items, match_on_description, match_on_detail) = match ext {
                        ExtQuickMode::ShowPick { items, match_on_description, match_on_detail, .. } => {
                            (items, *match_on_description, *match_on_detail)
                        }
                        ExtQuickMode::Channels { items, .. } => (items, false, false),
                        _ => unreachable!("matched above"),
                    };
                    let mut provider = ExtItemsProvider { items, match_on_description, match_on_detail };
                    let filtered = provider.items(&raw, cx);
                    let empty_message = (filtered.is_empty() && !raw.trim().is_empty())
                        .then(|| "No matching results".to_string());
                    if let Some(q) = &mut self.quick {
                        q.items = filtered;
                        q.empty_message = empty_message;
                        q.focus = 0;
                        q.scroll = 0;
                    }
                    cx.notify();
                    return;
                }
                ExtQuickMode::ShowInput {
                    handle,
                    validate_input,
                    ..
                } => {
                    let validate = *validate_input;
                    let handle = handle.clone();
                    if let Some(q) = &mut self.quick {
                        q.items.clear();
                        q.empty_message = None;
                        q.focus = 0;
                        q.scroll = 0;
                        if validate {
                            let val_for_call = raw.clone();
                            let task = cx.spawn(async move |this, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_millis(150))
                                    .await;
                                let call = handle.call(
                                    "ExtHostQuickOpen",
                                    "$validateInput",
                                    vec![json!(val_for_call)],
                                );
                                let res = call.await;
                                let validation = match res {
                                    Ok(Reply::Json(v)) => quick_open::parse_validation_message(&v),
                                    _ => None,
                                };
                                let _ = this.update(cx, |wb, cx| {
                                    if let Some(q) = &mut wb.quick
                                        && matches!(q.ext, Some(ExtQuickMode::ShowInput { .. }))
                                    {
                                        q.validation = validation;
                                        cx.notify();
                                    }
                                });
                            });
                            if let Some(ExtQuickMode::ShowInput { _validate_task, .. }) = &mut q.ext
                            {
                                *_validate_task = Some(task);
                            }
                        }
                    }
                    cx.notify();
                    return;
                }
                ExtQuickMode::Session {
                    session_id,
                    is_input_box,
                    match_on_description,
                    match_on_detail,
                    items,
                    ..
                } => {
                    let sid = *session_id;
                    let is_ib = *is_input_box;
                    let emit_value = q.last_emitted_value.as_deref() != Some(raw.as_str());
                    let (filtered, empty_message) = if is_ib {
                        (Vec::new(), None)
                    } else {
                        let mut provider = ExtItemsProvider {
                            items,
                            match_on_description: *match_on_description,
                            match_on_detail: *match_on_detail,
                        };
                        let f = provider.items(&raw, cx);
                        let msg = (f.is_empty() && !raw.trim().is_empty())
                            .then(|| "No matching results".to_string());
                        (f, msg)
                    };
                    if let Some(q) = &mut self.quick {
                        if emit_value {
                            q.last_emitted_value = Some(raw.clone());
                        }
                        q.items = filtered;
                        q.empty_message = empty_message;
                        q.focus = 0;
                        q.scroll = 0;
                    }
                    if emit_value {
                        quick_open::notify_did_change_value(sid, raw, cx);
                    }
                    cx.notify();
                    return;
                }
            }
        }
        if let Some(placeholder) = q.prompt_box.clone() {
            q.input.update(cx, |i, cx| i.set_placeholder(placeholder, cx));
            if let Some(q) = &mut self.quick {
                q.items.clear();
                q.empty_message = None;
                q.focus = 0;
                q.scroll = 0;
            }
            cx.notify();
            return;
        }
        if let Some((placeholder, all_items)) = &q.custom_pick {
            let placeholder = placeholder.clone();
            let query = raw.trim();
            let items: Vec<QuickItem> = all_items
                .iter()
                .filter_map(|item| {
                    if query.is_empty() {
                        Some(item.clone())
                    } else {
                        let hits = matches_words_or_substring(query, &item.label)?;
                        let mut cloned = item.clone();
                        cloned.label_hits = hits;
                        Some(cloned)
                    }
                })
                .collect();
            let empty_message = (items.is_empty() && !query.is_empty()).then(|| "No matching results".to_string());
            q.input.update(cx, |i, cx| i.set_placeholder(placeholder, cx));
            if let Some(q) = &mut self.quick {
                q.items = items;
                q.empty_message = empty_message;
                q.focus = 0;
                q.scroll = 0;
            }
            cx.notify();
            return;
        }
        let (mode, filter) = QuickMode::parse(&raw);
        let placeholder = mode.placeholder();
        q.input.update(cx, |i, cx| i.set_placeholder(placeholder, cx));
        let (items, empty_message) = match mode {
            QuickMode::Commands => {
                let mut provider = CommandsProvider {
                    recent: self.command_history.recent().to_vec(),
                    ctx: q.context_keys.clone(),
                };
                let items = provider.items(filter, cx);
                let msg = (items.is_empty() && !filter.trim().is_empty()).then(|| "No matching results".to_string());
                (items, msg)
            }
            QuickMode::Files => {
                let folder = self.folder.as_deref();
                let recent: Vec<FileCandidate> = self.area.history().iter().map(|p| FileCandidate::from_full(folder, p)).collect();
                let mut provider = FilesProvider { recent, files: &q.files };
                let items = provider.items(filter, cx);
                let msg = (items.is_empty() && !filter.trim().is_empty()).then(|| "No matching results".to_string());
                (items, msg)
            }
            QuickMode::GotoLine => {
                let mut provider = GotoLineProvider { active_view: self.area.active_view().cloned() };
                (provider.items(filter, cx), None)
            }
        };
        if let Some(q) = &mut self.quick {
            q.items = items;
            q.empty_message = empty_message;
            q.focus = 0;
            q.scroll = 0;
        }
        cx.notify();
    }

    fn quick_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_theme_preview(cx);
        if let Some(mut q) = self.quick.take() {
            q.files_cancel.store(true, Ordering::Relaxed);
            if let Some(ext) = q.ext.take() {
                cancel_ext_mode(ext, cx);
            }
            if let Some(prev) = q.prev_focus {
                window.focus(&prev, cx);
            }
        }
        self.tasks.cancel_pending_input();
        cx.notify();
    }

    pub(crate) fn quick_accept(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.quick.as_ref().and_then(|q| q.items.get(index)).map(|i| i.action.clone()) else {
            return;
        };
        if matches!(action, QuickAction::None) {
            return;
        }
        if let QuickAction::ExtPick(item_handle) = action {
            if self.quick.as_ref().is_some_and(QuickInput::can_pick_many) {
                self.quick_toggle_checked(item_handle, cx);
                return;
            }
            if let Some(ExtQuickMode::Session { session_id, .. }) =
                self.quick.as_ref().and_then(|q| q.ext.as_ref())
            {
                let sid = *session_id;
                quick_open::notify_did_change_selection(sid, vec![item_handle], cx);
                quick_open::notify_did_accept(sid, cx);
                return;
            }
            if let Some(mut q) = self.quick.take() {
                q.files_cancel.store(true, Ordering::Relaxed);
                if let Some(ExtQuickMode::ShowPick { req_id, handle, .. }) = q.ext.take() {
                    handle.reply(req_id, Ok(Reply::Json(json!(item_handle))));
                }
                if let Some(prev) = q.prev_focus {
                    window.focus(&prev, cx);
                }
            }
            cx.notify();
            return;
        }
        let Some(q) = self.quick.take() else { return };
        q.files_cancel.store(true, Ordering::Relaxed);
        if let Some(prev) = q.prev_focus {
            window.focus(&prev, cx);
        }
        match action {
            QuickAction::Run(id) => {
                self.command_history.record(id);
                if !self.run_command(id, window, cx)
                    && let Some(view) = self.area.active_view().cloned()
                {
                    window.focus(&view.focus_handle(cx), cx);
                    view.update(cx, |v, cx| v.run_command(id, window, cx));
                }
            }
            QuickAction::RunContributed(id) => {
                self.command_history.record(id.clone());
                crate::exthost::commands::execute_and_notify(&id, Vec::new(), self, window, cx);
            }
            QuickAction::Open(path, pos) => {
                if let Some(pos) = pos {
                    self.open_at(path, Range { start: pos, end: pos }, window, cx);
                } else {
                    self.open_path(path, false, window, cx);
                }
            }
            QuickAction::GotoLine(line, col) => {
                if let Some(view) = self.area.active_view().cloned() {
                    let pos = Position { line: line.saturating_sub(1), column: col.unwrap_or(1).saturating_sub(1) };
                    view.update(cx, |v, cx| v.select_range_centered(Range { start: pos, end: pos }, true, cx));
                }
            }
            QuickAction::SetDefaultProfile(profile) => {
                self.set_default_terminal_profile(&profile, window, cx);
            }
            QuickAction::SetDefaultFormatter { lang_id, formatter_id, then_format } => {
                let lang_key = format!("[{lang_id}]");
                let val = serde_json::Value::String(formatter_id);
                if self
                    .edit_user_file(
                        crate::app::UserFile::Settings,
                        &[
                            crate::json_edit::Seg::Key(&lang_key),
                            crate::json_edit::Seg::Key("editor.defaultFormatter"),
                        ],
                        Some(&val),
                        window,
                        cx,
                    )
                    .is_ok()
                    && let Some(text) = self.read_user_file_text(crate::app::UserFile::Settings, cx)
                    && let Some(map) = crate::settings::parse_settings_json(&text).as_object().cloned()
                {
                    cx.set_global(crate::app::UserSettingsJson(map));
                    if let Some(kind) = then_format
                        && let Some(view) = self.area.active_view().cloned()
                    {
                        match kind {
                            crate::lsp::apply::FormatKind::File => crate::lsp::apply::format_document(view, cx).detach(),
                            crate::lsp::apply::FormatKind::Selection => crate::lsp::apply::format_selection(view, cx).detach(),
                        }
                    }
                }
            }
            QuickAction::TerminalSendText(text) => {
                if let Some(view) = self.terminals.active_view().cloned() {
                    window.focus(&view.focus_handle(cx), cx);
                    view.update(cx, |v, cx| v.send_text(&text, true, cx));
                }
            }
            QuickAction::SetDecorationsEnabled(mode) => {
                let val = serde_json::Value::String(mode);
                self.write_setting(None, "terminal.integrated.shellIntegration.decorationsEnabled", Some(&val), window, cx);
            }
            QuickAction::RunTask(idx) => {
                self.run_picked_task(idx, window, cx);
            }
            QuickAction::ConfigureTaskTemplate(idx) => {
                self.create_tasks_json_from_template(idx, window, cx);
            }
            QuickAction::ConfigureOpenTasksJson => {
                self.open_workspace_tasks_json(window, cx);
            }
            QuickAction::TerminateTask(term_id) => {
                self.terminate_task_terminal(term_id, window, cx);
            }
            QuickAction::RestartTask(term_id) => {
                self.restart_task_terminal(term_id, window, cx);
            }
            QuickAction::FocusTaskTerminal(term_id) => {
                self.focus_task_terminal(term_id, window, cx);
            }
            QuickAction::PickTaskInput(val) => {
                self.submit_task_input_value(val, window, cx);
            }
            QuickAction::InstallExtensionVersion { id, version } => {
                self.install_extension_version(&id, &version, window, cx);
            }
            QuickAction::SetTheme { key, value } => self.accept_theme(key, value, window, cx),
            QuickAction::ExtPick(_) | QuickAction::None => {}
        }
        cx.notify();
    }

    fn quick_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(q) = &mut self.quick else { return };
        match ev.keystroke.key.as_str() {
            "escape" => {
                self.quick_close(window, cx);
                cx.stop_propagation();
            }
            "enter" => {
                if let Some(ext) = &q.ext {
                    match ext {
                        ExtQuickMode::Channels { .. } | ExtQuickMode::ShowPick { can_pick_many: true, .. } => {
                            self.quick_accept_multi(window, cx);
                        }
                        ExtQuickMode::ShowPick { can_pick_many: false, .. } => {
                            let idx = q.focus;
                            self.quick_accept(idx, window, cx);
                        }
                        ExtQuickMode::ShowInput { .. } => {
                            let has_error = matches!(q.validation, Some((Severity::Error, _)));
                            if !has_error {
                                let val = q.input.read(cx).text();
                                if let Some(mut closed) = self.quick.take() {
                                    closed.files_cancel.store(true, Ordering::Relaxed);
                                    if let Some(ExtQuickMode::ShowInput { req_id, handle, .. }) = closed.ext.take() {
                                        handle.reply(req_id, Ok(Reply::Json(json!(val))));
                                    }
                                    if let Some(prev) = closed.prev_focus {
                                        window.focus(&prev, cx);
                                    }
                                }
                                cx.notify();
                            }
                        }
                        ExtQuickMode::Session {
                            session_id,
                            is_input_box,
                            can_pick_many,
                            ..
                        } => {
                            let sid = *session_id;
                            let is_ib = *is_input_box;
                            let multi = *can_pick_many;
                            if !is_ib
                                && !multi
                                && let Some(QuickAction::ExtPick(h)) =
                                    q.items.get(q.focus).map(|i| &i.action)
                            {
                                let h = *h;
                                quick_open::notify_did_change_selection(sid, vec![h], cx);
                            }
                            quick_open::notify_did_accept(sid, cx);
                        }
                    }
                } else if q.prompt_box.is_some() {
                    let val = q.input.read(cx).text();
                    let mut asked_id = false;
                    if let Some(closed) = self.quick.take() {
                        closed.files_cancel.store(true, Ordering::Relaxed);
                        asked_id = self.extensions.id_input.take() == Some(closed.input.entity_id());
                        if let Some(prev) = closed.prev_focus {
                            window.focus(&prev, cx);
                        }
                    }
                    if asked_id {
                        let task = self.install_by_id(val.trim(), false, cx);
                        cx.spawn_in(window, async move |this, cx| {
                            if let Err(error) = task.await {
                                let _ = this.update_in(cx, |wb, window, cx| {
                                    wb.notify(crate::notifications::Severity::Error, error, vec![], window, cx);
                                });
                            }
                        })
                        .detach();
                    } else {
                        self.submit_task_input_value(val, window, cx);
                    }
                } else {
                    let idx = q.focus;
                    self.quick_accept(idx, window, cx);
                }
                cx.stop_propagation();
            }
            "down" => {
                if !q.items.is_empty() {
                    let next = (q.focus + 1) % q.items.len();
                    q.move_focus(next);
                    self.quick_notify_focus(cx);
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "up" => {
                if !q.items.is_empty() {
                    let prev = if q.focus == 0 { q.items.len() - 1 } else { q.focus - 1 };
                    q.move_focus(prev);
                    self.quick_notify_focus(cx);
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "pagedown" => {
                if !q.items.is_empty() {
                    let step = q.visible_rows.max(1);
                    let next = (q.focus + step).min(q.items.len() - 1);
                    q.move_focus(next);
                    self.quick_notify_focus(cx);
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "pageup" => {
                if !q.items.is_empty() {
                    let step = q.visible_rows.max(1);
                    let prev = q.focus.saturating_sub(step);
                    q.move_focus(prev);
                    self.quick_notify_focus(cx);
                    cx.notify();
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    pub(crate) fn render_quick_input(&mut self, view: Size<Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = ui_scale(cx);
        let win_w = f32::from(view.width);
        let win_h = f32::from(view.height);
        let row_h = LIST_ROW_HEIGHT * s;
        let max_rows = ((win_h * LIST_HEIGHT_RATIO) / row_h).floor().max(1.0) as usize;

        let q = self.quick.as_mut()?;
        q.visible_rows = max_rows;
        if !q.items.is_empty() {
            q.move_focus(q.focus);
        }

        let width = (win_w * WIDTH_RATIO).min(MAX_WIDTH * s);
        let left = ((win_w - width) / 2.0).max(0.0);
        let top = QUICK_INPUT_TOP * s;

        let bg = color(cx, "quickInput.background");
        let fg = color(cx, "quickInput.foreground");
        let border = color(cx, "widget.border");
        let focus_bg = color(cx, "quickInputList.focusBackground");
        let focus_fg = color(cx, "quickInputList.focusForeground");
        let focus_icon_fg = color(cx, "quickInputList.focusIconForeground");
        let hover_bg = color(cx, "list.hoverBackground");
        let hi_fg = color(cx, "list.highlightForeground");
        let focus_hi_fg = color_or(cx, &["quickInputList.focusHighlightForeground", "list.focusHighlightForeground", "list.highlightForeground"]);
        let group_fg = color(cx, "pickerGroup.foreground");
        let group_border = color(cx, "pickerGroup.border");
        let shadow_color = color(cx, "widget.shadow");

        let can_pick_many = q.can_pick_many();
        let rows_count = q.items.len().min(max_rows);
        let end = (q.scroll + rows_count).min(q.items.len());
        let rows: Vec<AnyElement> = (q.scroll..end)
            .map(|i| {
                let item = &q.items[i];
                let focused = i == q.focus;
                let row_fg = if focused { focus_fg } else { fg };
                let row_hi = if focused { focus_hi_fg } else { hi_fg };
                let sep_border = item.separator.is_some() && i > 0 && !focused;
                let runs = highlighted_runs(&item.label, &item.label_hits, row_fg, row_hi);
                let sep_label = item.separator.clone();
                let kb = item.keybinding.clone();
                let desc = item.description.clone();
                let desc_runs = desc.as_deref().map(|d| highlighted_runs(d, &item.description_hits, row_fg, row_hi));
                let glyph = item.icon.clone();
                let f_icon = if glyph.is_none() && matches!(item.action, QuickAction::Open(..)) {
                    let ic_fg = if focused { focus_icon_fg } else { fg };
                    file_icons::file_icon(cx, &item.label, ic_fg)
                } else {
                    None
                };
                let check_el = if can_pick_many
                    && let QuickAction::ExtPick(h) = item.action
                {
                    let is_checked = q.checked.contains(&h);
                    Some(
                        checkbox(("quick-check", i), is_checked, cx)
                            .debug_selector(move || format!("quick-check:{i}")),
                    )
                } else {
                    None
                };

                div()
                    .id(("quick-row", i))
                    .debug_selector(move || format!("quick-row:{i}"))
                    .w_full()
                    .h(px(row_h))
                    .px(px(ROW_PAD_X * s))
                    .rounded(px(ROW_RADIUS * s))
                    .flex()
                    .items_center()
                    .text_color(row_fg)
                    .when(sep_border, |d| d.border_t_1().border_color(group_border))
                    .when(focused, |d| d.bg(focus_bg))
                    .when(!focused, |d| d.hover(move |st| st.bg(hover_bg)))
                    .when_some(check_el, |d, el| d.child(el))
                    .when_some(glyph, |d, g| {
                        let ic_fg = if focused { focus_icon_fg } else { fg };
                        d.child(div().flex_none().mr(px(6.0 * s)).child(icon(&g, 16.0 * s, ic_fg)))
                    })
                    .when_some(f_icon, |d, el| d.child(div().flex_none().mr(px(6.0 * s)).child(el)))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .items_center()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .gap(px(6.0 * s))
                            .child(StyledText::new(item.label.clone()).with_runs(runs))
                            .when_some(desc.zip(desc_runs), |d, (t, r)| {
                                d.child(div().opacity(0.7).text_size(px(12.0 * s)).child(StyledText::new(t).with_runs(r)))
                            }),
                    )
                    .when_some(kb, |d, k| d.child(render_keybinding_chips(&k, focused, s, cx)))
                    .when_some(sep_label, |d, sep| {
                        let sep_color = if focused { focus_fg } else { group_fg };
                        d.child(div().flex_none().mr(px(4.0 * s)).text_size(px(11.0 * s)).text_color(sep_color).child(sep))
                    })
                    .on_click(cx.listener(move |wb, _, window, cx| wb.quick_accept(i, window, cx)))
                    .into_any_element()
            })
            .collect();

        let input = q.input.clone();
        let empty_msg = q.empty_message.clone();
        let title = q.title.clone();
        let prompt = q.prompt.clone();
        let validation = q.validation.clone();
        let ignore_focus_out = q.ignore_focus_out;
        let title_bg = color_or(cx, &["quickInputTitle.background", "quickInput.background"]);
        let ok_bg = color(cx, "button.background");
        let ok_fg = color(cx, "button.foreground");
        let ok_hover = color(cx, "button.hoverBackground");
        let validation_el = validation.map(|(sev, msg)| {
            let (v_bg, v_border, v_fg) = match sev {
                Severity::Info => (
                    color_or(cx, &["inputValidation.infoBackground", "quickInput.background"]),
                    color_or(cx, &["inputValidation.infoBorder", "widget.border"]),
                    color_or(cx, &["inputValidation.infoForeground", "quickInput.foreground"]),
                ),
                Severity::Warning => (
                    color_or(cx, &["inputValidation.warningBackground", "quickInput.background"]),
                    color_or(cx, &["inputValidation.warningBorder", "widget.border"]),
                    color_or(cx, &["inputValidation.warningForeground", "quickInput.foreground"]),
                ),
                Severity::Error => (
                    color_or(cx, &["inputValidation.errorBackground", "quickInput.background"]),
                    color_or(cx, &["inputValidation.errorBorder", "widget.border"]),
                    color_or(cx, &["inputValidation.errorForeground", "quickInput.foreground"]),
                ),
            };
            div()
                .debug_selector(|| "quick-input-validation".into())
                .mx(px(HEADER_PAD_X * s))
                .mb(px(4.0 * s))
                .px(px(6.0 * s))
                .py(px(4.0 * s))
                .rounded(px(3.0 * s))
                .bg(v_bg)
                .border_1()
                .border_color(v_border)
                .text_color(v_fg)
                .text_size(px(12.0 * s))
                .whitespace_normal()
                .child(msg)
        });
        let rows = if rows.is_empty() {
            if let Some(msg) = empty_msg {
                vec![
                    div()
                        .w_full()
                        .h(px(row_h))
                        .px(px(ROW_PAD_X * s))
                        .flex()
                        .items_center()
                        .text_color(fg)
                        .opacity(0.75)
                        .child(msg)
                        .into_any_element(),
                ]
            } else {
                rows
            }
        } else {
            rows
        };
        let has_rows = !rows.is_empty();
        let list_h = rows.len() as f32 * row_h;

        Some(
            div()
                .id("quick-input")
                .debug_selector(|| "quick-input".into())
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .bg(bg)
                .text_color(fg)
                .border_1()
                .border_color(border)
                .rounded(px(CORNER_RADIUS * s))
                .shadow(vec![BoxShadow {
                    color: shadow_color,
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(SHADOW_BLUR * s),
                    spread_radius: px(0.0),
                    inset: false,
                }])
                .overflow_hidden()
                .occlude()
                .flex()
                .flex_col()
                .on_key_down(cx.listener(Self::quick_key_down))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down_out(cx.listener(move |wb, _, window, cx| {
                    if !ignore_focus_out {
                        wb.quick_close(window, cx);
                    }
                }))
                .when_some(title, |d, t| {
                    d.child(
                        div()
                            .w_full()
                            .px(px(10.0 * s))
                            .py(px(6.0 * s))
                            .bg(title_bg)
                            .text_size(px(12.0 * s))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(t),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .pt(px(HEADER_PAD_TOP * s))
                        .pr(px(HEADER_PAD_X * s))
                        .pb(px(HEADER_PAD_BOTTOM * s))
                        .pl(px(HEADER_PAD_X * s))
                        .flex()
                        .items_center()
                        .gap(px(6.0 * s))
                        .child(div().flex_1().min_w_0().child(input))
                        .when(can_pick_many, |d| {
                            d.child(
                                div()
                                    .id("quick-input-ok")
                                    .debug_selector(|| "quick-input-ok".into())
                                    .px(px(10.0 * s))
                                    .py(px(3.0 * s))
                                    .rounded(px(3.0 * s))
                                    .bg(ok_bg)
                                    .text_color(ok_fg)
                                    .text_size(px(12.0 * s))
                                    .cursor_pointer()
                                    .hover(move |st| st.bg(ok_hover))
                                    .on_click(cx.listener(|wb, _, window, cx| {
                                        wb.quick_accept_multi(window, cx);
                                    }))
                                    .child("OK"),
                            )
                        }),
                )
                .when_some(prompt, |d, p| {
                    d.child(
                        div()
                            .px(px(HEADER_PAD_X * s))
                            .pb(px(4.0 * s))
                            .text_size(px(12.0 * s))
                            .opacity(0.8)
                            .child(p),
                    )
                })
                .children(validation_el)
                .when(has_rows, |d| {
                    d.child(
                        div()
                            .w_full()
                            .h(px(list_h + LIST_PAD_BOTTOM * s))
                            .px(px(LIST_PAD_X * s))
                            .pb(px(LIST_PAD_BOTTOM * s))
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .children(rows),
                    )
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::app::Workbench;
    use crate::colors::ThemeGlobal;
    use edoctsur_theme::Theme;
    use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};

    fn boot(cx: &mut TestAppContext) -> (Entity<Workbench>, &mut VisualTestContext) {
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();
        (wb, vcx)
    }

    #[gpui::test]
    fn palette_lists_recent_first_then_alphabetical(cx: &mut TestAppContext) {
        let (wb, vcx) = boot(cx);
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("t o g space p a n space v i s");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.layout.panel_visible), "Enter should have toggled the panel");

        // Reopen with ">": "View: Toggle Panel Visibility" is first, marked "recently used",
        // and the rest follow sorted by label under "other commands".
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">", window, cx));
        vcx.run_until_parked();
        let items: Vec<(String, Option<String>)> = wb.read_with(vcx, |wb, _| {
            wb.quick_items()
                .iter()
                .map(|i| (i.label.clone(), i.separator.as_ref().map(|s| s.to_string())))
                .collect()
        });
        assert!(items.len() > 2);
        assert_eq!(items[0].0, "View: Toggle Panel Visibility");
        assert_eq!(items[0].1.as_deref(), Some("recently used"));
        assert_eq!(items[1].1.as_deref(), Some("other commands"));
        let rest: Vec<&str> = items[1..].iter().map(|(l, _)| l.as_str()).collect();
        let mut sorted = rest.clone();
        sorted.sort_by_key(|l| l.to_lowercase());
        assert_eq!(rest, sorted);
    }

    #[gpui::test]
    fn palette_filters_and_highlights(cx: &mut TestAppContext) {
        let (wb, vcx) = boot(cx);
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("t o g space p a n");
        vcx.run_until_parked();
        let found = wb.read_with(vcx, |wb, _| {
            wb.quick_items()
                .iter()
                .find(|i| i.label == "View: Toggle Panel Visibility")
                .map(|i| i.label_hits.clone())
        });
        let hits = found.expect("View: Toggle Panel Visibility must match 'tog pan'");
        assert!(hits.iter().any(|&(s, e)| s <= 6 && e >= 9), "expected hit covering 'Tog' (6..9), got {hits:?}");
        assert!(hits.iter().any(|&(s, e)| s <= 13 && e >= 16), "expected hit covering 'Pan' (13..16), got {hits:?}");
    }

    #[gpui::test]
    fn keys_move_wrap_and_close(cx: &mut TestAppContext) {
        let (wb, vcx) = boot(cx);
        let prev_focus = wb.read_with(vcx, |wb, cx| wb.focus_handle(cx));
        wb.update_in(vcx, |wb, window, cx| {
            window.focus(&prev_focus, cx);
            wb.open_quick(">", window, cx);
        });
        vcx.run_until_parked();

        // Filter down to two or more items ("toggle" matches both Toggle Panel Visibility and Toggle Primary Side Bar Visibility)
        vcx.simulate_keystrokes("t o g g l e");
        vcx.run_until_parked();
        let count = wb.read_with(vcx, |wb, _| wb.quick_items().len());
        assert!(count >= 2, "expected at least 2 commands matching 'toggle', got {count}");
        assert_eq!(wb.read_with(vcx, |wb, _| wb.quick_focus()), Some(0));

        // Down past the last row wraps to the first
        for _ in 0..count {
            vcx.simulate_keystrokes("down");
        }
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.quick_focus()), Some(0));

        // Escape closes and returns focus to the previous element
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.quick_focus().is_none()));
        let restored = wb.update_in(vcx, |_, window, _| prev_focus.is_focused(window));
        assert!(restored, "Escape must restore focus to the previous element");

        // Reopen, filter to Toggle Panel Visibility, Enter runs the focused command once
        assert!(!wb.read_with(vcx, |wb, _| wb.layout.panel_visible));
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("t o g space p a n space v i s");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.quick_focus().is_none()));
        assert!(wb.read_with(vcx, |wb, _| wb.layout.panel_visible));
    }

    #[gpui::test]
    fn palette_runs_editor_commands(cx: &mut TestAppContext) {
        let (wb, vcx) = boot(cx);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.txt");
        std::fs::write(&path, "hello\nworld").unwrap();
        let view = wb.update_in(vcx, |wb, window, cx| {
            wb.open_path(path, false, window, cx);
            wb.area.active_view().unwrap().clone()
        });
        vcx.run_until_parked();

        // Type a character into the editor
        vcx.simulate_keystrokes("x");
        vcx.run_until_parked();
        let text = |vcx: &VisualTestContext| view.read_with(vcx, |v, _| String::from_utf8(v.state.buffer.to_bytes()).unwrap());
        assert_eq!(text(vcx), "xhello\nworld");

        // Run Select All through the command palette
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("s e l e c t space a l l");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        let sel = view.read_with(vcx, |v, _| v.state.primary().range());
        assert_eq!(sel, edoctsur_text::Range { start: edoctsur_text::Position { line: 0, column: 0 }, end: edoctsur_text::Position { line: 1, column: 5 } });

        // Run Undo through the command palette
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("u n d o");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert_eq!(text(vcx), "hello\nworld");
    }

    fn boot_in(folder: std::path::PathBuf, cx: &mut TestAppContext) -> (Entity<Workbench>, &mut VisualTestContext) {
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(Some(folder), window, cx));
        vcx.run_until_parked();
        (wb, vcx)
    }

    #[gpui::test]
    fn empty_query_shows_recently_opened(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.rs");
        let b = dir.path().join("b.rs");
        std::fs::write(&a, "fn a() {}\n").unwrap();
        std::fs::write(&b, "fn b() {}\n").unwrap();

        let (wb, vcx) = boot_in(dir.path().to_path_buf(), cx);
        wb.update_in(vcx, |wb, window, cx| {
            wb.open_path(b.clone(), false, window, cx);
            wb.open_path(a.clone(), false, window, cx);
            wb.open_quick("", window, cx);
        });
        vcx.run_until_parked();

        let items: Vec<(String, Option<String>)> = wb.read_with(vcx, |wb, _| {
            wb.quick_items()
                .iter()
                .map(|i| (i.label.clone(), i.separator.as_ref().map(|s| s.to_string())))
                .collect()
        });
        assert!(items.len() >= 2, "expected at least 2 items, got {items:?}");
        assert_eq!(items[0].0, "a.rs");
        assert_eq!(items[0].1.as_deref(), Some("recently opened"));
        assert_eq!(items[1].0, "b.rs");
    }

    #[gpui::test]
    fn file_with_line_suffix_opens_at_line(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let main_c = dir.path().join("main.c");
        std::fs::write(&main_c, "line 1\nline 2\nline 3 here\nline 4\n").unwrap();

        let (wb, vcx) = boot_in(dir.path().to_path_buf(), cx);
        wb.update_in(vcx, |wb, window, cx| wb.open_quick("", window, cx));
        vcx.run_until_parked();

        vcx.simulate_keystrokes("m a i n . c : 3 : 5");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();

        let (open_path, head) = wb.read_with(vcx, |wb, cx| {
            let v = wb.area.active_view().expect("main.c should be open");
            let v = v.read(cx);
            (v.path.clone(), v.state.primary().head)
        });
        assert_eq!(open_path, Some(main_c));
        assert_eq!(head, edoctsur_text::Position { line: 2, column: 4 });
    }

    #[gpui::test]
    fn go_to_line(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lines.txt");
        let content: String = (1..=15).map(|i| format!("line {i:02} abcdef\n")).collect();
        std::fs::write(&path, &content).unwrap();

        let (wb, vcx) = boot_in(dir.path().to_path_buf(), cx);
        wb.update_in(vcx, |wb, window, cx| wb.open_path(path.clone(), false, window, cx));
        vcx.run_until_parked();

        // ":12" -> line 12 (0-based 11)
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(":", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("1 2");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        let head = wb.read_with(vcx, |wb, cx| wb.area.active_view().unwrap().read(cx).state.primary().head);
        assert_eq!(head, edoctsur_text::Position { line: 11, column: 0 });

        // ":12:4" -> line 12, column 4 (0-based line 11, col 3)
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(":", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("1 2 : 4");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        let head = wb.read_with(vcx, |wb, cx| wb.area.active_view().unwrap().read(cx).state.primary().head);
        assert_eq!(head, edoctsur_text::Position { line: 11, column: 3 });

        // 10-line file: ":999" -> line 10 (0-based 9); ":-1" -> last line (0-based 9)
        let ten_path = dir.path().join("ten.txt");
        let ten_content = (1..=10).map(|i| format!("row {i}")).collect::<Vec<_>>().join("\n");
        std::fs::write(&ten_path, &ten_content).unwrap();
        wb.update_in(vcx, |wb, window, cx| wb.open_path(ten_path.clone(), false, window, cx));
        vcx.run_until_parked();

        wb.update_in(vcx, |wb, window, cx| wb.open_quick(":", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("9 9 9");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        let head = wb.read_with(vcx, |wb, cx| wb.area.active_view().unwrap().read(cx).state.primary().head);
        assert_eq!(head.line, 9);

        wb.update_in(vcx, |wb, window, cx| wb.open_quick(":", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("- 1");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        let head = wb.read_with(vcx, |wb, cx| wb.area.active_view().unwrap().read(cx).state.primary().head);
        assert_eq!(head.line, 9);
    }

    #[gpui::test]
    fn quick_input_top_is_6px_and_goto_line_prompt_is_list_item(cx: &mut TestAppContext) {
        let (wb, vcx) = boot(cx);

        // No active editor: ":" shows a single active list row; Enter does nothing; top is 6px.
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(":", window, cx));
        vcx.run_until_parked();
        let bounds = vcx.debug_bounds("quick-input").expect("quick-input laid out");
        assert_eq!(f32::from(bounds.origin.y), 6.0, "quick input top must be 6 logical px");
        assert_eq!(
            wb.read_with(vcx, |wb, _| wb.quick_items().iter().map(|i| i.label.clone()).collect::<Vec<_>>()),
            vec!["Open a text editor first to go to a line or an offset.".to_string()],
        );
        assert_eq!(wb.read_with(vcx, |wb, _| wb.quick_focus()), Some(0));
        assert!(vcx.debug_bounds("quick-row:0").is_some(), "prompt must render as a list row");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.quick_focus().is_some()), "Enter on prompt row must do nothing");

        // With an active 100-line editor: ":" shows prompt as active list row, and accepting a line always centres it.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("many.txt");
        let content: String = (1..=100).map(|i| format!("line {i:03}\n")).collect();
        std::fs::write(&path, &content).unwrap();
        wb.update_in(vcx, |wb, window, cx| {
            wb.open_path(path.clone(), false, window, cx);
            wb.open_quick(":", window, cx);
        });
        vcx.run_until_parked();
        assert_eq!(
            wb.read_with(vcx, |wb, _| wb.quick_items().iter().map(|i| i.label.clone()).collect::<Vec<_>>()),
            vec!["Type a line number to go to (from 1 to 101).".to_string()],
        );
        assert!(vcx.debug_bounds("quick-row:0").is_some());
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.quick_focus().is_some()), "Enter with no line number must do nothing");

        vcx.simulate_keystrokes("5 0");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        let (scroll_50, line_h, viewport_h) = wb.read_with(vcx, |wb, cx| {
            let v = wb.area.active_view().unwrap().read(cx);
            (v.scroll_y(), v.font_line_height(), f32::from(v.editor_bounds().size.height))
        });
        let y_50 = 49.0 * line_h - scroll_50;
        assert!(
            y_50 >= viewport_h / 3.0 && y_50 <= 2.0 * viewport_h / 3.0,
            "Go to Line must centre target line, got y={y_50} in viewport_h={viewport_h}",
        );

        // Even a nearby visible line (54) is re-centred by Go to Line.
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(":", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("5 4");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        let scroll_54 = wb.read_with(vcx, |wb, cx| wb.area.active_view().unwrap().read(cx).scroll_y());
        assert!(scroll_54 > scroll_50, "Go to Line must always re-centre even for visible lines");
    }
}
