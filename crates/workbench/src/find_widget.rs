//! In-editor find and replace widget.
use crate::app::keystroke_name;
use crate::colors::{color, hsla, rgba_or};
use crate::editor_view::{EditorView, scrollbar_width};
use crate::icons::icon;
use crate::keymap::command_for;
use crate::when::ContextKeys;
use crate::scale::ui_scale;
use crate::settings::{FindSettings, SeedSearchStringFromSelection};
use crate::text_input::{TextInput, TextInputEvent};
use edoctsur_editor::{Command, Selection, col_len, word_at};
use edoctsur_search::{MATCHES_LIMIT, ReplacePattern, TextQuery, find_in_buffer};
use edoctsur_text::{Edit, Position, Range};
use gpui::{
    AnyElement, App, BoxShadow, Context, Entity, Focusable, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, point, prelude::*, px,
};

// source: .cache/code-oss/src/vs/editor/contrib/find/browser/findWidget.css and findWidget.ts
pub(crate) const WIDGET_WIDTH: f32 = 419.0;
pub(crate) const FIND_HEIGHT: f32 = 33.0;
const REPLACE_ROW_HEIGHT: f32 = 29.0;
pub(crate) const WIDGET_TOP_MARGIN: f32 = 4.0;
pub(crate) const WIDGET_RIGHT_GAP: f32 = 14.0;
pub(crate) const WIDGET_PAD_LEFT: f32 = 9.0;
pub(crate) const WIDGET_PAD_RIGHT: f32 = 4.0;
pub(crate) const WIDGET_RADIUS: f32 = 6.0;
pub(crate) const BORDER: f32 = 1.0;
const TOGGLE_REPLACE_WIDTH: f32 = 18.0;
pub(crate) const PART_MARGIN_TOP: f32 = 3.0;
const REPLACE_MARGIN_TOP: f32 = 4.0;
pub(crate) const INPUT_HEIGHT: f32 = 25.0;
pub(crate) const MATCH_COUNT_MIN_WIDTH: f32 = 69.0;
pub(crate) const MATCH_COUNT_LINE_HEIGHT: f32 = 23.0;
pub(crate) const BUTTON_ICON_SIZE: f32 = 16.0;
pub(crate) const BUTTON_PAD: f32 = 3.0;
pub(crate) const BUTTON_SIZE: f32 = BUTTON_ICON_SIZE + 2.0 * BUTTON_PAD;
pub(crate) const BUTTON_RADIUS: f32 = 5.0;
pub(crate) const BUTTON_MARGIN_LEFT: f32 = 3.0;
pub(crate) const FONT_SIZE: f32 = 12.0;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FindState {
    pub query: TextQuery,
    pub matches: Vec<Range>,
    pub current: Option<usize>,
    pub in_selection: Option<Vec<Range>>,
    pub error: Option<String>,
}

impl FindState {
    pub fn count_label(&self) -> String {
        if self.matches.is_empty() {
            "No results".to_string()
        } else {
            format!("{} of {}", self.current.map_or(0, |i| i + 1), self.matches.len())
        }
    }
}

pub(crate) struct FindWidget {
    pub(crate) state: FindState,
    pub(crate) replace_visible: bool,
    pub(crate) find_input: Entity<TextInput>,
    pub(crate) replace_input: Entity<TextInput>,
    _subs: Vec<Subscription>,
}

pub(crate) fn is_find_command(id: &str) -> bool {
    matches!(
        id,
        "actions.find"
            | "editor.action.startFindReplaceAction"
            | "editor.action.nextMatchFindAction"
            | "editor.action.previousMatchFindAction"
            | "toggleFindCaseSensitive"
            | "toggleFindWholeWord"
            | "toggleFindRegex"
            | "toggleFindInSelection"
            | "editor.action.replaceOne"
            | "editor.action.replaceAll"
            | "editor.action.selectAllMatches"
            | "closeFindWidget"
    )
}

struct SimpleTooltip(SharedString);

impl Render for SimpleTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = ui_scale(cx);
        div()
            .debug_selector(|| "simple-tooltip".into())
            .px(px(6.0 * scale))
            .py(px(3.0 * scale))
            .bg(color(cx, "editorWidget.background"))
            .text_color(color(cx, "editorWidget.foreground"))
            .border(px(BORDER))
            .border_color(color(cx, "widget.border"))
            .rounded(px(3.0 * scale))
            .font_family("Segoe UI")
            .text_size(px(FONT_SIZE * scale))
            .child(self.0.clone())
    }
}

pub(crate) fn tooltip(label: &'static str) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    tooltip_text(label)
}

pub(crate) fn tooltip_text(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    let label = label.into();
    move |_, cx| cx.new(|_| SimpleTooltip(label.clone())).into()
}

