//! Search across files side-bar view.
use crate::app::{Workbench, keystroke_name};
use crate::colors::color;
use crate::editor_area::TabContent;
use crate::editor_view::EditorView;
use crate::file_icons;
use crate::icons::icon;
use crate::layout::LIST_ROW_HEIGHT;
use crate::scale::ui_scale;
use crate::settings::{DEFAULT_WORD_SEPARATORS, FindSettings, SearchSettings};
use crate::text_input::{TextInput, TextInputEvent};
use edoctsur_editor::{col_len, col_to_byte};
use edoctsur_search::{FileMatch, Matcher, ReplacePattern, SearchStats, TextQuery, find_in_buffer, find_in_line, search};
use edoctsur_text::{Buffer, Edit, Position, Range, save_atomic};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, PromptButton,
    PromptLevel, Render, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, StyledText, Subscription, Task, TextRun,
    UniformListScrollHandle, Window, div, font, prelude::*, px, uniform_list,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

// source: .cache/code-oss/src/vs/workbench/contrib/search/browser/media/searchview.css and searchWidget.ts
const WIDGET_MARGIN_LEFT: f32 = 2.0;
const WIDGET_MARGIN_RIGHT: f32 = 12.0;
const WIDGET_PAD_Y: f32 = 6.0;
const TOGGLE_REPLACE_WIDTH: f32 = 16.0;
const INPUT_HEIGHT: f32 = 26.0;
const DETAILS_INPUT_HEIGHT: f32 = 25.0;
const REPLACE_MARGIN_TOP: f32 = 6.0;
const MATCH_INDENT: f32 = 22.0;
const ICON_SIZE: f32 = 16.0;
const FONT_SIZE: f32 = 12.0;
const DETAILS_LABEL_SIZE: f32 = 11.0;
const BORDER: f32 = 1.0;

// source: .cache/code-oss/src/vs/workbench/contrib/search/browser/searchView.ts
const NO_RESULTS_MSG: &str = "No results found. Review your configured exclusions and check your gitignore files";
const LIMIT_MSG: &str = "The result set only contains a subset of all matches. Be more specific in your search to narrow down the results.";
// source: .cache/code-oss/src/vs/workbench/contrib/search/browser/searchTreeModel/match.ts
const MAX_PREVIEW_CHARS: usize = 250;
const BEFORE_PREVIEW_CHARS: usize = 26;

#[derive(Clone, Debug, PartialEq, Eq)]
enum SearchRow {
    File { path: PathBuf, count: usize, expanded: bool },
    Match { path: PathBuf, range: Range, before: String, inside: String, after: String },
}

pub struct SearchViewState {
    pub query: TextQuery,
    pub results: Vec<FileMatch>,
    pub stats: Option<SearchStats>,
    pub error: Option<String>,
    pub replace_visible: bool,
    pub details_visible: bool,
    pub(crate) search_input: Entity<TextInput>,
    pub(crate) replace_input: Entity<TextInput>,
    pub(crate) include_input: Entity<TextInput>,
    pub(crate) exclude_input: Entity<TextInput>,
    collapsed: HashSet<PathBuf>,
    rows: Vec<SearchRow>,
    selected: Option<usize>,
    hover_row: Option<usize>,
    status_message: Option<String>,
    scroll: UniformListScrollHandle,
    cancel: Arc<AtomicBool>,
    debounce_task: Option<Task<()>>,
    search_task: Option<Task<()>>,
    pub(crate) search_count: usize,
    _subs: Vec<Subscription>,
}

struct SearchTooltip(SharedString);

impl Render for SearchTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        div()
            .px(px(6.0 * s))
            .py(px(3.0 * s))
            .bg(color(cx, "editorWidget.background"))
            .text_color(color(cx, "editorWidget.foreground"))
            .border(px(BORDER))
            .border_color(color(cx, "widget.border"))
            .rounded(px(3.0 * s))
            .font_family("Segoe UI")
            .text_size(px(FONT_SIZE * s))
            .child(self.0.clone())
    }
}

fn tooltip(label: &'static str) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    move |_, cx| cx.new(|_| SearchTooltip(label.into())).into()
}

fn split_globs(raw: &str) -> Vec<String> {
    raw.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

// source: .cache/code-oss/src/vs/workbench/contrib/search/browser/searchView.ts
fn replace_all_confirm_message(occurrences: usize, files: usize, replace_value: &str) -> String {
    let occ = if occurrences == 1 { "occurrence" } else { "occurrences" };
    let file = if files == 1 { "file" } else { "files" };
    if replace_value.is_empty() {
        format!("Replace {occurrences} {occ} across {files} {file}?")
    } else {
        format!("Replace {occurrences} {occ} across {files} {file} with '{replace_value}'?")
    }
}

fn after_replace_all_message(occurrences: usize, files: usize, replace_value: &str) -> String {
    let occ = if occurrences == 1 { "occurrence" } else { "occurrences" };
    let file = if files == 1 { "file" } else { "files" };
    if replace_value.is_empty() {
        format!("Replaced {occurrences} {occ} across {files} {file}.")
    } else {
        format!("Replaced {occurrences} {occ} across {files} {file} with '{replace_value}'.")
    }
}

// source: .cache/code-oss/src/vs/base/common/strings.ts (lcut)
fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn lcut(text: &str, n: usize, prefix: &str) -> String {
    let trimmed = text.trim_start();
    let total = col_len(trimmed) as usize;
    if total < n {
        return trimmed.to_string();
    }

    let mut cut_byte = 0usize;
    let mut col = 0usize;
    let mut prev_word = false;
    for (byte_idx, c) in trimmed.char_indices() {
        let curr_word = is_word_char(c);
        if prev_word != curr_word {
            if total - col < n {
                break;
            }
            cut_byte = byte_idx;
        }
        col += c.len_utf16();
        prev_word = curr_word;
    }
    if col == total && prev_word && n == 0 {
        cut_byte = trimmed.len();
    }

    if cut_byte == 0 {
        return trimmed.to_string();
    }
    format!("{prefix}{}", trimmed[cut_byte..].trim_start())
}

fn take_utf16(s: &str, max_units: usize) -> &str {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        let next = units + c.len_utf16();
        if next > max_units {
            return &s[..i];
        }
        units = next;
    }
    s
}

// source: .cache/code-oss/src/vs/workbench/contrib/search/browser/searchTreeModel/match.ts (MatchImpl.preview)
fn match_preview(line: &str, cols: &std::ops::Range<u32>) -> (String, String, String) {
    let start_byte = col_to_byte(line, cols.start).min(line.len());
    let end_byte = col_to_byte(line, cols.end).clamp(start_byte, line.len());
    let before = lcut(&line[..start_byte], BEFORE_PREVIEW_CHARS, "…");
    let mut remaining = MAX_PREVIEW_CHARS.saturating_sub(col_len(&before) as usize);
    let inside = take_utf16(&line[start_byte..end_byte], remaining).to_string();
    remaining = remaining.saturating_sub(col_len(&inside) as usize);
    let after = take_utf16(&line[end_byte..], remaining).to_string();
    (before, inside, after)
}

fn build_rows(results: &[FileMatch], collapsed: &HashSet<PathBuf>) -> Vec<SearchRow> {
    let mut rows = Vec::new();
    for file in results {
        let count: usize = file.matches.iter().map(|m| m.ranges.len()).sum();
        let expanded = !collapsed.contains(&file.path);
        rows.push(SearchRow::File { path: file.path.clone(), count, expanded });
        if !expanded {
            continue;
        }
        for lm in &file.matches {
            let line = lm.preview.as_str();
            for cols in &lm.ranges {
                let (before, inside, after) = match_preview(line, cols);
                let range = Range {
                    start: Position { line: lm.line, column: cols.start },
                    end: Position { line: lm.line, column: cols.end },
                };
                rows.push(SearchRow::Match { path: file.path.clone(), range, before, inside, after });
            }
        }
    }
    rows
}

