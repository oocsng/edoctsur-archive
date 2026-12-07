//! Search across files side-bar view.
use crate::app::{Workbench, keystroke_name};
use crate::colors::color;
use crate::editor_area::TabContent;
use crate::file_icons;
use crate::icons::icon;
use crate::layout::LIST_ROW_HEIGHT;
use crate::scale::ui_scale;
use crate::settings::{DEFAULT_WORD_SEPARATORS, FindSettings, SearchSettings};
use crate::text_input::{TextInput, TextInputEvent};
use edoctsur_editor::col_to_byte;
use edoctsur_search::{FileMatch, SearchStats, TextQuery, search};
use edoctsur_text::{Position, Range};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle, Window, div, prelude::*, px,
    uniform_list,
};
use std::collections::{HashMap, HashSet};
use std::ops::Range as ByteRange;
use std::path::PathBuf;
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum SearchRow {
    File { path: PathBuf, count: usize, expanded: bool },
    Match { path: PathBuf, range: Range, text: String, hls: Vec<ByteRange<usize>> },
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
            let indent = line.len() - line.trim_start().len();
            let text = line[indent..].to_string();
            let hls: Vec<ByteRange<usize>> = lm
                .ranges
                .iter()
                .map(|r| {
                    let s = col_to_byte(line, r.start).saturating_sub(indent).min(text.len());
                    let e = col_to_byte(line, r.end).saturating_sub(indent).min(text.len());
                    s..e.max(s)
                })
                .collect();
            let first = lm.ranges.first().cloned().unwrap_or(0..0);
            let range = Range {
                start: Position { line: lm.line, column: first.start },
                end: Position { line: lm.line, column: first.end },
            };
            rows.push(SearchRow::Match { path: file.path.clone(), range, text, hls });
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
            scroll: UniformListScrollHandle::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            debounce_task: None,
            search_task: None,
            search_count: 0,
            _subs: vec![sub_search, sub_include, sub_exclude],
        }
    }

    fn on_input_changed(&mut self, cx: &mut Context<Workbench>) {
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

    /// Cancels any previous search and starts a new one with the current query and options.
    pub fn start(&mut self, cx: &mut Context<Workbench>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.debounce_task = None;
        self.search_task = None;

        if self.query.pattern.is_empty() {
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
        let word_seps = cx
            .try_global::<FindSettings>()
            .map(|s| s.word_separators.clone())
            .unwrap_or_else(|| DEFAULT_WORD_SEPARATORS.to_string());

        let mut effective = self.query.clone();
        if settings.smart_case && !effective.match_case && effective.pattern.chars().any(char::is_uppercase) {
            effective.match_case = true;
        }

        let matcher = match effective.compile(&word_seps) {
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
        cx.notify();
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

    fn on_search_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        match keystroke_name(&ev.keystroke).as_str() {
            "enter" => {
                self.search.start(cx);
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

        let replace_box = self.search.replace_visible.then(|| {
            div()
                .mt(px(REPLACE_MARGIN_TOP * s))
                .w_full()
                .h(px(INPUT_HEIGHT * s))
                .child(self.search.replace_input.clone())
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
        let hover_bg = color(cx, "list.hoverBackground");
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
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .pl(px(4.0 * s))
                    .child(
                        div()
                            .w(px(ICON_SIZE * s))
                            .h(px(ICON_SIZE * s))
                            .mr(px(4.0 * s))
                            .flex_none()
                            .child(icon(if *expanded { "chevron-down" } else { "chevron-right" }, ICON_SIZE * s, row_fg)),
                    )
                    .children(file_icon)
                    .child(div().when(has_icon, |d| d.pl(px(6.0 * s))).flex_none().child(name))
                    .when(!dir.is_empty(), |d| {
                        d.child(
                            div()
                                .pl(px(6.0 * s))
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_color(dim)
                                .child(dir),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .ml_auto()
                            .mr(px(8.0 * s))
                            .px(px(6.0 * s))
                            .rounded_full()
                            .bg(badge_bg)
                            .text_color(badge_fg)
                            .text_size(px(11.0 * s))
                            .line_height(px(16.0 * s))
                            .child(count.to_string()),
                    )
                    .into_any_element()
            }
            SearchRow::Match { text, hls, .. } => {
                let mut row = div()
                    .flex()
                    .items_center()
                    .w_full()
                    .pl(px(MATCH_INDENT * s))
                    .overflow_hidden()
                    .whitespace_nowrap();
                let mut cursor = 0usize;
                for hl in hls {
                    let start = hl.start.max(cursor).min(text.len());
                    let end = hl.end.max(start).min(text.len());
                    if start > cursor {
                        row = row.child(text[cursor..start].to_string());
                    }
                    if end > start {
                        row = row.child(div().bg(match_bg).rounded(px(2.0 * s)).child(text[start..end].to_string()));
                    }
                    cursor = end;
                }
                if cursor < text.len() {
                    row = row.child(text[cursor..].to_string());
                }
                row.into_any_element()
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
}