/// Shared Code-OSS `SimpleFindWidget` toggle button (`Aa` / `ab` / `.*`).
pub(crate) fn find_toggle_button(
    id: &'static str,
    glyph: &'static str,
    active: bool,
    tip: &'static str,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let scale = ui_scale(cx);
    let fg = color(cx, "editorWidget.foreground");
    let active_bg = color(cx, "inputOption.activeBackground");
    let active_border = color(cx, "inputOption.activeBorder");
    let active_fg = color(cx, "inputOption.activeForeground");
    let icon_fg = if active { active_fg } else { fg };
    div()
        .id(id)
        .w(px(20.0 * scale))
        .h(px(20.0 * scale))
        .rounded(px(3.0 * scale))
        .border(px(BORDER))
        .border_color(if active { active_border } else { gpui::transparent_black() })
        .when(active, |d| d.bg(active_bg))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .tooltip(tooltip(tip))
        .child(icon(glyph, BUTTON_ICON_SIZE * scale, icon_fg))
}

/// Shared Code-OSS `SimpleFindWidget` action button (prev/next/close/etc.).
pub(crate) fn find_action_button(
    id: &'static str,
    glyph: &'static str,
    enabled: bool,
    active: bool,
    tip: &'static str,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let scale = ui_scale(cx);
    let fg = color(cx, "editorWidget.foreground");
    let disabled_fg = color(cx, "disabledForeground");
    let active_bg = color(cx, "inputOption.activeBackground");
    let active_border = color(cx, "inputOption.activeBorder");
    let icon_fg: Hsla = if !enabled {
        disabled_fg
    } else if active {
        color(cx, "inputOption.activeForeground")
    } else {
        fg
    };
    div()
        .id(id)
        .ml(px(BUTTON_MARGIN_LEFT * scale))
        .w(px(BUTTON_SIZE * scale))
        .h(px(BUTTON_SIZE * scale))
        .p(px(BUTTON_PAD * scale))
        .rounded(px(BUTTON_RADIUS * scale))
        .border(px(BORDER))
        .border_color(if active { active_border } else { gpui::transparent_black() })
        .when(active, |d| d.bg(active_bg))
        .flex()
        .items_center()
        .justify_center()
        .when(enabled, |d| d.cursor_pointer())
        .tooltip(tooltip(tip))
        .child(icon(glyph, BUTTON_ICON_SIZE * scale, icon_fg))
}

/// Shared Code-OSS `SimpleFindWidget` match count badge ("No results" / "1 of 3").
pub(crate) fn find_count_badge(label: String, no_results_error: bool, cx: &App) -> gpui::Div {
    let scale = ui_scale(cx);
    let count_color = if no_results_error {
        color(cx, "errorForeground")
    } else {
        color(cx, "editorWidget.foreground")
    };
    div()
        .min_w(px(MATCH_COUNT_MIN_WIDTH * scale))
        .ml(px(BUTTON_MARGIN_LEFT * scale))
        .pt(px(2.0 * scale))
        .pl(px(2.0 * scale))
        .h(px(INPUT_HEIGHT * scale))
        .line_height(px(MATCH_COUNT_LINE_HEIGHT * scale))
        .text_color(count_color)
        .whitespace_nowrap()
        .child(label)
}

/// Shared Code-OSS `SimpleFindWidget` regex error banner.
pub(crate) fn find_error_banner(msg: &str, cx: &App) -> gpui::Div {
    let scale = ui_scale(cx);
    div()
        .mt(px(2.0 * scale))
        .px(px(4.0 * scale))
        .py(px(2.0 * scale))
        .bg(color(cx, "inputValidation.errorBackground"))
        .text_color(color(cx, "inputValidation.errorForeground"))
        .border(px(BORDER))
        .border_color(color(cx, "inputValidation.errorBorder"))
        .text_size(px(FONT_SIZE * scale))
        .child(msg.to_string())
}

/// Shared Code-OSS `SimpleFindWidget` floating container shell.
pub(crate) fn find_widget_shell(
    id: &'static str,
    right_offset: Pixels,
    min_h: f32,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let scale = ui_scale(cx);
    let fg = color(cx, "editorWidget.foreground");
    let shadow = rgba_or(cx, &["widget.shadow"]).map(hsla).unwrap_or_else(|| gpui::hsla(0.0, 0.0, 0.0, 0.36));
    div()
        .id(id)
        .absolute()
        .top(px(WIDGET_TOP_MARGIN * scale))
        .right(right_offset)
        .w(px(WIDGET_WIDTH * scale))
        .min_h(px(min_h * scale))
        .pl(px(WIDGET_PAD_LEFT * scale))
        .pr(px(WIDGET_PAD_RIGHT * scale))
        .bg(color(cx, "editorWidget.background"))
        .text_color(fg)
        .font_family("Segoe UI")
        .border(px(BORDER))
        .border_color(color(cx, "widget.border"))
        .rounded(px(WIDGET_RADIUS * scale))
        .shadow(vec![BoxShadow {
            color: shadow,
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(8.0 * scale),
            spread_radius: px(0.0),
            inset: false,
        }])
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .flex()
        .flex_col()
}