impl SearchViewState {
    pub fn new(cx: &mut Context<Workbench>) -> Self {
        let search_input = cx.new(|cx| TextInput::new("Search", cx));
        let replace_input = cx.new(|cx| TextInput::new("Replace", cx));
        let include_input = cx.new(|cx| TextInput::new("files to include", cx));
        let exclude_input = cx.new(|cx| TextInput::new("files to exclude", cx));

        let sub_search = cx.subscribe(&search_input, |wb, input, _: &TextInputEvent, cx| {
            wb.search.query.pattern = input.read(cx).text();
            wb.search.on_input_changed(cx);
        });
        let sub_include = cx.subscribe(&include_input, |wb, _, _: &TextInputEvent, cx| {
            if !wb.search.query.pattern.is_empty() {
                wb.search.on_input_changed(cx);
            }
        });
        let sub_exclude = cx.subscribe(&exclude_input, |wb, _, _: &TextInputEvent, cx| {
            if !wb.search.query.pattern.is_empty() {
                wb.search.on_input_changed(cx);
            }
        });

        Self {
            query: TextQuery::default(),
            results: Vec::new(),
            stats: None,
            error: None,
            replace_visible: false,
            details_visible: false,
            search_input,
            replace_input,
            include_input,
            exclude_input,
            collapsed: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            hover_row: None,
            status_message: None,
            scroll: UniformListScrollHandle::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            debounce_task: None,
            search_task: None,
            search_count: 0,
            _subs: vec![sub_search, sub_include, sub_exclude],
        }
    }

    fn on_input_changed(&mut self, cx: &mut Context<Workbench>) {
        self.status_message = None;
        if self.query.pattern.is_empty() {
            self.cancel.store(true, Ordering::Relaxed);
            self.debounce_task = None;
            self.search_task = None;
            self.results.clear();
            self.stats = None;
            self.error = None;
            self.rows.clear();
            self.selected = None;
            self.search_input.update(cx, |i, cx| i.set_error(false, cx));
            cx.notify();
            return;
        }
        let settings = cx.try_global::<SearchSettings>().cloned().unwrap_or_default();
        if !settings.search_on_type {
            return;
        }
        let delay = Duration::from_millis(settings.search_on_type_debounce);
        self.debounce_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |wb, cx| wb.search.start(cx)).ok();
        }));
    }

    fn compile_matcher(&self, cx: &App) -> Result<Matcher, String> {
        let settings = cx.try_global::<SearchSettings>().cloned().unwrap_or_default();
        let word_seps = cx
            .try_global::<FindSettings>()
            .map(|s| s.word_separators.clone())
            .unwrap_or_else(|| DEFAULT_WORD_SEPARATORS.to_string());
        let mut effective = self.query.clone();
        if settings.smart_case && !effective.match_case && effective.pattern.chars().any(char::is_uppercase) {
            effective.match_case = true;
        }
        effective.compile(&word_seps)
    }

    /// Cancels any previous search and starts a new one with the current query and options.
    pub fn start(&mut self, cx: &mut Context<Workbench>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.debounce_task = None;
        self.search_task = None;
        self.status_message = None;

        if self.query.pattern.is_empty() {
            self.results.clear();
            self.stats = None;
            self.error = None;
            self.rows.clear();
            self.selected = None;
            self.hover_row = None;
            self.search_input.update(cx, |i, cx| i.set_error(false, cx));
            cx.notify();
            return;
        }

        let settings = cx.try_global::<SearchSettings>().cloned().unwrap_or_default();
        let matcher = match self.compile_matcher(cx) {
            Ok(m) => {
                self.error = None;
                self.search_input.update(cx, |i, cx| i.set_error(false, cx));
                m
            }
            Err(err) => {
                self.error = Some(err);
                self.results.clear();
                self.stats = None;
                self.rows.clear();
                self.selected = None;
                self.search_input.update(cx, |i, cx| i.set_error(true, cx));
                cx.notify();
                return;
            }
        };

        let mut opts = settings.search_options();
        opts.includes = split_globs(&self.include_input.read(cx).text());
        opts.excludes = split_globs(&self.exclude_input.read(cx).text());

        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.search_count += 1;

        self.search_task = Some(cx.spawn(async move |this, cx| {
            let Ok((root, overrides)) = this.read_with(cx, |wb, cx| (wb.folder.clone(), wb.dirty_overrides(cx))) else {
                return;
            };
            let Some(root) = root else {
                this.update(cx, |wb, cx| {
                    wb.search.results.clear();
                    wb.search.stats = Some(SearchStats::default());
                    wb.search.rows.clear();
                    wb.search.selected = None;
                    cx.notify();
                })
                .ok();
                return;
            };

            let cancel_bg = cancel.clone();
            let (found, stats) = cx
                .background_spawn(async move {
                    let mut found = Vec::new();
                    let stats = search(&root, &matcher, &opts, &overrides, &cancel_bg, |fm| found.push(fm));
                    (found, stats)
                })
                .await;

            if cancel.load(Ordering::Relaxed) {
                return;
            }
            this.update(cx, |wb, cx| {
                let keep: HashSet<&PathBuf> = found.iter().map(|f| &f.path).collect();
                wb.search.collapsed.retain(|p| keep.contains(p));
                wb.search.rows = build_rows(&found, &wb.search.collapsed);
                wb.search.results = found;
                wb.search.stats = Some(stats);
                wb.search.selected = None;
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn clear(&mut self, cx: &mut Context<Workbench>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.debounce_task = None;
        self.search_task = None;
        self.query.pattern.clear();
        self.search_input.update(cx, |i, cx| {
            i.set_text("", cx);
            i.set_error(false, cx);
        });
        self.results.clear();
        self.stats = None;
        self.error = None;
        self.collapsed.clear();
        self.rows.clear();
        self.selected = None;
        self.hover_row = None;
        self.status_message = None;
        cx.notify();
    }

    pub fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        if self.results.is_empty() || self.error.is_some() || self.query.pattern.is_empty() {
            return;
        }
        if self.compile_matcher(cx).is_err() {
            return;
        }
        let file_count = self.results.len();
        let occurrences: usize = self.results.iter().flat_map(|f| &f.matches).map(|m| m.ranges.len()).sum();
        if occurrences == 0 {
            return;
        }
        let replace_text = self.replace_input.read(cx).text();
        let msg = replace_all_confirm_message(occurrences, file_count, &replace_text);
        let rx = window.prompt(
            PromptLevel::Warning,
            &msg,
            None,
            &[PromptButton::ok("Replace"), PromptButton::cancel("Cancel")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if matches!(rx.await, Ok(0)) {
                this.update_in(cx, |wb, _, cx| wb.perform_replace_all(cx)).ok();
            }
        })
        .detach();
    }

    pub fn replace_file(&mut self, path: &Path, cx: &mut Context<Workbench>) {
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            this.update(cx, |wb, cx| wb.perform_replace_file(&path, cx)).ok();
        })
        .detach();
    }

    pub fn replace_match(&mut self, path: &Path, line: u32, range: std::ops::Range<u32>, cx: &mut Context<Workbench>) {
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            this.update(cx, |wb, cx| wb.perform_replace_match(&path, line, range, cx)).ok();
        })
        .detach();
    }

    fn refresh_rows_and_stats(&mut self) {
        let limit_hit = self.stats.is_some_and(|s| s.limit_hit);
        let files = self.results.len();
        let results: usize = self.results.iter().flat_map(|f| &f.matches).map(|m| m.ranges.len()).sum();
        self.stats = Some(SearchStats { files, results, limit_hit });
        self.rows = build_rows(&self.results, &self.collapsed);
        if self.selected.is_some_and(|i| i >= self.rows.len()) {
            self.selected = None;
        }
        if self.hover_row.is_some_and(|i| i >= self.rows.len()) {
            self.hover_row = None;
        }
    }

    pub fn collapse_all(&mut self, cx: &mut Context<Workbench>) {
        for f in &self.results {
            self.collapsed.insert(f.path.clone());
        }
        self.rows = build_rows(&self.results, &self.collapsed);
        self.selected = None;
        cx.notify();
    }

    pub fn summary_message(&self) -> Option<String> {
        if let Some(msg) = &self.status_message {
            return Some(msg.clone());
        }
        if self.error.is_some() || self.query.pattern.is_empty() {
            return None;
        }
        let stats = self.stats?;
        if stats.results == 0 {
            return Some(NO_RESULTS_MSG.to_string());
        }
        Some(match (stats.results, stats.files) {
            (1, 1) => "1 result in 1 file".to_string(),
            (1, f) => format!("1 result in {f} files"),
            (r, 1) => format!("{r} results in 1 file"),
            (r, f) => format!("{r} results in {f} files"),
        })
    }

    pub fn limit_message(&self) -> Option<&'static str> {
        self.stats.filter(|s| s.limit_hit).map(|_| LIMIT_MSG)
    }

    fn toggle_case(&mut self, cx: &mut Context<Workbench>) {
        self.query.match_case = !self.query.match_case;
        self.start(cx);
    }

    fn toggle_whole_word(&mut self, cx: &mut Context<Workbench>) {
        self.query.whole_word = !self.query.whole_word;
        self.start(cx);
    }

    fn toggle_regex(&mut self, cx: &mut Context<Workbench>) {
        self.query.is_regex = !self.query.is_regex;
        self.start(cx);
    }
}

