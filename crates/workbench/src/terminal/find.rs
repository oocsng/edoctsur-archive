//! In-terminal find widget and xterm-style buffer search.
//! Ported from Code-OSS `src/vs/workbench/contrib/terminalContrib/find/browser/{terminalFindWidget,terminal.find.contribution}.ts`
//! and `@xterm/addon-search` semantics.

use super::element::SCROLLBAR_WIDTH;
use super::view::TerminalView;
use crate::app::keystroke_name;
use crate::find_widget::{
    FIND_HEIGHT, FONT_SIZE, INPUT_HEIGHT, PART_MARGIN_TOP, WIDGET_RIGHT_GAP, find_action_button,
    find_count_badge, find_error_banner, find_toggle_button, find_widget_shell,
};
use crate::scale::ui_scale;
use crate::text_input::{TextInput, TextInputEvent};
use edoctsur_search::{Matcher, TextQuery, find_in_line};
use edoctsur_terminal::Screen;
use gpui::{
    AnyElement, App, Context, Entity, Focusable, KeyDownEvent, ParentElement, Pixels, Styled,
    Subscription, Window, div, prelude::*, px,
};

/// Code-OSS `src/vs/workbench/contrib/terminal/browser/terminal.ts:1397` (`XtermTerminalConstants.SearchHighlightLimit`).
pub(crate) const SEARCH_HIGHLIGHT_LIMIT: usize = 20_000;
const FIND_HISTORY_LIMIT: usize = 50;

/// One match span in buffer `(line, col)` coordinates, end-exclusive (matching `TerminalView::selection`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalMatch {
    pub start: (usize, u16),
    pub end: (usize, u16),
}

impl TerminalMatch {
    /// Column range `[c0, c1)` highlighted on `line_idx`, if this match intersects `line_idx`.
    pub(super) fn cols_on_line(self, line_idx: usize, cols: u16) -> Option<(usize, usize)> {
        if line_idx < self.start.0 || line_idx > self.end.0 {
            return None;
        }
        let c0 = if line_idx == self.start.0 { self.start.1 } else { 0 };
        let c1 = if line_idx == self.end.0 { self.end.1 } else { cols };
        (c1 > c0).then_some((usize::from(c0), usize::from(c1)))
    }
}

/// Current search query, matches, and active match index for a terminal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalFindState {
    pub query: TextQuery,
    pub matches: Vec<TerminalMatch>,
    pub current: Option<usize>,
    /// Cleared on selection change / find blur (`terminalFindWidget.ts:147,193,217`); restored on search/navigation.
    pub active_visible: bool,
    pub limit_hit: bool,
    pub error: Option<String>,
}

impl TerminalFindState {
    /// Formats match count like Code-OSS `simpleFindWidget.ts:437-449` (`"No results"`, `"1 of 3"`, `"1 of 20000+"`).
    pub fn count_label(&self) -> String {
        if self.matches.is_empty() {
            return "No results".to_string();
        }
        let pos = match self.current {
            Some(i) => (i + 1).to_string(),
            None => "?".to_string(),
        };
        if self.limit_hit {
            format!("{pos} of {}+", self.matches.len())
        } else {
            format!("{pos} of {}", self.matches.len())
        }
    }

    pub(super) fn active_match(&self) -> Option<TerminalMatch> {
        if !self.active_visible {
            return None;
        }
        self.current.and_then(|i| self.matches.get(i).copied())
    }
}

/// Per-terminal find input history (`simpleFindWidget.ts` / `ContextScopedFindInput`).
#[derive(Clone, Debug, Default)]
pub(super) struct FindHistory {
    entries: Vec<String>,
    cursor: Option<usize>,
    draft: String,
}

impl FindHistory {
    pub(super) fn push(&mut self, term: &str) {
        if term.is_empty() {
            return;
        }
        self.entries.retain(|e| e != term);
        self.entries.push(term.to_string());
        if self.entries.len() > FIND_HISTORY_LIMIT {
            self.entries.drain(..self.entries.len() - FIND_HISTORY_LIMIT);
        }
        self.cursor = None;
    }

    pub(super) fn reset_cursor(&mut self) {
        self.cursor = None;
    }