fn end_after_insert(start: Position, inserted: &str) -> Position {
    if let Some(idx) = inserted.rfind('\n') {
        let added_lines = inserted.bytes().filter(|&b| b == b'\n').count() as u32;
        Position { line: start.line + added_lines, column: col_len(&inserted[idx + 1..]) }
    } else {
        Position { line: start.line, column: start.column + col_len(inserted) }
    }
}

impl EditorView {
    pub fn find_state(&self) -> Option<&FindState> {
        self.find.as_ref().map(|f| &f.state)
    }

    fn find_word_separators<'a>(&'a self, cx: &'a App) -> &'a str {
        cx.try_global::<FindSettings>()
            .map(|s| s.word_separators.as_str())
            .unwrap_or(&self.state.options.word_separators)
    }

    fn find_loop(&self, cx: &App) -> bool {
        cx.try_global::<FindSettings>().is_none_or(|s| s.loop_search)
    }

    fn seed_from_selection(&self, cx: &App) -> Option<String> {
        let mode = cx.try_global::<FindSettings>().map_or(SeedSearchStringFromSelection::Always, |s| s.seed_from_selection);
        if mode == SeedSearchStringFromSelection::Never {
            return None;
        }
        let primary = self.state.primary();
        if !primary.is_empty() {
            if primary.start().line == primary.end().line {
                return Some(self.state.buffer.text_in(primary.range()));
            }
            return None;
        }
        if mode == SeedSearchStringFromSelection::Always {
            let head = primary.head;
            let line = self.state.buffer.line(head.line);
            if let Some((a, z)) = word_at(&line, head.column, self.find_word_separators(cx))
                && a < z
            {
                return Some(self.state.buffer.text_in(Range {
                    start: Position { line: head.line, column: a },
                    end: Position { line: head.line, column: z },
                }));
            }
        }
        None
    }

    pub fn find_open(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let find_input_focused = self.find.as_ref().is_some_and(|w| w.find_input.focus_handle(cx).is_focused(window));
        let seed_mode = cx.try_global::<FindSettings>().map_or(SeedSearchStringFromSelection::Always, |s| s.seed_from_selection);
        let primary = self.state.primary();
        let seed_from_sel = !primary.is_empty()
            && primary.start().line == primary.end().line
            && seed_mode != SeedSearchStringFromSelection::Never
            && !find_input_focused;
        let focus_replace = replace && (find_input_focused || seed_from_sel);
        let seed = if find_input_focused { None } else { self.seed_from_selection(cx) };
        let focus_handle = if let Some(w) = self.find.as_mut() {
            if replace {
                w.replace_visible = true;
            }
            if let Some(s) = seed {
                w.state.query.pattern = s.clone();
                w.find_input.update(cx, |i, cx| i.set_text(&s, cx));
            } else if !focus_replace {
                w.find_input.update(cx, |i, cx| i.select_all(cx));
            }
            if focus_replace {
                w.replace_input.update(cx, |i, cx| i.select_all(cx));
                w.replace_input.focus_handle(cx)
            } else {
                w.find_input.focus_handle(cx)
            }
        } else {
            let mut query = self.last_find_query.clone();
            if let Some(s) = seed {
                query.pattern = s;
            }
            let pattern = query.pattern.clone();
            let find_input = cx.new(|cx| {
                let mut input = TextInput::new("Find", cx);
                input.set_text(&pattern, cx);
                input
            });
            let replace_input = cx.new(|cx| TextInput::new("Replace", cx));
            let sub = cx.subscribe(&find_input, |this, input, _: &TextInputEvent, cx| {
                let text = input.read(cx).text();
                if let Some(w) = this.find.as_mut() {
                    w.state.query.pattern = text;
                }
                this.find_update(true, cx);
            });
            let focus_handle = if focus_replace { replace_input.focus_handle(cx) } else { find_input.focus_handle(cx) };
            self.find = Some(FindWidget {
                state: FindState { query, matches: Vec::new(), current: None, in_selection: None, error: None },
                replace_visible: replace,
                find_input,
                replace_input,
                _subs: vec![sub],
            });
            focus_handle
        };
        window.focus(&focus_handle, cx);
        if find_input_focused {
            cx.notify();
        } else {
            self.find_update(true, cx);
        }
    }