impl Workbench {
    /// Open dirty editors mapped by path relative to the workspace folder root.
    pub(crate) fn dirty_overrides(&self, cx: &App) -> HashMap<PathBuf, String> {
        let Some(root) = self.folder.as_deref() else { return HashMap::new() };
        let mut overrides = HashMap::new();
        for content in self.area.content.values() {
            if let TabContent::Text(view) = content {
                let v = view.read(cx);
                if v.state.buffer.is_dirty()
                    && let Some(path) = v.path.as_deref()
                    && let Ok(rel) = path.strip_prefix(root)
                {
                    overrides.insert(rel.to_path_buf(), v.full_text());
                }
            }
        }
        overrides
    }

    fn open_editor_for(&self, rel: &Path, cx: &App) -> Option<Entity<EditorView>> {
        let root = self.folder.as_deref()?;
        self.area.content.values().find_map(|content| {
            let TabContent::Text(view) = content else { return None };
            let path = view.read(cx).path.as_deref()?;
            (path.strip_prefix(root).ok() == Some(rel)).then(|| view.clone())
        })
    }

    fn replace_in_file(&mut self, rel: &Path, matcher: &Matcher, pattern: &ReplacePattern, cx: &mut Context<Self>) -> usize {
        if let Some(view) = self.open_editor_for(rel, cx) {
            let count = view.update(cx, |v, cx| {
                let matches = find_in_buffer(&v.state.buffer, matcher, None, usize::MAX);
                let edits: Vec<Edit> = matches
                    .into_iter()
                    .map(|range| {
                        let matched = v.state.buffer.text_in(range);
                        Edit { range, text: pattern.expand(matcher, &matched) }
                    })
                    .collect();
                if edits.is_empty() {
                    return 0;
                }
                let n = edits.len();
                v.state.apply_edits(&edits, false);
                v.edited(cx);
                n
            });
            if count > 0 {
                self.sync_dirty(cx);
            }
            return count;
        }

        let Some(root) = self.folder.as_deref() else { return 0 };
        let full = root.join(rel);
        let Ok(bytes) = std::fs::read(&full) else { return 0 };
        let Ok(mut buf) = Buffer::from_bytes(&bytes) else { return 0 };
        let matches = find_in_buffer(&buf, matcher, None, usize::MAX);
        let edits: Vec<Edit> = matches
            .into_iter()
            .map(|range| {
                let matched = buf.text_in(range);
                Edit { range, text: pattern.expand(matcher, &matched) }
            })
            .collect();
        if edits.is_empty() {
            return 0;
        }
        buf.apply(&edits, false);
        if save_atomic(&full, &buf.to_bytes()).is_ok() { edits.len() } else { 0 }
    }

    fn perform_replace_all(&mut self, cx: &mut Context<Self>) {
        let Ok(matcher) = self.search.compile_matcher(cx) else { return };
        let replace_text = self.search.replace_input.read(cx).text();
        let pattern = ReplacePattern::parse(&replace_text, self.search.query.is_regex);
        let paths: Vec<PathBuf> = self.search.results.iter().map(|f| f.path.clone()).collect();
        let mut replaced_occurrences = 0usize;
        let mut replaced_files = 0usize;
        for rel in &paths {
            let n = self.replace_in_file(rel, &matcher, &pattern, cx);
            if n > 0 {
                replaced_occurrences += n;
                replaced_files += 1;
            }
        }
        self.search.results.clear();
        self.search.collapsed.clear();
        self.search.rows.clear();
        self.search.selected = None;
        self.search.hover_row = None;
        self.search.stats = None;
        self.search.status_message = Some(after_replace_all_message(replaced_occurrences, replaced_files, &replace_text));
        cx.notify();
    }

    fn perform_replace_file(&mut self, rel: &Path, cx: &mut Context<Self>) {
        let Ok(matcher) = self.search.compile_matcher(cx) else { return };
        let replace_text = self.search.replace_input.read(cx).text();
        let pattern = ReplacePattern::parse(&replace_text, self.search.query.is_regex);
        self.replace_in_file(rel, &matcher, &pattern, cx);
        self.search.results.retain(|f| f.path != rel);
        self.search.collapsed.remove(rel);
        self.search.refresh_rows_and_stats();
        cx.notify();
    }

    fn perform_replace_match(&mut self, rel: &Path, line: u32, cols: std::ops::Range<u32>, cx: &mut Context<Self>) {
        let Ok(matcher) = self.search.compile_matcher(cx) else { return };
        let replace_text = self.search.replace_input.read(cx).text();
        let pattern = ReplacePattern::parse(&replace_text, self.search.query.is_regex);
        let range = Range {
            start: Position { line, column: cols.start },
            end: Position { line, column: cols.end },
        };

        let replacement = if let Some(view) = self.open_editor_for(rel, cx) {
            let rep = view.update(cx, |v, cx| {
                if line >= v.state.buffer.line_count() || !find_in_line(&v.state.buffer.line(line), &matcher).contains(&cols) {
                    return None;
                }
                let matched = v.state.buffer.text_in(range);
                let text = pattern.expand(&matcher, &matched);
                v.state.apply_edits(&[Edit { range, text: text.clone() }], false);
                v.edited(cx);
                Some(text)
            });
            if rep.is_some() {
                self.sync_dirty(cx);
            }
            rep
        } else {
            let Some(root) = self.folder.as_deref() else { return };
            let full = root.join(rel);
            let Ok(bytes) = std::fs::read(&full) else { return };
            let Ok(mut buf) = Buffer::from_bytes(&bytes) else { return };
            if line >= buf.line_count() || !find_in_line(&buf.line(line), &matcher).contains(&cols) {
                None
            } else {
                let matched = buf.text_in(range);
                let text = pattern.expand(&matcher, &matched);
                buf.apply(&[Edit { range, text: text.clone() }], false);
                save_atomic(&full, &buf.to_bytes()).ok().map(|()| text)
            }
        };

        if let Some(file) = self.search.results.iter_mut().find(|f| f.path == rel) {
            if let Some(lm) = file.matches.iter_mut().find(|m| m.line == line)
                && let Some(pos) = lm.ranges.iter().position(|r| *r == cols)
            {
                lm.ranges.remove(pos);
                if let Some(rep) = replacement.as_deref()
                    && !rep.contains('\n')
                {
                    let s = col_to_byte(&lm.preview, cols.start);
                    let e = col_to_byte(&lm.preview, cols.end);
                    if s <= e && e <= lm.preview.len() {
                        lm.preview.replace_range(s..e, rep);
                    }
                    let delta = col_len(rep) as isize - (cols.end - cols.start) as isize;
                    for r in &mut lm.ranges {
                        if r.start >= cols.end {
                            r.start = (r.start as isize + delta).max(0) as u32;
                            r.end = (r.end as isize + delta).max(0) as u32;
                        }
                    }
                }
            }
            file.matches.retain(|m| !m.ranges.is_empty());
        }
        self.search.results.retain(|f| !f.matches.is_empty());
        self.search.refresh_rows_and_stats();
        cx.notify();
    }