    pub(super) fn prev(&mut self, current_text: &str) -> Option<&str> {
        if self.entries.is_empty() {
            return None;
        }
        let next = match self.cursor {
            None => {
                self.draft = current_text.to_string();
                self.entries.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.cursor = Some(next);
        self.entries.get(next).map(String::as_str)
    }

    pub(super) fn next(&mut self) -> Option<&str> {
        let cur = self.cursor?;
        if cur + 1 < self.entries.len() {
            let next = cur + 1;
            self.cursor = Some(next);
            self.entries.get(next).map(String::as_str)
        } else {
            self.cursor = None;
            Some(self.draft.as_str())
        }
    }
}

pub(crate) struct TerminalFindWidget {
    pub(crate) state: TerminalFindState,
    pub(crate) find_input: Entity<TextInput>,
    _subs: Vec<Subscription>,
}

/// Searches the active terminal buffer (including scrollback and wrapped logical lines)
/// with `@xterm/addon-search` semantics.
pub(crate) fn search_screen(screen: &Screen, matcher: &Matcher, limit: usize) -> (Vec<TerminalMatch>, bool) {
    if limit == 0 {
        return (Vec::new(), false);
    }
    let total_lines = screen.scrollback_len() + usize::from(screen.rows());
    let mut matches = Vec::new();
    let mut line_idx = 0usize;

    while line_idx < total_lines {
        let run_start = line_idx;
        let mut run_end = run_start;
        while run_end + 1 < total_lines && screen.is_wrapped(run_end + 1) {
            run_end += 1;
        }

        let mut logical = String::new();
        // Maps each UTF-16 code unit offset in `logical` to `(cell_start, cell_end)`.
        let mut utf16_cells: Vec<((usize, u16), (usize, u16))> = Vec::new();

        for y in run_start..=run_end {
            let cells = screen.line(y);
            let is_last = y == run_end;
            let len = if is_last {
                cells
                    .iter()
                    .rposition(|c| c.ch != ' ' || c.combining.is_some())
                    .map_or(0, |i| i + usize::from(cells[i].width.max(1)))
                    .min(cells.len())
            } else {
                // Intermediate wrapped line: drop trailing null cell before a wide char on the next line.
                let last_is_null_before_wide = cells
                    .last()
                    .is_some_and(|c| c.ch == ' ' && c.combining.is_none() && c.width == 1)
                    && screen.line(y + 1).first().is_some_and(|c| c.width == 2);
                if last_is_null_before_wide {
                    cells.len().saturating_sub(1)
                } else {
                    cells.len()
                }
            };

            for (col, cell) in cells[..len].iter().enumerate() {
                if cell.width == 0 {
                    continue;
                }
                let start_pos = (y, col as u16);
                let end_col = (col + usize::from(cell.width.max(1))).min(cells.len()) as u16;
                let end_pos = (y, end_col);
                let start_len = logical.len();
                logical.push(cell.ch);
                if let Some(extra) = &cell.combining {
                    logical.push_str(extra);
                }
                let u16_units = logical[start_len..].encode_utf16().count();
                for _ in 0..u16_units {
                    utf16_cells.push((start_pos, end_pos));
                }
            }
        }

        if !logical.is_empty() {
            for range in find_in_line(&logical, matcher) {
                if range.start >= range.end {
                    continue;
                }
                let s_idx = range.start as usize;
                let e_idx = (range.end - 1) as usize;
                if let (Some(&(start, _)), Some(&(_, end))) = (utf16_cells.get(s_idx), utf16_cells.get(e_idx)) {
                    matches.push(TerminalMatch { start, end });
                    if matches.len() >= limit {
                        return (matches, true);
                    }
                }
            }
        }

        line_idx = run_end + 1;
    }

    (matches, false)
}

impl TerminalView {
    pub fn find_state(&self) -> Option<&TerminalFindState> {
        self.find.as_ref().map(|w| &w.state)
    }

    pub(crate) fn find_is_visible(&self) -> bool {
        self.find.is_some()
    }

    pub(crate) fn find_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.find
            .as_ref()
            .is_some_and(|w| w.find_input.focus_handle(cx).is_focused(window))
    }

    pub(crate) fn find_widget_focused(&self, window: &Window, cx: &App) -> bool {
        self.find_input_focused(window, cx)
    }

    /// Opens (or refocuses) the terminal find widget (`terminalFindWidget.ts:139-154`).
    pub fn find_reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let seed = if self.has_selection() {
            let sel = self.selected_text();
            (!sel.contains('\n') && !sel.is_empty()).then_some(sel)
        } else {
            None
        };

        let focus_handle = if let Some(w) = self.find.as_mut() {
            if let Some(s) = seed {
                w.state.query.pattern = s.clone();
                w.find_input.update(cx, |i, cx| i.set_text(&s, cx));
            } else {
                w.find_input.update(cx, |i, cx| i.select_all(cx));
            }
            w.find_input.focus_handle(cx)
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
            let sub = cx.subscribe(&find_input, |this, input, _: &TextInputEvent, cx| {
                let text = input.read(cx).text();
                this.find_history.reset_cursor();
                if let Some(w) = this.find.as_mut() {
                    w.state.query.pattern = text;
                }
                this.find_update(true, true, cx);
            });
            let handle = find_input.focus_handle(cx);
            self.find = Some(TerminalFindWidget {
                state: TerminalFindState {
                    query,
                    matches: Vec::new(),
                    current: None,
                    active_visible: false,
                    limit_hit: false,
                    error: None,
                },
                find_input,
                _subs: vec![sub],
            });
            handle
        };

        window.focus(&focus_handle, cx);
        self.find_update(true, true, cx);
    }