    pub(crate) fn find_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.find.take() else { return false };
        self.last_find_query = w.state.query;
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
        true
    }

    pub(crate) fn find_update(&mut self, select_current: bool, cx: &mut Context<Self>) {
        if self.find.is_none() {
            return;
        }
        let word_seps = self.find_word_separators(cx).to_string();
        let (query, scope, find_input) = {
            let w = self.find.as_ref().unwrap();
            (w.state.query.clone(), w.state.in_selection.clone(), w.find_input.clone())
        };
        let compiled = query.compile(&word_seps);
        let target_range = match compiled {
            Err(err) => {
                find_input.update(cx, |i, cx| i.set_error(true, cx));
                if let Some(w) = self.find.as_mut() {
                    w.state.error = Some(err);
                    w.state.matches.clear();
                    w.state.current = None;
                }
                None
            }
            Ok(matcher) => {
                find_input.update(cx, |i, cx| i.set_error(false, cx));
                let matches = find_in_buffer(&self.state.buffer, &matcher, scope.as_deref(), MATCHES_LIMIT);
                let pos = self.state.primary().start();
                let current = if matches.is_empty() {
                    None
                } else {
                    Some(matches.iter().position(|r| r.start >= pos).unwrap_or(0))
                };
                let picked = current.map(|i| matches[i]);
                if let Some(w) = self.find.as_mut() {
                    w.state.error = None;
                    w.state.matches = matches;
                    w.state.current = current;
                }
                picked
            }
        };
        if select_current && let Some(r) = target_range {
            self.select_range_centered(r, false, cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn find_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            self.find_open(false, window, cx);
            return;
        }
        let loop_find = self.find_loop(cx);
        let target = {
            let w = self.find.as_mut().unwrap();
            if w.state.matches.is_empty() {
                None
            } else {
                let len = w.state.matches.len();
                let next = match w.state.current {
                    Some(i) if i + 1 < len => i + 1,
                    Some(_) if loop_find => 0,
                    Some(i) => i,
                    None => 0,
                };
                w.state.current = Some(next);
                Some(w.state.matches[next])
            }
        };
        if let Some(r) = target {
            self.select_range_centered(r, false, cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn find_prev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            self.find_open(false, window, cx);
            return;
        }
        let loop_find = self.find_loop(cx);
        let target = {
            let w = self.find.as_mut().unwrap();
            if w.state.matches.is_empty() {
                None
            } else {
                let len = w.state.matches.len();
                let prev = match w.state.current {
                    Some(i) if i > 0 => i - 1,
                    Some(_) if loop_find => len - 1,
                    Some(i) => i,
                    None => len - 1,
                };
                w.state.current = Some(prev);
                Some(w.state.matches[prev])
            }
        };
        if let Some(r) = target {
            self.select_range_centered(r, false, cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn find_toggle_case(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.find.as_mut() else { return false };
        w.state.query.match_case = !w.state.query.match_case;
        self.find_update(true, cx);
        true
    }

    pub(crate) fn find_toggle_whole_word(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.find.as_mut() else { return false };
        w.state.query.whole_word = !w.state.query.whole_word;
        self.find_update(true, cx);
        true
    }

    pub(crate) fn find_toggle_regex(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.find.as_mut() else { return false };
        w.state.query.is_regex = !w.state.query.is_regex;
        self.find_update(true, cx);
        true
    }

    pub(crate) fn find_toggle_in_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.find.as_mut() else { return false };
        if w.state.in_selection.is_some() {
            w.state.in_selection = None;
        } else {
            let ranges: Vec<Range> = self.state.selections().iter().filter(|s| !s.is_empty()).map(|s| s.range()).collect();
            if !ranges.is_empty() {
                w.state.in_selection = Some(ranges);
            }
        }
        self.find_update(true, cx);
        true
    }

    pub(crate) fn find_replace_one(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.find.as_ref() else { return false };
        if w.state.matches.is_empty() {
            return true;
        }
        let idx = w.state.current.unwrap_or(0).min(w.state.matches.len() - 1);
        let range = w.state.matches[idx];
        let query = w.state.query.clone();
        let rep_str = w.replace_input.read(cx).text();
        let Ok(matcher) = query.compile(self.find_word_separators(cx)) else { return true };
        let matched = self.state.buffer.text_in(range);
        let replacement = ReplacePattern::parse(&rep_str, query.is_regex).expand(&matcher, &matched);
        let after_pos = end_after_insert(range.start, &replacement);

        self.state.apply_edits(&[Edit { range, text: replacement }], false);
        self.edited(cx);

        let loop_find = self.find_loop(cx);
        let next_range = if let Some(w) = self.find.as_mut() {
            if w.state.matches.is_empty() {
                w.state.current = None;
                None
            } else {
                let next = w.state.matches.iter().position(|r| r.start >= after_pos).or_else(|| loop_find.then_some(0));
                w.state.current = next;
                next.map(|i| w.state.matches[i])
            }
        } else {
            None
        };
        if let Some(r) = next_range {
            self.select_range_centered(r, false, cx);
        } else {
            cx.notify();
        }
        true
    }

    pub(crate) fn find_replace_all(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.find.as_ref() else { return false };
        if w.state.matches.is_empty() {
            return true;
        }
        let matches = w.state.matches.clone();
        let query = w.state.query.clone();
        let rep_str = w.replace_input.read(cx).text();
        let Ok(matcher) = query.compile(self.find_word_separators(cx)) else { return true };
        let pattern = ReplacePattern::parse(&rep_str, query.is_regex);
        let edits: Vec<Edit> = matches
            .into_iter()
            .map(|range| {
                let matched = self.state.buffer.text_in(range);
                Edit { range, text: pattern.expand(&matcher, &matched) }
            })
            .collect();
        self.state.apply_edits(&edits, false);
        self.edited(cx);
        true
    }

    pub(crate) fn find_select_all_matches(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.find.as_ref() else { return false };
        if w.state.matches.is_empty() {
            return true;
        }
        let sels: Vec<Selection> = w.state.matches.iter().map(|r| Selection { anchor: r.start, head: r.end }).collect();
        self.state.exec(Command::SetCursors(sels));
        self.edited(cx);
        window.focus(&self.focus_handle(cx), cx);
        true
    }

    fn on_find_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = keystroke_name(&ev.keystroke);
        match key.as_str() {
            "escape" => {
                self.find_close(window, cx);
                cx.stop_propagation();
            }
            "enter" => {
                let in_replace = self.find.as_ref().is_some_and(|w| w.replace_input.focus_handle(cx).is_focused(window));
                if in_replace {
                    self.find_replace_one(cx);
                } else {
                    self.find_next(window, cx);
                }
                cx.stop_propagation();
            }
            "shift-enter" => {
                self.find_prev(window, cx);
                cx.stop_propagation();
            }
            "tab" | "shift-tab" => {
                if let Some(w) = self.find.as_ref()
                    && w.replace_visible
                {
                    let in_find = w.find_input.focus_handle(cx).is_focused(window);
                    let target = if in_find { w.replace_input.focus_handle(cx) } else { w.find_input.focus_handle(cx) };
                    window.focus(&target, cx);
                }
                cx.stop_propagation();
            }
            _ => {
                if let Some(id) = command_for(cx, &key, &ContextKeys::new()).map(str::to_string) {
                    if is_find_command(&id) {
                        self.run_command(&id, window, cx);
                        cx.stop_propagation();
                    } else if !id.starts_with("workbench.") {
                        // Keep editor-only shortcuts from editing the buffer behind the find widget.
                        cx.stop_propagation();
                    }
                }
            }
        }
    }

    pub(crate) fn render_find_widget(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let w = self.find.as_ref()?;
        let scale = ui_scale(cx);
        let total_h = if w.replace_visible { FIND_HEIGHT + REPLACE_ROW_HEIGHT } else { FIND_HEIGHT };
        let fg = color(cx, "editorWidget.foreground");
        let has_matches = !w.state.matches.is_empty();

        let toggle_icon = |id: &'static str, glyph: &'static str, active: bool, tip: &'static str, on_click: fn(&mut EditorView, &mut Context<EditorView>) -> bool| {
            find_toggle_button(id, glyph, active, tip, cx).on_click(cx.listener(move |v, _, _, cx| {
                on_click(v, cx);
            }))
        };

        let action_btn = |id: &'static str, glyph: &'static str, enabled: bool, active: bool, tip: &'static str| {
            find_action_button(id, glyph, enabled, active, tip, cx)
        };

        let find_box = div()
            .id("find-input-box")
            .debug_selector(|| "find-input-box".into())
            .mt(px(PART_MARGIN_TOP * scale))
            .w_full()
            .relative()
            .h(px(INPUT_HEIGHT * scale))
            .text_size(px(FONT_SIZE * scale))
            .child(w.find_input.clone())
            .child(
                div()
                    .absolute()
                    .right(px(2.0 * scale))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .gap(px(1.0 * scale))
                    .child(toggle_icon("find-case", "case-sensitive", w.state.query.match_case, "Match Case (Alt+C)", Self::find_toggle_case))
                    .child(toggle_icon("find-word", "whole-word", w.state.query.whole_word, "Match Whole Word (Alt+W)", Self::find_toggle_whole_word))
                    .child(toggle_icon("find-regex", "regex", w.state.query.is_regex, "Use Regular Expression (Alt+R)", Self::find_toggle_regex)),
            );

        let replace_box = w.replace_visible.then(|| {
            div()
                .id("replace-input-box")
                .debug_selector(|| "replace-input-box".into())
                .mt(px(REPLACE_MARGIN_TOP * scale))
                .w_full()
                .h(px(INPUT_HEIGHT * scale))
                .text_size(px(FONT_SIZE * scale))
                .child(w.replace_input.clone())
        });

        let find_actions = div()
            .mt(px(PART_MARGIN_TOP * scale))
            .h(px(INPUT_HEIGHT * scale))
            .flex()
            .items_center()
            .text_size(px(FONT_SIZE * scale))
            .child(find_count_badge(
                w.state.count_label(),
                !has_matches && !w.state.query.pattern.is_empty(),
                cx,
            ))
            .child(
                action_btn("find-prev", "arrow-up", has_matches, false, "Previous Match").on_click(cx.listener(|v, _, window, cx| {
                    v.find_prev(window, cx);
                })),
            )
            .child(
                action_btn("find-next", "arrow-down", has_matches, false, "Next Match").on_click(cx.listener(|v, _, window, cx| {
                    v.find_next(window, cx);
                })),
            )
            .child(
                action_btn("find-in-selection", "selection", true, w.state.in_selection.is_some(), "Find in Selection").on_click(cx.listener(|v, _, _, cx| {
                    v.find_toggle_in_selection(cx);
                })),
            )
            .child(
                action_btn("find-close", "close", true, false, "Close").on_click(cx.listener(|v, _, window, cx| {
                    v.find_close(window, cx);
                })),
            );

        let replace_actions = w.replace_visible.then(|| {
            div()
                .mt(px(REPLACE_MARGIN_TOP * scale))
                .h(px(INPUT_HEIGHT * scale))
                .flex()
                .items_center()
                .text_size(px(FONT_SIZE * scale))
                .child(
                    action_btn("find-replace-one", "replace", has_matches, false, "Replace").on_click(cx.listener(|v, _, _, cx| {
                        v.find_replace_one(cx);
                    })),
                )
                .child(
                    action_btn("find-replace-all", "replace-all", has_matches, false, "Replace All").on_click(cx.listener(|v, _, _, cx| {
                        v.find_replace_all(cx);
                    })),
                )
        });

        let error_row = w.state.error.as_deref().map(|msg| find_error_banner(msg, cx));

        let toggle_replace = div()
            .id("find-toggle-replace")
            .w(px(TOGGLE_REPLACE_WIDTH * scale))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tooltip(tooltip("Toggle Replace"))
            .on_click(cx.listener(|v, _, _, cx| {
                if let Some(f) = v.find.as_mut() {
                    f.replace_visible = !f.replace_visible;
                    cx.notify();
                }
            }))
            .child(icon(if w.replace_visible { "chevron-down" } else { "chevron-right" }, BUTTON_ICON_SIZE * scale, fg));

        let right_offset: Pixels = px(scrollbar_width(scale) + WIDGET_RIGHT_GAP * scale);

        Some(
            find_widget_shell("find-widget", right_offset, total_h, cx)
                .on_key_down(cx.listener(Self::on_find_key_down))
                .child(
                    div()
                        .h(px(total_h * scale))
                        .flex()
                        .items_start()
                        .child(toggle_replace)
                        .child(div().flex_1().min_w_0().flex().flex_col().child(find_box).children(replace_box))
                        .child(div().flex_none().flex().flex_col().child(find_actions).children(replace_actions)),
                )
                .children(error_row)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use edoctsur_editor::{Command, EditorState, Selection};
    use edoctsur_text::{Buffer, Position, Range};
    use edoctsur_theme::Theme;
    use gpui::{Entity, TestAppContext, VisualContext, VisualTestContext};

    fn boot<'a>(cx: &'a mut TestAppContext, text: &str) -> (Entity<EditorView>, &'a mut VisualTestContext) {
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
        let buf = Buffer::from_bytes(text.as_bytes()).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buf), None, cx));
        vcx.focus(&view);
        vcx.run_until_parked();
        (view, vcx)
    }

    fn pos(line: u32, column: u32) -> Position {
        Position { line, column }
    }

    fn range(sl: u32, sc: u32, el: u32, ec: u32) -> Range {
        Range { start: pos(sl, sc), end: pos(el, ec) }
    }

    #[gpui::test]
    fn ctrl_f_seeds_from_selection_or_word(cx: &mut TestAppContext) {
        let (view, vcx) = boot(cx, "foo barbaz\nsecond line\n");
        // Selection "foo" -> query "foo"
        view.update(vcx, |v, cx| v.select_range(range(0, 0, 0, 3), cx));
        vcx.simulate_keystrokes("ctrl-f");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().map(|s| s.query.pattern.clone())), Some("foo".into()));

        // Empty selection inside "barbaz" -> query "barbaz"
        vcx.simulate_keystrokes("escape");
        view.update(vcx, |v, cx| v.reveal_position(pos(0, 6), cx));
        vcx.simulate_keystrokes("ctrl-f");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().map(|s| s.query.pattern.clone())), Some("barbaz".into()));

        // Multi-line selection -> keeps previous query ("barbaz")
        vcx.simulate_keystrokes("escape");
        view.update(vcx, |v, cx| v.select_range(range(0, 0, 1, 6), cx));
        vcx.simulate_keystrokes("ctrl-f");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().map(|s| s.query.pattern.clone())), Some("barbaz".into()));
    }

    #[gpui::test]
    fn enter_and_shift_enter_cycle_and_loop(cx: &mut TestAppContext) {
        let (view, vcx) = boot(cx, "foo one foo two foo\n");
        view.update(vcx, |v, cx| v.select_range(range(0, 0, 0, 3), cx));
        vcx.simulate_keystrokes("ctrl-f");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()), "1 of 3");

        vcx.simulate_keystrokes("enter");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()), "2 of 3");
        vcx.simulate_keystrokes("enter");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()), "3 of 3");
        // Loop from last to first
        vcx.simulate_keystrokes("enter");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()), "1 of 3");
        // Shift+Enter wraps back to last
        vcx.simulate_keystrokes("shift-enter");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()), "3 of 3");

        // No matches -> "No results"
        vcx.simulate_keystrokes("ctrl-a z z z");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()), "No results");
    }

    #[gpui::test]
    fn edits_rerun_the_search(cx: &mut TestAppContext) {
        let (view, vcx) = boot(cx, "foo one foo two foo\n");
        view.update(vcx, |v, cx| v.select_range(range(0, 0, 0, 3), cx));
        vcx.simulate_keystrokes("ctrl-f");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()), "1 of 3");

        // Edit the buffer without touching the find widget
        view.update(vcx, |v, cx| {
            v.reveal_position(pos(0, 19), cx);
            v.run(Command::Type(" foo".into()), cx);
        });
        vcx.run_until_parked();
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()), "1 of 4");
    }

    #[gpui::test]
    fn toggles(cx: &mut TestAppContext) {
        let (view, vcx) = boot(cx, "foo Foo foobar foo1\n");
        vcx.simulate_keystrokes("ctrl-f");
        vcx.simulate_keystrokes("ctrl-a f o o");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().matches.len()), 4);

        // Alt+C: Match Case -> drops "Foo"
        vcx.simulate_keystrokes("alt-c");
        assert_eq!(view.read_with(vcx, |v, _| (v.find_state().unwrap().query.match_case, v.find_state().unwrap().matches.len())), (true, 3));

        // Alt+W: Whole Word -> only standalone "foo"
        vcx.simulate_keystrokes("alt-w");
        assert_eq!(view.read_with(vcx, |v, _| (v.find_state().unwrap().query.whole_word, v.find_state().unwrap().matches.len())), (true, 1));

        // Turn off case & whole word, turn on regex (Alt+R)
        vcx.simulate_keystrokes("alt-c alt-w alt-r");
        assert!(view.read_with(vcx, |v, _| v.find_state().unwrap().query.is_regex));
        vcx.simulate_keystrokes("ctrl-a f o o \\ d");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().matches.len()), 1);

        // Invalid regex sets error and clears matches
        vcx.simulate_keystrokes("ctrl-a (");
        let (err, count) = view.read_with(vcx, |v, _| {
            let s = v.find_state().unwrap();
            (s.error.clone(), s.matches.len())
        });
        assert!(err.is_some());
        assert_eq!(count, 0);
    }

    #[gpui::test]
    fn replace_one_and_all(cx: &mut TestAppContext) {
        let (view, vcx) = boot(cx, "foo one foo two foo\n");
        view.update(vcx, |v, cx| v.select_range(range(0, 0, 0, 3), cx));
        vcx.simulate_keystrokes("ctrl-h");
        // With a single-line selection, Ctrl+H seeds find and focuses the replace input directly.
        vcx.simulate_keystrokes("x");
        // Replace one (Ctrl+Shift+1) replaces first "foo" and moves to next
        vcx.simulate_keystrokes("ctrl-shift-1");
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "x one foo two foo\n");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().matches.len()), 2);
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().current), Some(0));

        // Replace all (Ctrl+Alt+Enter) replaces remaining two in one undo step
        vcx.simulate_keystrokes("ctrl-alt-enter");
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "x one x two x\n");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().matches.len()), 0);

        // One undo reverts Replace All
        vcx.simulate_keystrokes("escape ctrl-z");
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "x one foo two foo\n");
    }

    #[gpui::test]
    fn find_in_selection(cx: &mut TestAppContext) {
        let (view, vcx) = boot(cx, "foo\nfoo bar foo\nfoo\n");
        // Select line 1 ("foo bar foo")
        view.update(vcx, |v, _cx| v.state.exec(Command::SetCursors(vec![Selection { anchor: pos(1, 0), head: pos(1, 11) }])));
        vcx.simulate_keystrokes("ctrl-f");
        vcx.simulate_keystrokes("ctrl-a f o o");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().matches.len()), 4);

        // Re-select line 1 and toggle Find in Selection (Alt+L)
        view.update(vcx, |v, cx| v.select_range(range(1, 0, 1, 11), cx));
        vcx.simulate_keystrokes("alt-l");
        let (in_sel, matches) = view.read_with(vcx, |v, _| {
            let s = v.find_state().unwrap();
            (s.in_selection.clone(), s.matches.clone())
        });
        assert_eq!(in_sel, Some(vec![range(1, 0, 1, 11)]));
        assert_eq!(matches, vec![range(1, 0, 1, 3), range(1, 8, 1, 11)]);
    }

    #[gpui::test]
    fn find_selects_and_centers_match_outside_viewport(cx: &mut TestAppContext) {
        let mut lines: Vec<String> = (0..120).map(|i| format!("line {i:03} plain text")).collect();
        lines[80] = "fn target() {}".into();
        lines[82] = "fn second() {}".into();
        let text = format!("{}\n", lines.join("\n"));
        let (view, vcx) = boot(cx, &text);

        vcx.simulate_keystrokes("ctrl-f");
        vcx.simulate_keystrokes("ctrl-a f n");
        vcx.run_until_parked();

        let (sel, scroll_y, line_h, viewport_h) = view.read_with(vcx, |v, _| {
            (v.state.primary(), v.scroll_y(), v.font_line_height(), f32::from(v.editor_bounds().size.height))
        });
        assert_eq!(sel, Selection { anchor: pos(80, 0), head: pos(80, 2) });
        let match_y = 80.0 * line_h - scroll_y;
        assert!(
            match_y >= viewport_h / 3.0 && match_y <= 2.0 * viewport_h / 3.0,
            "expected match line in middle third of viewport ({}..{}), got {match_y}",
            viewport_h / 3.0,
            2.0 * viewport_h / 3.0,
        );

        // Next match is already visible: selection moves, scroll does not change.
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        let (sel2, scroll_y2) = view.read_with(vcx, |v, _| (v.state.primary(), v.scroll_y()));
        assert_eq!(sel2, Selection { anchor: pos(82, 0), head: pos(82, 2) });
        assert_eq!(scroll_y2, scroll_y, "already-visible match must not scroll");
    }

    #[gpui::test]
    fn ctrl_h_focus_rules(cx: &mut TestAppContext) {
        let (view, vcx) = boot(cx, "foo bar baz\n");

        // (a) Ctrl+F, type, Ctrl+H -> replace input focused, find text preserved.
        vcx.simulate_keystrokes("ctrl-f");
        vcx.simulate_keystrokes("ctrl-a b a z");
        vcx.simulate_keystrokes("ctrl-h");
        vcx.run_until_parked();
        let (pattern, replace_focused) = view.update_in(vcx, |v, window, cx| {
            let w = v.find.as_ref().unwrap();
            (w.state.query.pattern.clone(), w.replace_input.focus_handle(cx).is_focused(window))
        });
        assert_eq!(pattern, "baz");
        assert!(replace_focused, "Ctrl+H from focused find input must focus replace input");

        // (b) Editor focused, single-line word selected, Ctrl+H -> find seeded and replace input focused.
        vcx.simulate_keystrokes("escape");
        view.update(vcx, |v, cx| v.select_range(range(0, 4, 0, 7), cx));
        vcx.simulate_keystrokes("ctrl-h");
        vcx.run_until_parked();
        let (pattern, replace_focused) = view.update_in(vcx, |v, window, cx| {
            let w = v.find.as_ref().unwrap();
            (w.state.query.pattern.clone(), w.replace_input.focus_handle(cx).is_focused(window))
        });
        assert_eq!(pattern, "bar");
        assert!(replace_focused, "Ctrl+H with single-line selection must focus replace input");

        // (c) Editor focused, empty selection, Ctrl+H -> find input focused.
        vcx.simulate_keystrokes("escape");
        view.update(vcx, |v, cx| v.reveal_position(pos(0, 0), cx));
        vcx.simulate_keystrokes("ctrl-h");
        vcx.run_until_parked();
        let (replace_visible, find_focused) = view.update_in(vcx, |v, window, cx| {
            let w = v.find.as_ref().unwrap();
            (w.replace_visible, w.find_input.focus_handle(cx).is_focused(window))
        });
        assert!(replace_visible);
        assert!(find_focused, "Ctrl+H with empty selection must focus find input");
    }

    #[gpui::test]
    fn replace_input_matches_find_input_width(cx: &mut TestAppContext) {
        let (_view, vcx) = boot(cx, "foo bar\n");
        vcx.simulate_keystrokes("ctrl-h");
        vcx.run_until_parked();
        let find_b = vcx.debug_bounds("find-input-box").expect("find input box laid out");
        let rep_b = vcx.debug_bounds("replace-input-box").expect("replace input box laid out");
        assert!(
            (f32::from(find_b.size.width) - f32::from(rep_b.size.width)).abs() < 1.0,
            "replace input width ({:?}) must match find input width ({:?})",
            rep_b.size.width,
            find_b.size.width,
        );
    }
}