    pub fn focus_search(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.activity = 1;
        self.show_references = false;
        self.layout.sidebar_visible = true;
        if replace {
            self.search.replace_visible = true;
        }
        let seed = self.area.active_view().and_then(|v| {
            let view = v.read(cx);
            let p = view.state.primary();
            (!p.is_empty() && p.start().line == p.end().line).then(|| view.state.buffer.text_in(p.range()))
        });
        if let Some(s) = seed {
            self.search.query.pattern = s.clone();
            self.search.search_input.update(cx, |i, cx| i.set_text(&s, cx));
            self.search.start(cx);
        } else {
            self.search.search_input.update(cx, |i, cx| i.select_all(cx));
        }
        let target = if replace && !self.search.query.pattern.is_empty() {
            self.search.replace_input.focus_handle(cx)
        } else {
            self.search.search_input.focus_handle(cx)
        };
        window.focus(&target, cx);
        cx.notify();
    }

    fn on_search_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match keystroke_name(&ev.keystroke).as_str() {
            "enter" => {
                self.search.start(cx);
                cx.stop_propagation();
            }
            "ctrl-alt-enter" => {
                self.search.replace_all(window, cx);
                cx.stop_propagation();
            }
            "alt-c" => {
                self.search.toggle_case(cx);
                cx.stop_propagation();
            }
            "alt-w" => {
                self.search.toggle_whole_word(cx);
                cx.stop_propagation();
            }
            "alt-r" => {
                self.search.toggle_regex(cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn search_activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.search.selected = Some(i);
        match self.search.rows.get(i).cloned() {
            Some(SearchRow::File { path, .. }) => {
                if !self.search.collapsed.remove(&path) {
                    self.search.collapsed.insert(path);
                }
                self.search.rows = build_rows(&self.search.results, &self.search.collapsed);
                cx.notify();
            }
            Some(SearchRow::Match { path, range, .. }) => {
                let full = self.folder.as_ref().map(|r| r.join(&path)).unwrap_or(path);
                self.open_at(full, range, window, cx);
                cx.notify();
            }
            None => {}
        }
    }

    pub(crate) fn render_search_title_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let fg = color(cx, "sideBarTitle.foreground");
        let hover = color(cx, "toolbar.hoverBackground");
        let btn = |id: &'static str, glyph: &'static str, tip: &'static str| {
            div()
                .id(id)
                .w(px(22.0 * s))
                .h(px(22.0 * s))
                .rounded(px(4.0 * s))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |st| st.bg(hover))
                .tooltip(tooltip(tip))
                .child(icon(glyph, ICON_SIZE * s, fg))
        };
        div()
            .ml_auto()
            .pr(px(8.0 * s))
            .flex()
            .items_center()
            .gap(px(2.0 * s))
            .child(btn("search-refresh", "refresh", "Refresh").on_click(cx.listener(|wb, _, _, cx| wb.search.start(cx))))
            .child(btn("search-clear", "clear-all", "Clear Search Results").on_click(cx.listener(|wb, _, _, cx| wb.search.clear(cx))))
            .child(btn("search-collapse", "collapse-all", "Collapse All").on_click(cx.listener(|wb, _, _, cx| wb.search.collapse_all(cx))))
    }

    pub(crate) fn render_search_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let fg = color(cx, "sideBar.foreground");
        let hover = color(cx, "toolbar.hoverBackground");
        let info_fg = color(cx, "search.resultsInfoForeground");

        let toggle_icon = |id: &'static str, glyph: &'static str, active: bool, tip: &'static str, on_click: fn(&mut SearchViewState, &mut Context<Workbench>)| {
            let active_bg = color(cx, "inputOption.activeBackground");
            let active_border = color(cx, "inputOption.activeBorder");
            let active_fg = color(cx, "inputOption.activeForeground");
            let icon_fg = if active { active_fg } else { fg };
            div()
                .id(id)
                .w(px(20.0 * s))
                .h(px(20.0 * s))
                .rounded(px(3.0 * s))
                .border(px(BORDER))
                .border_color(if active { active_border } else { gpui::transparent_black() })
                .when(active, |d| d.bg(active_bg))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .tooltip(tooltip(tip))
                .on_click(cx.listener(move |wb, _, _, cx| on_click(&mut wb.search, cx)))
                .child(icon(glyph, ICON_SIZE * s, icon_fg))
        };

        let search_box = div()
            .relative()
            .w_full()
            .h(px(INPUT_HEIGHT * s))
            .child(self.search.search_input.clone())
            .child(
                div()
                    .absolute()
                    .right(px(2.0 * s))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .gap(px(1.0 * s))
                    .child(toggle_icon("search-case", "case-sensitive", self.search.query.match_case, "Match Case (Alt+C)", SearchViewState::toggle_case))
                    .child(toggle_icon("search-word", "whole-word", self.search.query.whole_word, "Match Whole Word (Alt+W)", SearchViewState::toggle_whole_word))
                    .child(toggle_icon("search-regex", "regex", self.search.query.is_regex, "Use Regular Expression (Alt+R)", SearchViewState::toggle_regex)),
            );

        let can_replace = !self.search.results.is_empty() && self.search.error.is_none();
        let replace_box = self.search.replace_visible.then(|| {
            div()
                .mt(px(REPLACE_MARGIN_TOP * s))
                .w_full()
                .h(px(INPUT_HEIGHT * s))
                .flex()
                .items_center()
                .gap(px(4.0 * s))
                .child(div().flex_1().min_w_0().h_full().child(self.search.replace_input.clone()))
                .child(
                    div()
                        .id("search-replace-all")
                        .debug_selector(|| "search-replace-all".into())
                        .w(px(22.0 * s))
                        .h(px(22.0 * s))
                        .flex_none()
                        .rounded(px(4.0 * s))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(can_replace, |d| d.cursor_pointer().hover(move |st| st.bg(hover)))
                        .when(!can_replace, |d| d.opacity(0.4))
                        .tooltip(tooltip("Replace All (Ctrl+Alt+Enter)"))
                        .on_click(cx.listener(|wb, _, window, cx| wb.search.replace_all(window, cx)))
                        .child(icon("replace-all", ICON_SIZE * s, fg)),
                )
        });

        let toggle_replace = div()
            .id("search-toggle-replace")
            .w(px(TOGGLE_REPLACE_WIDTH * s))
            .rounded(px(2.0 * s))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |st| st.bg(hover))
            .tooltip(tooltip("Toggle Replace"))
            .on_click(cx.listener(|wb, _, _, cx| {
                wb.search.replace_visible = !wb.search.replace_visible;
                cx.notify();
            }))
            .child(icon(if self.search.replace_visible { "chevron-down" } else { "chevron-right" }, ICON_SIZE * s, fg));

        let details_toggle = div()
            .w_full()
            .h(px(16.0 * s))
            .flex()
            .justify_end()
            .child(
                div()
                    .id("search-toggle-details")
                    .w(px(25.0 * s))
                    .h(px(16.0 * s))
                    .rounded(px(2.0 * s))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |st| st.bg(hover))
                    .tooltip(tooltip("Toggle Search Details"))
                    .on_click(cx.listener(|wb, _, _, cx| {
                        wb.search.details_visible = !wb.search.details_visible;
                        cx.notify();
                    }))
                    .child(icon("ellipsis", ICON_SIZE * s, fg)),
            );

        let details_fields = self.search.details_visible.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.0 * s))
                .pb(px(4.0 * s))
                .child(div().pt(px(4.0 * s)).text_size(px(DETAILS_LABEL_SIZE * s)).child("files to include"))
                .child(div().w_full().h(px(DETAILS_INPUT_HEIGHT * s)).child(self.search.include_input.clone()))
                .child(div().pt(px(4.0 * s)).text_size(px(DETAILS_LABEL_SIZE * s)).child("files to exclude"))
                .child(div().w_full().h(px(DETAILS_INPUT_HEIGHT * s)).child(self.search.exclude_input.clone()))
        });

        let error_banner = self.search.error.as_ref().map(|msg| {
            div()
                .mx(px(12.0 * s))
                .mb(px(6.0 * s))
                .px(px(6.0 * s))
                .py(px(4.0 * s))
                .bg(color(cx, "inputValidation.errorBackground"))
                .text_color(color(cx, "inputValidation.errorForeground"))
                .border(px(BORDER))
                .border_color(color(cx, "inputValidation.errorBorder"))
                .text_size(px(FONT_SIZE * s))
                .child(msg.clone())
        });

        let summary_el = self.search.summary_message().map(|msg| {
            div()
                .debug_selector(|| "search-summary".into())
                .px(px(18.0 * s))
                .pb(px(6.0 * s))
                .text_size(px(FONT_SIZE * s))
                .text_color(info_fg)
                .child(msg)
        });

        let limit_el = self.search.limit_message().map(|msg| {
            div()
                .debug_selector(|| "search-limit-message".into())
                .px(px(18.0 * s))
                .pb(px(6.0 * s))
                .text_size(px(FONT_SIZE * s))
                .text_color(info_fg)
                .child(msg)
        });

        let count = self.search.rows.len();
        let scroll = self.search.scroll.clone();
        if let Some(i) = self.search.selected {
            scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        }

        div()
            .id("search-view")
            .debug_selector(|| "search-view".into())
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::on_search_key_down))
            .child(
                div()
                    .ml(px(WIDGET_MARGIN_LEFT * s))
                    .mr(px(WIDGET_MARGIN_RIGHT * s))
                    .py(px(WIDGET_PAD_Y * s))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_stretch()
                            .child(toggle_replace)
                            .child(
                                div()
                                    .ml(px(2.0 * s))
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(search_box)
                                    .children(replace_box),
                            ),
                    )
                    .child(
                        div()
                            .ml(px((TOGGLE_REPLACE_WIDTH + 2.0) * s))
                            .flex()
                            .flex_col()
                            .child(details_toggle)
                            .children(details_fields),
                    ),
            )
            .children(error_banner)
            .children(summary_el)
            .children(limit_el)
            .child(
                div()
                    .id("search-results")
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "search-rows",
                            count,
                            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                range.map(|i| this.search_row(i, cx)).collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&scroll)
                        .size_full(),
                    ),
            )
    }

    fn search_row(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let selected = self.search.selected == Some(i);
        let hovered = self.search.hover_row == Some(i);
        let show_replace = self.search.replace_visible;
        let show_replace_icon = show_replace && (hovered || selected);
        let hover_bg = color(cx, "list.hoverBackground");
        let action_hover = color(cx, "toolbar.hoverBackground");
        let sel_bg = color(cx, "list.activeSelectionBackground");
        let sel_fg = color(cx, "list.activeSelectionForeground");
        let fg = color(cx, "foreground");
        let dim = color(cx, "descriptionForeground");
        let badge_bg = color(cx, "badge.background");
        let badge_fg = color(cx, "badge.foreground");
        let match_bg = color(cx, "editor.findMatchHighlightBackground");
        let row_fg = if selected { sel_fg } else { fg };

        let content = match &self.search.rows[i] {
            SearchRow::File { path, count, expanded } => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let dir = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let file_icon = file_icons::file_icon(cx, &name, row_fg);
                let has_icon = file_icon.is_some();
                let rel = path.clone();
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .min_w_0()
                    .pl(px(4.0 * s))
                    .child(
                        div()
                            .w(px(ICON_SIZE * s))
                            .h(px(ICON_SIZE * s))
                            .mr(px(4.0 * s))
                            .flex_none()
                            .child(icon(if *expanded { "chevron-down" } else { "chevron-right" }, ICON_SIZE * s, row_fg)),
                    )
                    .when_some(file_icon, |d, el| d.child(div().flex_none().child(el)))
                    .child(
                        div()
                            .debug_selector(move || format!("search-file-label:{i}"))
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .when(has_icon, |d| d.pl(px(6.0 * s)))
                            .child(
                                div()
                                    .debug_selector(move || format!("search-file-name:{i}"))
                                    .flex_none()
                                    .max_w_full()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(name),
                            )
                            .when(!dir.is_empty(), |d| {
                                d.child(
                                    div()
                                        .debug_selector(move || format!("search-file-dir:{i}"))
                                        .flex_1()
                                        .min_w_0()
                                        .ml(px(6.5 * s))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(13.0 * 0.9 * s))
                                        .opacity(0.7)
                                        .text_color(dim)
                                        .child(dir),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .pl(px(6.0 * s))
                            .mr(px(8.0 * s))
                            .flex()
                            .items_center()
                            .gap(px(4.0 * s))
                            .when(show_replace, |d| {
                                d.child(
                                    div()
                                        .id(("search-replace-file", i))
                                        .debug_selector(move || format!("search-replace-row:{i}"))
                                        .w(px(20.0 * s))
                                        .h(px(20.0 * s))
                                        .rounded(px(3.0 * s))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .when(show_replace_icon, |d| d.hover(move |st| st.bg(action_hover)))
                                        .tooltip(tooltip("Replace All"))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                        .on_click(cx.listener(move |this, _, _, cx| this.search.replace_file(&rel, cx)))
                                        .when(show_replace_icon, |d| d.child(icon("replace-all", ICON_SIZE * s, row_fg))),
                                )
                            })
                            .child(
                                div()
                                    .debug_selector(move || format!("search-badge:{i}"))
                                    .px(px(6.0 * s))
                                    .rounded_full()
                                    .bg(badge_bg)
                                    .text_color(badge_fg)
                                    .text_size(px(11.0 * s))
                                    .line_height(px(16.0 * s))
                                    .child(count.to_string()),
                            ),
                    )
                    .into_any_element()
            }
            SearchRow::Match { path, range, before, inside, after } => {
                let rel = path.clone();
                let line = range.start.line;
                let cols = range.start.column..range.end.column;
                let mut full = String::with_capacity(before.len() + inside.len() + after.len());
                let mut runs = Vec::new();
                let base_font = font("Segoe UI");
                let make_run = |len: usize, bg| TextRun {
                    len,
                    font: base_font.clone(),
                    color: row_fg,
                    background_color: bg,
                    underline: None,
                    strikethrough: None,
                };
                if !before.is_empty() {
                    full.push_str(before);
                    runs.push(make_run(before.len(), None));
                }
                if !inside.is_empty() {
                    full.push_str(inside);
                    runs.push(make_run(inside.len(), Some(match_bg)));
                }
                if !after.is_empty() {
                    full.push_str(after);
                    runs.push(make_run(after.len(), None));
                }
                let text_row = div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .mr(px(8.0 * s))
                    .child(StyledText::new(full).with_runs(runs));
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .min_w_0()
                    .pl(px(MATCH_INDENT * s))
                    .child(text_row)
                    .when(show_replace, |d| {
                        d.child(
                            div()
                                .id(("search-replace-match", i))
                                .debug_selector(move || format!("search-replace-row:{i}"))
                                .flex_none()
                                .mr(px(8.0 * s))
                                .w(px(20.0 * s))
                                .h(px(20.0 * s))
                                .rounded(px(3.0 * s))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .when(show_replace_icon, |d| d.hover(move |st| st.bg(action_hover)))
                                .tooltip(tooltip("Replace"))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| this.search.replace_match(&rel, line, cols.clone(), cx)))
                                .when(show_replace_icon, |d| d.child(icon("replace", ICON_SIZE * s, row_fg))),
                        )
                    })
                    .into_any_element()
            }
        };

        div()
            .w_full()
            .h(px(LIST_ROW_HEIGHT * s))
            .px(px(4.0 * s))
            .child(
                div()
                    .id(("search-row", i))
                    .debug_selector(move || format!("search-row:{i}"))
                    .size_full()
                    .rounded(px(4.0 * s))
                    .flex()
                    .items_center()
                    .when(selected, |d| d.bg(sel_bg).text_color(sel_fg))
                    .when(!selected, |d| d.hover(move |st| st.bg(hover_bg)))
                    .child(content)
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        if *over {
                            this.search.hover_row = Some(i);
                        } else if this.search.hover_row == Some(i) {
                            this.search.hover_row = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.search_activate(i, window, cx))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::settings::SearchSettings;
    use edoctsur_editor::Command;
    use edoctsur_theme::Theme;
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use std::path::Path;
    use std::time::Duration;

    fn boot<'a>(cx: &'a mut TestAppContext, dir: &Path) -> (Entity<Workbench>, &'a mut VisualTestContext) {
        let theme = Theme::load(
            &crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
        let folder = dir.to_path_buf();
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(Some(folder), window, cx));
        vcx.run_until_parked();
        (wb, vcx)
    }

    #[gpui::test]
    fn typing_searches_after_the_debounce(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "foo bar\n").unwrap();
        let (wb, vcx) = boot(cx, dir.path());

        wb.update_in(vcx, |wb, window, cx| wb.focus_search(false, window, cx));
        vcx.run_until_parked();

        vcx.simulate_keystrokes("f");
        vcx.background_executor.advance_clock(Duration::from_millis(100));
        vcx.simulate_keystrokes("o");
        vcx.background_executor.advance_clock(Duration::from_millis(100));
        vcx.simulate_keystrokes("o");
        vcx.background_executor.advance_clock(Duration::from_millis(299));
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.search.search_count), 0, "no search before 300ms after last key");

        vcx.background_executor.advance_clock(Duration::from_millis(1));
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.search.search_count), 1, "one search after debounce, not three");
        assert_eq!(wb.read_with(vcx, |wb, _| wb.search.results.len()), 1);
    }

    #[gpui::test]
    fn results_group_by_file_and_count(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "foo\nfoo foo\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "hello foo\n").unwrap();
        let (wb, vcx) = boot(cx, dir.path());

        wb.update_in(vcx, |wb, window, cx| wb.focus_search(false, window, cx));
        vcx.simulate_keystrokes("f o o");
        vcx.background_executor.advance_clock(Duration::from_millis(300));
        vcx.run_until_parked();

        let (counts, msg) = wb.read_with(vcx, |wb, _| {
            let counts: Vec<(String, usize)> = wb
                .search
                .results
                .iter()
                .map(|f| {
                    let name = f.path.to_string_lossy().into_owned();
                    let n = f.matches.iter().map(|m| m.ranges.len()).sum();
                    (name, n)
                })
                .collect();
            (counts, wb.search.summary_message())
        });
        assert_eq!(counts, vec![("a.txt".to_string(), 3), ("b.txt".to_string(), 1)]);
        assert_eq!(msg.as_deref(), Some("4 results in 2 files"));

        // Singular forms
        wb.update(vcx, |wb, _| {
            wb.search.stats = Some(SearchStats { files: 1, results: 1, limit_hit: false });
        });
        assert_eq!(wb.read_with(vcx, |wb, _| wb.search.summary_message()).as_deref(), Some("1 result in 1 file"));
        wb.update(vcx, |wb, _| {
            wb.search.stats = Some(SearchStats { files: 2, results: 1, limit_hit: false });
        });
        assert_eq!(wb.read_with(vcx, |wb, _| wb.search.summary_message()).as_deref(), Some("1 result in 2 files"));
        wb.update(vcx, |wb, _| {
            wb.search.stats = Some(SearchStats { files: 1, results: 3, limit_hit: false });
        });
        assert_eq!(wb.read_with(vcx, |wb, _| wb.search.summary_message()).as_deref(), Some("3 results in 1 file"));
    }

    #[gpui::test]
    fn dirty_editor_text_is_searched(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "old_word\n").unwrap();
        let (wb, vcx) = boot(cx, dir.path());

        wb.update_in(vcx, |wb, window, cx| {
            wb.open_path(path.clone(), false, window, cx);
            let view = wb.area.active_view().unwrap().clone();
            view.update(cx, |v, _| {
                v.state.exec(Command::SelectAll);
                v.state.exec(Command::Type("new_word\n".into()));
            });
            wb.focus_search(false, window, cx);
        });
        vcx.run_until_parked();

        // Search for new_word -> found
        wb.update(vcx, |wb, cx| {
            wb.search.query.pattern = "new_word".into();
            wb.search.start(cx);
        });
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.search.results.len()), 1);

        // Search for old_word -> not found
        wb.update(vcx, |wb, cx| {
            wb.search.query.pattern = "old_word".into();
            wb.search.start(cx);
        });
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.search.results.len()), 0);
    }

    #[gpui::test]
    fn click_opens_at_the_match(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("target.txt");
        std::fs::write(&path, "first line\nhello needle world\n").unwrap();
        let (wb, vcx) = boot(cx, dir.path());

        wb.update_in(vcx, |wb, window, cx| {
            wb.focus_search(false, window, cx);
            wb.search.query.pattern = "needle".into();
            wb.search.start(cx);
        });
        vcx.run_until_parked();

        // Row 0 is the file row ("target.txt"), row 1 is the match row ("hello needle world").
        let row = vcx.debug_bounds("search-row:1").expect("match row should be laid out");
        vcx.simulate_click(row.center(), Modifiers::none());
        vcx.run_until_parked();

        let (active, sel) = wb.read_with(vcx, |wb, cx| {
            let v = wb.area.active_view().unwrap().read(cx);
            let s = v.state.primary();
            (v.path.clone(), ((s.anchor.line, s.anchor.column), (s.head.line, s.head.column)))
        });
        assert_eq!(active, Some(path));
        assert_eq!(sel, ((1, 6), (1, 12)));
    }

    #[gpui::test]
    fn invalid_regex_shows_the_error(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "abc\n").unwrap();
        let (wb, vcx) = boot(cx, dir.path());

        wb.update_in(vcx, |wb, window, cx| {
            wb.focus_search(false, window, cx);
            wb.search.query.is_regex = true;
            wb.search.query.pattern = "(".into();
            wb.search.start(cx);
        });
        vcx.run_until_parked();

        let (err, results) = wb.read_with(vcx, |wb, _| (wb.search.error.clone(), wb.search.results.len()));
        assert!(err.is_some(), "invalid regex should set an error");
        assert_eq!(results, 0, "invalid regex should leave no results");
    }

    #[gpui::test]
    fn limit_message(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("many.txt"), "hit\n".repeat(10)).unwrap();
        cx.update(|cx| {
            cx.set_global(SearchSettings { max_results: 3, ..SearchSettings::default() });
        });
        let (wb, vcx) = boot(cx, dir.path());

        wb.update_in(vcx, |wb, window, cx| {
            wb.focus_search(false, window, cx);
            wb.search.query.pattern = "hit".into();
            wb.search.start(cx);
        });
        vcx.run_until_parked();

        let (stats, msg) = wb.read_with(vcx, |wb, _| (wb.search.stats, wb.search.limit_message()));
        assert_eq!(stats.map(|s| (s.results, s.limit_hit)), Some((3, true)));
        assert_eq!(
            msg,
            Some("The result set only contains a subset of all matches. Be more specific in your search to narrow down the results.")
        );
    }

    #[gpui::test]
    fn replace_all_asks_then_edits_open_and_closed_files(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let open_path = dir.path().join("open.txt");
        let closed_path = dir.path().join("closed.txt");
        std::fs::write(&open_path, "foo one foo\n").unwrap();
        std::fs::write(&closed_path, "foo two\n").unwrap();
        let (wb, vcx) = boot(cx, dir.path());

        wb.update_in(vcx, |wb, window, cx| {
            wb.open_path(open_path.clone(), false, window, cx);
            wb.focus_search(true, window, cx);
            wb.search.query.pattern = "foo".into();
            wb.search.replace_input.update(cx, |i, cx| i.set_text("bar", cx));
            wb.search.start(cx);
        });
        vcx.run_until_parked();

        wb.update_in(vcx, |wb, window, cx| wb.search.replace_all(window, cx));
        vcx.run_until_parked();

        let prompt = vcx.pending_prompt().expect("replace_all should open a confirm dialog");
        assert_eq!(prompt.0, "Replace 3 occurrences across 2 files with 'bar'?");

        vcx.simulate_prompt_answer("Replace");
        vcx.run_until_parked();

        // Open buffer edited in one undo step and stays unsaved.
        let (open_text, is_dirty) = wb.read_with(vcx, |wb, cx| {
            let v = wb.area.active_view().unwrap().read(cx);
            (v.full_text(), v.state.buffer.is_dirty())
        });
        assert_eq!(open_text, "bar one bar\n");
        assert!(is_dirty, "open buffer must stay unsaved");
        assert_eq!(std::fs::read_to_string(&open_path).unwrap(), "foo one foo\n");

        // One undo step reverts both matches in the open file.
        wb.update(vcx, |wb, cx| {
            let view = wb.area.active_view().unwrap().clone();
            view.update(cx, |v, _| {
                v.state.exec(Command::Undo);
            });
        });
        let undone = wb.read_with(vcx, |wb, cx| wb.area.active_view().unwrap().read(cx).full_text());
        assert_eq!(undone, "foo one foo\n");

        // Closed file rewritten on disk.
        assert_eq!(std::fs::read_to_string(&closed_path).unwrap(), "bar two\n");
        assert_eq!(
            wb.read_with(vcx, |wb, _| wb.search.summary_message()).as_deref(),
            Some("Replaced 3 occurrences across 2 files with 'bar'.")
        );
    }

    #[gpui::test]
    fn closed_file_changed_since_search_is_rematched(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "foo first\nfoo second\n").unwrap();
        let (wb, vcx) = boot(cx, dir.path());

        wb.update_in(vcx, |wb, window, cx| {
            wb.focus_search(true, window, cx);
            wb.search.query.pattern = "foo".into();
            wb.search.replace_input.update(cx, |i, cx| i.set_text("baz", cx));
            wb.search.start(cx);
        });
        vcx.run_until_parked();

        // Change file on disk after the search finished.
        std::fs::write(&path, "changed first\nfoo second\n").unwrap();

        wb.update_in(vcx, |wb, window, cx| wb.search.replace_all(window, cx));
        vcx.run_until_parked();
        vcx.simulate_prompt_answer("Replace");
        vcx.run_until_parked();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "changed first\nbaz second\n");
    }

    #[gpui::test]
    fn replace_keeps_crlf_and_bom(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crlf.txt");
        std::fs::write(&path, b"\xEF\xBB\xBFfoo\r\nfoo\r\n").unwrap();
        let (wb, vcx) = boot(cx, dir.path());

        wb.update_in(vcx, |wb, window, cx| {
            wb.focus_search(true, window, cx);
            wb.search.query.pattern = "foo".into();
            wb.search.replace_input.update(cx, |i, cx| i.set_text("qux", cx));
            wb.search.start(cx);
        });
        vcx.run_until_parked();

        wb.update_in(vcx, |wb, window, cx| wb.search.replace_all(window, cx));
        vcx.run_until_parked();
        vcx.simulate_prompt_answer("Replace");
        vcx.run_until_parked();

        assert_eq!(std::fs::read(&path).unwrap(), b"\xEF\xBB\xBFqux\r\nqux\r\n");
    }

    #[gpui::test]
    fn replace_one_match_and_one_file(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let a_path = dir.path().join("a.txt");
        let b_path = dir.path().join("b.txt");
        std::fs::write(&a_path, "foo 1\nfoo 2\n").unwrap();
        std::fs::write(&b_path, "foo 3\nfoo 4\n").unwrap();
        let (wb, vcx) = boot(cx, dir.path());

        wb.update_in(vcx, |wb, window, cx| {
            wb.focus_search(true, window, cx);
            wb.search.query.pattern = "foo".into();
            wb.search.replace_input.update(cx, |i, cx| i.set_text("bar", cx));
            wb.search.start(cx);
        });
        vcx.run_until_parked();

        // Rows: 0=a.txt, 1=foo 1, 2=foo 2, 3=b.txt, 4=foo 3, 5=foo 4.
        // Hover and click the replace button on match row 1 ("foo 1").
        let row1 = vcx.debug_bounds("search-row:1").expect("match row 1");
        vcx.simulate_mouse_move(row1.center(), None, Modifiers::none());
        vcx.run_until_parked();
        let btn1 = vcx.debug_bounds("search-replace-row:1").expect("match replace hover button");
        vcx.simulate_click(btn1.center(), Modifiers::none());
        vcx.run_until_parked();

        assert_eq!(std::fs::read_to_string(&a_path).unwrap(), "bar 1\nfoo 2\n");
        assert_eq!(std::fs::read_to_string(&b_path).unwrap(), "foo 3\nfoo 4\n");
        // Now rows: 0=a.txt, 1=foo 2, 2=b.txt, 3=foo 3, 4=foo 4.
        assert_eq!(wb.read_with(vcx, |wb, _| wb.search.rows.len()), 5);

        // Hover and click the replace button on file row 2 ("b.txt").
        let row2 = vcx.debug_bounds("search-row:2").expect("file row b.txt");
        vcx.simulate_mouse_move(row2.center(), None, Modifiers::none());
        vcx.run_until_parked();
        let btn2 = vcx.debug_bounds("search-replace-row:2").expect("file replace hover button");
        vcx.simulate_click(btn2.center(), Modifiers::none());
        vcx.run_until_parked();

        assert_eq!(std::fs::read_to_string(&b_path).unwrap(), "bar 3\nbar 4\n");
        // Now only a.txt and its remaining match row remain.
        assert_eq!(wb.read_with(vcx, |wb, _| wb.search.results.len()), 1);
        assert_eq!(wb.read_with(vcx, |wb, _| wb.search.rows.len()), 2);
    }

    #[gpui::test]
    fn regex_groups_expand(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let a_path = dir.path().join("a.txt");
        let b_path = dir.path().join("b.txt");
        std::fs::write(&a_path, "alice@example.com\n").unwrap();
        std::fs::write(&b_path, "bob@example.com\n").unwrap();
        let (wb, vcx) = boot(cx, dir.path());

        wb.update_in(vcx, |wb, window, cx| {
            wb.focus_search(true, window, cx);
            wb.search.query.is_regex = true;
            wb.search.query.pattern = r"(\w+)@".into();
            wb.search.replace_input.update(cx, |i, cx| i.set_text("$1 at", cx));
            wb.search.start(cx);
        });
        vcx.run_until_parked();

        wb.update_in(vcx, |wb, window, cx| wb.search.replace_all(window, cx));
        vcx.run_until_parked();
        vcx.simulate_prompt_answer("Replace");
        vcx.run_until_parked();

        assert_eq!(std::fs::read_to_string(&a_path).unwrap(), "alice atexample.com\n");
        assert_eq!(std::fs::read_to_string(&b_path).unwrap(), "bob atexample.com\n");
    }

    #[test]
    fn lcut_trims_and_cuts_at_word_boundary() {
        assert_eq!(lcut("    let x = foo", 26, "…"), "let x = foo");
        assert_eq!(
            lcut("aaaa bbbb cccc dddd eeee ffff gggg hhhh foo", 26, "…"),
            "…dddd eeee ffff gggg hhhh foo"
        );
        assert_eq!(lcut("foo bar", 4, "…"), "…bar");
        assert_eq!(lcut("foo bar", 5, "…"), "foo bar");
        assert_eq!(lcut("foo bar", 0, "…"), "…");
    }

    #[gpui::test]
    fn two_matches_on_one_line_yield_two_rows_with_lcut_before(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.txt");
        std::fs::write(&path, "foo aaaa bbbb cccc dddd eeee ffff gggg hhhh foo\n").unwrap();
        let (wb, vcx) = boot(cx, dir.path());

        wb.update_in(vcx, |wb, window, cx| {
            wb.focus_search(false, window, cx);
            wb.search.query.pattern = "foo".into();
            wb.search.start(cx);
        });
        vcx.run_until_parked();

        let rows = wb.read_with(vcx, |wb, _| wb.search.rows.clone());
        assert_eq!(rows.len(), 3, "1 file row + 2 match rows");
        assert_eq!(
            rows[0],
            SearchRow::File { path: PathBuf::from("long.txt"), count: 2, expanded: true }
        );
        assert_eq!(
            rows[1],
            SearchRow::Match {
                path: PathBuf::from("long.txt"),
                range: Range { start: Position { line: 0, column: 0 }, end: Position { line: 0, column: 3 } },
                before: String::new(),
                inside: "foo".into(),
                after: " aaaa bbbb cccc dddd eeee ffff gggg hhhh foo".into(),
            }
        );
        assert_eq!(
            rows[2],
            SearchRow::Match {
                path: PathBuf::from("long.txt"),
                range: Range { start: Position { line: 0, column: 44 }, end: Position { line: 0, column: 47 } },
                before: "…dddd eeee ffff gggg hhhh ".into(),
                inside: "foo".into(),
                after: String::new(),
            }
        );
    }

    #[gpui::test]
    fn long_filename_keeps_badge_inside_row(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("extensions").join("markdown-basics").join("syntaxes");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("markdown-latex-combined.tmLanguage.json"), "needle\n").unwrap();
        let (wb, vcx) = boot(cx, dir.path());

        wb.update_in(vcx, |wb, window, cx| {
            wb.focus_search(false, window, cx);
            wb.search.query.pattern = "needle".into();
            wb.search.start(cx);
        });
        vcx.run_until_parked();

        let row = vcx.debug_bounds("search-row:0").expect("file row should be laid out");
        let badge = vcx.debug_bounds("search-badge:0").expect("count badge should be laid out");
        assert!(badge.size.width > px(0.0), "badge must have positive width");
        assert!(
            badge.left() >= row.left() && badge.right() <= row.right(),
            "badge ({badge:?}) must stay inside file row ({row:?})",
        );
    }

    #[gpui::test]
    fn file_row_truncates_description_before_name(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        // Alphabetical order gives deterministic file row indices: 0 (huge), 2 (root), 4 (deep).
        let huge = dir.path().join("a");
        std::fs::create_dir_all(&huge).unwrap();
        std::fs::write(
            huge.join("extremely_long_filename_that_exceeds_the_entire_search_sidebar_width_by_far.rs"),
            "needle\n",
        )
        .unwrap();
        let medium = "medium_filename.rs";
        std::fs::write(dir.path().join(medium), "needle\n").unwrap();
        let deep = dir.path().join("z_very_long_folder_name").join("nested_directory_segment").join("another_level");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join(medium), "needle\n").unwrap();

        let (wb, vcx) = boot(cx, dir.path());
        wb.update_in(vcx, |wb, window, cx| {
            wb.focus_search(false, window, cx);
            wb.search.query.pattern = "needle".into();
            wb.search.start(cx);
        });
        vcx.run_until_parked();

        wb.read_with(vcx, |wb, _| {
            assert!(matches!(&wb.search.rows[0], SearchRow::File { path, .. } if path.to_string_lossy().contains("extremely_long_filename")));
            assert!(matches!(&wb.search.rows[2], SearchRow::File { path, .. } if path == Path::new(medium)));
            assert!(matches!(&wb.search.rows[4], SearchRow::File { path, .. } if path.to_string_lossy().contains("z_very_long_folder_name")));
        });

        // (a) Name + long folder: name keeps full width, description is narrower than its text.
        let root_name = vcx.debug_bounds("search-file-name:2").unwrap();
        let deep_name = vcx.debug_bounds("search-file-name:4").unwrap();
        let deep_dir = vcx.debug_bounds("search-file-dir:4").unwrap();
        let deep_row = vcx.debug_bounds("search-row:4").unwrap();
        let deep_badge = vcx.debug_bounds("search-badge:4").unwrap();
        assert!(
            (f32::from(deep_name.size.width) - f32::from(root_name.size.width)).abs() < 0.5,
            "name should keep full width ({:?} vs {:?})",
            deep_name.size.width,
            root_name.size.width,
        );
        // Folder string is >3x longer than medium_filename.rs, so being narrower than 2x proves truncation.
        assert!(
            deep_dir.size.width > px(0.0) && deep_dir.size.width < root_name.size.width * 2.0,
            "description should shrink to remaining space ({:?})",
            deep_dir.size.width,
        );
        assert!(deep_badge.right() <= deep_row.right(), "badge must stay inside row");

        // (b) Name longer than the row: description width is 0 and badge stays inside row.
        let huge_row = vcx.debug_bounds("search-row:0").unwrap();
        let huge_badge = vcx.debug_bounds("search-badge:0").unwrap();
        let huge_dir_w = vcx
            .debug_bounds("search-file-dir:0")
            .map(|b| f32::from(b.size.width))
            .unwrap_or(0.0);
        assert!(huge_dir_w <= 0.5, "description should shrink to 0 when name overflows, got {huge_dir_w}");
        assert!(
            huge_badge.left() >= huge_row.left() && huge_badge.right() <= huge_row.right(),
            "badge ({huge_badge:?}) must stay inside file row ({huge_row:?})",
        );
    }
}