    /// Hides the terminal find widget, clears search highlights, and returns focus to the terminal
    /// (`terminalFindWidget.ts:162-168`).
    pub fn find_hide(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.find.take() else {
            return false;
        };
        if !w.state.query.pattern.is_empty() {
            self.find_history.push(&w.state.query.pattern);
        }
        self.last_find_query = w.state.query;
        window.focus(&self.focus, cx);
        cx.notify();
        true
    }

    /// Moves to the next (downward) match, wrapping around (`terminalFindWidget.ts:127-137`, `terminal.find.contribution.ts:203-210`).
    pub fn find_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            self.find_reveal(window, cx);
            return;
        }
        self.find_step(false, cx);
    }

    /// Moves to the previous (upward) match, wrapping around (`terminalFindWidget.ts:127-137`, `terminal.find.contribution.ts:230-237`).
    pub fn find_previous(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            self.find_reveal(window, cx);
            return;
        }
        self.find_step(true, cx);
    }

    fn find_step(&mut self, previous: bool, cx: &mut Context<Self>) {
        let target = {
            let Some(w) = self.find.as_mut() else {
                return;
            };
            if !w.state.query.pattern.is_empty() {
                self.find_history.push(&w.state.query.pattern);
            }
            if w.state.matches.is_empty() {
                w.state.current = None;
                w.state.active_visible = false;
                None
            } else {
                let len = w.state.matches.len();
                let next = if previous {
                    match w.state.current {
                        Some(0) | None => len - 1,
                        Some(i) => i - 1,
                    }
                } else {
                    match w.state.current {
                        Some(i) if i + 1 < len => i + 1,
                        _ => 0,
                    }
                };
                w.state.current = Some(next);
                w.state.active_visible = true;
                Some(w.state.matches[next])
            }
        };
        if let Some(m) = target {
            self.scroll_to_match(m, cx);
        }
        cx.notify();
    }

    pub fn find_toggle_case(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.find.as_mut() else {
            return false;
        };
        w.state.query.match_case = !w.state.query.match_case;
        self.find_update(true, true, cx);
        true
    }

    pub fn find_toggle_whole_word(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.find.as_mut() else {
            return false;
        };
        w.state.query.whole_word = !w.state.query.whole_word;
        self.find_update(true, true, cx);
        true
    }

    pub fn find_toggle_regex(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.find.as_mut() else {
            return false;
        };
        w.state.query.is_regex = !w.state.query.is_regex;
        self.find_update(true, true, cx);
        true
    }

    /// Re-runs search when PTY output arrives or the buffer resizes/clears, without stealing scroll.
    pub(super) fn find_refresh_for_buffer_change(&mut self, cx: &mut Context<Self>) {
        if self.find.is_some() {
            self.find_update(false, false, cx);
        }
    }

    /// Clears active match outline when user clicks/selects in the terminal (`terminalFindWidget.ts:147,217`).
    pub(super) fn clear_active_find_decoration(&mut self) {
        if let Some(w) = self.find.as_mut() {
            w.state.active_visible = false;
        }
    }

    fn find_update(&mut self, scroll_to_active: bool, prefer_from_bottom: bool, cx: &mut Context<Self>) {
        let Some((query, find_input, prev_match, was_active)) = self.find.as_ref().map(|w| {
            (
                w.state.query.clone(),
                w.find_input.clone(),
                w.state.current.and_then(|i| w.state.matches.get(i).copied()),
                w.state.active_visible,
            )
        }) else {
            return;
        };

        let compiled = query.compile(&self.settings.word_separators);
        let target = match compiled {
            Err(err) => {
                find_input.update(cx, |i, cx| i.set_error(true, cx));
                if let Some(w) = self.find.as_mut() {
                    w.state.error = Some(err);
                    w.state.matches.clear();
                    w.state.current = None;
                    w.state.active_visible = false;
                    w.state.limit_hit = false;
                }
                None
            }
            Ok(matcher) => {
                find_input.update(cx, |i, cx| i.set_error(false, cx));
                let (matches, limit_hit) = search_screen(&self.instance.screen, &matcher, SEARCH_HIGHLIGHT_LIMIT);
                let current = if matches.is_empty() {
                    None
                } else if let Some(prev) = prev_match {
                    // Incremental refinement: keep nearest match at/after previous start, else last match.
                    matches
                        .iter()
                        .position(|m| m.start >= prev.start)
                        .or_else(|| Some(matches.len() - 1))
                } else if prefer_from_bottom {
                    // Code-OSS `terminalFindWidget.ts:145,178`: findPrevious starts from the bottom of the buffer.
                    Some(matches.len() - 1)
                } else {
                    Some(0)
                };
                let picked = current.map(|i| matches[i]);
                if let Some(w) = self.find.as_mut() {
                    w.state.error = None;
                    w.state.matches = matches;
                    w.state.current = current;
                    w.state.active_visible = current.is_some() && (scroll_to_active || was_active);
                    w.state.limit_hit = limit_hit;
                }
                picked
            }
        };

        if scroll_to_active && let Some(m) = target {
            self.scroll_to_match(m, cx);
        }
        cx.notify();
    }

    fn scroll_to_match(&mut self, m: TerminalMatch, cx: &mut Context<Self>) {
        if self.instance.screen.modes().alt_screen {
            return;
        }
        let scrollback = self.instance.screen.scrollback_len();
        let rows = usize::from(self.instance.screen.rows()).max(1);
        let top_line = scrollback.saturating_sub(self.scroll_offset.min(scrollback));
        let line = m.start.0;
        if line < top_line || line >= top_line + rows {
            let target_top = line.saturating_sub(rows / 2).min(scrollback);
            self.scroll_to_line(target_top, cx);
        }
    }

    fn apply_history_value(&mut self, value: String, cx: &mut Context<Self>) {
        if let Some(w) = self.find.as_mut() {
            w.state.query.pattern = value.clone();
            w.find_input.update(cx, |i, cx| i.set_text(&value, cx));
        }
        self.find_update(true, true, cx);
    }

    fn on_find_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = keystroke_name(&ev.keystroke);
        match key.as_str() {
            "escape" | "shift-escape" => {
                self.find_hide(window, cx);
                cx.stop_propagation();
            }
            // Code-OSS `terminal.find.contribution.ts:223-227`: Enter -> Find Previous in terminal find input.
            "enter" => {
                self.find_previous(window, cx);
                cx.stop_propagation();
            }
            // Code-OSS `terminal.find.contribution.ts:196-200`: Shift+Enter -> Find Next in terminal find input.
            "shift-enter" => {
                self.find_next(window, cx);
                cx.stop_propagation();
            }
            "f3" => {
                self.find_next(window, cx);
                cx.stop_propagation();
            }
            "shift-f3" => {
                self.find_previous(window, cx);
                cx.stop_propagation();
            }
            "ctrl-f" => {
                self.find_reveal(window, cx);
                cx.stop_propagation();
            }
            "alt-c" => {
                self.find_toggle_case(cx);
                cx.stop_propagation();
            }
            "alt-w" => {
                self.find_toggle_whole_word(cx);
                cx.stop_propagation();
            }
            "alt-r" => {
                self.find_toggle_regex(cx);
                cx.stop_propagation();
            }
            "up" => {
                let current = self
                    .find
                    .as_ref()
                    .map(|w| w.find_input.read(cx).text())
                    .unwrap_or_default();
                if let Some(entry) = self.find_history.prev(&current).map(str::to_string) {
                    self.apply_history_value(entry, cx);
                }
                cx.stop_propagation();
            }
            "down" => {
                if let Some(entry) = self.find_history.next().map(str::to_string) {
                    self.apply_history_value(entry, cx);
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    /// Renders the floating top-right terminal find widget (`terminalFindWidget.ts`, `simpleFindWidget.ts`).
    pub(super) fn render_find_widget(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let w = self.find.as_ref()?;
        let scale = ui_scale(cx);
        let has_matches = !w.state.matches.is_empty();

        let toggle_icon = |id: &'static str,
                           glyph: &'static str,
                           active: bool,
                           tip: &'static str,
                           on_click: fn(&mut TerminalView, &mut Context<TerminalView>) -> bool| {
            find_toggle_button(id, glyph, active, tip, cx).on_click(cx.listener(move |v, _, _, cx| {
                on_click(v, cx);
            }))
        };

        let find_box = div()
            .id("terminal-find-input-box")
            .debug_selector(|| "terminal-find-input-box".into())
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
                    .child(toggle_icon(
                        "terminal-find-case",
                        "case-sensitive",
                        w.state.query.match_case,
                        "Match Case (Alt+C)",
                        Self::find_toggle_case,
                    ))
                    .child(toggle_icon(
                        "terminal-find-word",
                        "whole-word",
                        w.state.query.whole_word,
                        "Match Whole Word (Alt+W)",
                        Self::find_toggle_whole_word,
                    ))
                    .child(toggle_icon(
                        "terminal-find-regex",
                        "regex",
                        w.state.query.is_regex,
                        "Use Regular Expression (Alt+R)",
                        Self::find_toggle_regex,
                    )),
            );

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
                find_action_button(
                    "terminal-find-prev",
                    "arrow-up",
                    has_matches,
                    false,
                    "Previous Match (Shift+F3)",
                    cx,
                )
                .on_click(cx.listener(|v, _, window, cx| {
                    v.find_previous(window, cx);
                })),
            )
            .child(
                find_action_button(
                    "terminal-find-next",
                    "arrow-down",
                    has_matches,
                    false,
                    "Next Match (F3)",
                    cx,
                )
                .on_click(cx.listener(|v, _, window, cx| {
                    v.find_next(window, cx);
                })),
            )
            .child(
                find_action_button(
                    "terminal-find-close",
                    "close",
                    true,
                    false,
                    "Close (Escape)",
                    cx,
                )
                .on_click(cx.listener(|v, _, window, cx| {
                    v.find_hide(window, cx);
                })),
            );

        let error_row = w.state.error.as_deref().map(|msg| find_error_banner(msg, cx));
        let right_offset: Pixels = px(SCROLLBAR_WIDTH * scale + WIDGET_RIGHT_GAP * scale);

        Some(
            find_widget_shell("terminal-find-widget", right_offset, FIND_HEIGHT, cx)
                .debug_selector(|| "terminal-find-widget".into())
                .on_key_down(cx.listener(Self::on_find_key_down))
                .child(
                    div()
                        .h(px(FIND_HEIGHT * scale))
                        .flex()
                        .items_start()
                        .child(div().flex_1().min_w_0().flex().flex_col().child(find_box))
                        .child(div().flex_none().flex().flex_col().child(find_actions)),
                )
                .children(error_row)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Workbench;
    use crate::colors::ThemeGlobal;
    use crate::scale::UiScale;
    use crate::settings::TerminalSettings;
    use edoctsur_theme::Theme;
    use gpui::{AppContext, TestAppContext, VisualTestContext};

    fn boot_terminal<'a>(
        cx: &'a mut TestAppContext,
        output: &[u8],
    ) -> (Entity<Workbench>, Entity<TerminalView>, &'a mut VisualTestContext) {
        cx.background_executor.allow_parking();
        let theme = Theme::load(
            &crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap();
        let settings = TerminalSettings::default();
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(theme));
            cx.set_global(UiScale(1.0));
            cx.set_global(settings.clone());
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(None, window, cx);
            wb.panel_tab = 3;
            wb.layout.panel_visible = true;
            let view = cx.new(|cx| {
                let mut v = TerminalView::new_headless(1, &settings, cx);
                v.instance.screen.advance(output);
                v
            });
            wb.subscribe_terminal_events(&view, window, cx);
            window.focus(&view.focus_handle(cx), cx);
            wb.terminals.push_group(view);
            wb
        });
        vcx.run_until_parked();
        let view = wb.read_with(vcx, |wb, _| wb.terminals.active_view().unwrap().clone());
        (wb, view, vcx)
    }

    #[gpui::test]
    fn ctrl_f_opens_and_finds_matches_including_scrollback(cx: &mut TestAppContext) {
        let mut out = String::from("needle in scrollback\r\n");
        for i in 0..30 {
            out.push_str(&format!("filler line {i}\r\n"));
        }
        out.push_str("needle in viewport one\r\n");
        out.push_str("needle in viewport two\r\n");

        let (_wb, view, vcx) = boot_terminal(cx, out.as_bytes());
        assert!(view.read_with(vcx, |v, _| v.find_state().is_none()));
        assert!(view.read_with(vcx, |v, _| v.instance.screen.scrollback_len() > 0));

        // Ctrl+F opens the find widget and focuses its input.
        vcx.simulate_keystrokes("ctrl-f");
        assert!(view.read_with(vcx, |v, _| v.find_is_visible()));
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()),
            "No results"
        );

        // Typing finds all 3 matches (including line 0 in scrollback).
        vcx.simulate_keystrokes("n e e d l e");
        let (count, first_line) = view.read_with(vcx, |v, _| {
            let s = v.find_state().unwrap();
            (s.matches.len(), s.matches[0].start.0)
        });
        assert_eq!(count, 3);
        assert_eq!(first_line, 0);
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()),
            "3 of 3"
        );

        // Navigating to match 1 of 3 scrolls up into scrollback.
        vcx.simulate_keystrokes("enter");
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()),
            "2 of 3"
        );
        vcx.simulate_keystrokes("enter");
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()),
            "1 of 3"
        );
        assert!(view.read_with(vcx, |v, _| v.scroll_offset > 0));
    }

    #[gpui::test]
    fn enter_and_shift_enter_move_and_wrap(cx: &mut TestAppContext) {
        let (_wb, view, vcx) = boot_terminal(cx, b"alpha one\r\nalpha two\r\nalpha three\r\n");
        vcx.simulate_keystrokes("ctrl-f");
        vcx.simulate_keystrokes("a l p h a");
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()),
            "3 of 3"
        );

        // Enter -> Find Previous (Code-OSS terminal.find.contribution.ts:224-227).
        vcx.simulate_keystrokes("enter");
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()),
            "2 of 3"
        );
        vcx.simulate_keystrokes("enter");
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()),
            "1 of 3"
        );
        // Wraps from first back to last.
        vcx.simulate_keystrokes("enter");
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()),
            "3 of 3"
        );

        // Shift+Enter -> Find Next (Code-OSS terminal.find.contribution.ts:197-200), wraps last -> first.
        vcx.simulate_keystrokes("shift-enter");
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()),
            "1 of 3"
        );
        vcx.simulate_keystrokes("shift-enter");
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()),
            "2 of 3"
        );
    }

    #[gpui::test]
    fn toggles_change_case_whole_word_and_regex_matching(cx: &mut TestAppContext) {
        let (_wb, view, vcx) = boot_terminal(cx, b"foo Foo foobar f123\r\n");
        vcx.simulate_keystrokes("ctrl-f");
        vcx.simulate_keystrokes("f o o");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().matches.len()), 3);

        // Alt+C toggles case sensitivity -> "foo" and "foo" in "foobar".
        vcx.simulate_keystrokes("alt-c");
        assert!(view.read_with(vcx, |v, _| v.find_state().unwrap().query.match_case));
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().matches.len()), 2);

        // Alt+W toggles whole word -> only standalone "foo".
        vcx.simulate_keystrokes("alt-w");
        assert!(view.read_with(vcx, |v, _| v.find_state().unwrap().query.whole_word));
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().matches.len()), 1);

        // Turn off case & whole word, enable regex (Alt+R) and match digits.
        vcx.simulate_keystrokes("alt-c alt-w alt-r");
        assert!(view.read_with(vcx, |v, _| v.find_state().unwrap().query.is_regex));
        vcx.simulate_keystrokes("ctrl-a f [ 0 - 9 ] +");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().matches.len()), 1);
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()),
            "1 of 1"
        );

        // Invalid regex reports error and clears matches.
        vcx.simulate_keystrokes("ctrl-a (");
        assert!(view.read_with(vcx, |v, _| v.find_state().unwrap().error.is_some()));
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().count_label()),
            "No results"
        );
    }

    #[gpui::test]
    fn close_hides_clears_highlights_and_refocuses_terminal(cx: &mut TestAppContext) {
        let (wb, view, vcx) = boot_terminal(cx, b"hello world hello\r\n");
        vcx.simulate_keystrokes("ctrl-f");
        vcx.simulate_keystrokes("h e l l o");
        assert_eq!(view.read_with(vcx, |v, _| v.find_state().unwrap().matches.len()), 2);

        // Escape closes find, clears highlights, and returns focus to the terminal.
        vcx.simulate_keystrokes("escape");
        assert!(view.read_with(vcx, |v, _| v.find_state().is_none()));
        assert!(vcx.update(|window, cx| view.focus_handle(cx).is_focused(window)));

        // Re-opening preserves last query, and hideFind command closes it too.
        vcx.simulate_keystrokes("ctrl-f");
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().query.pattern.clone()),
            "hello"
        );
        vcx.update(|window, cx| {
            wb.update(cx, |wb, cx| wb.run_command("workbench.action.terminal.hideFind", window, cx));
        });
        assert!(view.read_with(vcx, |v, _| v.find_state().is_none()));
        assert!(vcx.update(|window, cx| view.focus_handle(cx).is_focused(window)));
    }

    #[gpui::test]
    fn history_and_selection_seed_and_wrapped_lines(cx: &mut TestAppContext) {
        let (_wb, view, vcx) = boot_terminal(cx, b"");
        let cols = view.read_with(vcx, |v, _| usize::from(v.instance.screen.cols()));
        let prefix_len = cols.saturating_sub(4);
        let mut line = "a".repeat(prefix_len);
        line.push_str("WRAPTOKEN end\r\n");
        view.update(vcx, |v, cx| {
            v.instance.screen.advance(line.as_bytes());
            cx.notify();
        });

        // Search across wrapped line boundary.
        vcx.simulate_keystrokes("ctrl-f");
        vcx.simulate_keystrokes("W R A P T O K E N");
        let m = view.read_with(vcx, |v, _| v.find_state().unwrap().matches[0]);
        assert_eq!(m.start, (0, prefix_len as u16));
        assert_eq!(m.end, (1, 5));
        vcx.simulate_keystrokes("enter");

        // Second search pushed to history; Up arrow recalls previous term.
        vcx.simulate_keystrokes("ctrl-a e n d enter");
        vcx.simulate_keystrokes("up");
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().query.pattern.clone()),
            "end"
        );
        vcx.simulate_keystrokes("up");
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().query.pattern.clone()),
            "WRAPTOKEN"
        );
        vcx.simulate_keystrokes("escape");

        // Single-line selection seeds find input on Ctrl+F.
        view.update(vcx, |v, cx| {
            v.selection = Some(((1, 6), (1, 9))); // "end"
            cx.notify();
        });
        vcx.simulate_keystrokes("ctrl-f");
        assert_eq!(
            view.read_with(vcx, |v, _| v.find_state().unwrap().query.pattern.clone()),
            "end"
        );
    }
}
