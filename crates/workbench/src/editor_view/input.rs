//! Text and IME input. gpui hands the platform's UTF-16 offsets over; they are columns on the primary cursor's line.
use super::EditorView;
use super::element::shape;
use super::text::Display;
use edoctsur_editor::{Command, Selection, col_len, col_to_byte};
use edoctsur_text::{Position, Range as TextRange};
use gpui::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window, point, px, size};
use std::ops::Range;

impl EditorView {
    fn input_line(&self) -> u32 {
        self.state.primary().head.line
    }

    fn cols(&self, line: u32, r: &Range<usize>) -> TextRange {
        let len = self.state.buffer.line_len(line) as usize;
        let (a, z) = (r.start.min(len) as u32, r.end.min(len) as u32);
        TextRange { start: Position { line, column: a.min(z) }, end: Position { line, column: a.max(z) } }
    }

    /// With several cursors: how many columns before every cursor an IME step replaces, or None when it can't be told that way
    /// (the platform's range doesn't end at the primary caret). Without a range it is the composition so far.
    fn replace_prev(&self, range: &Option<Range<usize>>) -> Option<u32> {
        let head = self.state.primary().head;
        match range {
            None => Some(self.marked.map_or(0, |m| m.end.column - m.start.column)),
            Some(r) => {
                let r = self.cols(head.line, r);
                (self.state.primary().is_empty() && r.end == head && r.start.line == head.line).then(|| head.column - r.start.column)
            }
        }
    }

    fn compose(&mut self, text: &str, replace_prev: u32) {
        self.state.exec_with(Command::CompositionType { text: text.to_string(), replace_prev }, &self.lang.kinds());
    }

    /// The range an input call without an explicit range acts on: the composition, else the selection.
    fn default_target(&self) -> TextRange {
        self.marked.unwrap_or_else(|| self.state.primary().range())
    }
}

impl EntityInputHandler for EditorView {
    fn accepts_text_input(&self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        (!self.read_only || self.rename.as_ref().is_some_and(|r| r.input.is_some()))
            && !cx.try_global::<crate::app::ChordPending>().is_some_and(|c| c.0)
    }

    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _w: &mut Window, _cx: &mut Context<Self>) -> Option<String> {
        if let Some(input) = self.rename_input() {
            return Some(input.text_for_range(range, adjusted));
        }
        let line = self.input_line();
        let r = self.cols(line, &range);
        *adjusted = Some(r.start.column as usize..r.end.column as usize);
        Some(self.state.buffer.text_in(r))
    }

    fn selected_text_range(&mut self, _ignore_disabled_input: bool, _w: &mut Window, _cx: &mut Context<Self>) -> Option<UTF16Selection> {
        if let Some(input) = self.rename_input() {
            return Some(input.selection());
        }
        let line = self.input_line();
        let s = self.state.primary();
        let clamp = |p: Position| if p.line < line { 0 } else if p.line > line { self.state.buffer.line_len(line) } else { p.column } as usize;
        Some(UTF16Selection { range: clamp(s.start())..clamp(s.end()), reversed: s.head < s.anchor })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        if let Some(input) = self.rename_input() {
            return input.marked();
        }
        self.marked.map(|m| m.start.column as usize..m.end.column as usize)
    }

    fn unmark_text(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.rename_input_mut() {
            input.unmark();
            return cx.notify();
        }
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _w: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.rename_input_mut() {
            input.replace(range, text);
            return cx.notify();
        }
        if self.read_only {
            return;
        }
        self.mark_input();
        let composing = self.marked.is_some();
        let plain = range.is_none() && !composing;
        if plain && let (Some(c), None) = (text.chars().next(), text.chars().nth(1)) {
            self.hints.typed = Some(c);
        }
        if self.state.selections().len() > 1 && (range.is_some() || composing) && let Some(prev) = self.replace_prev(&range) {
            self.compose(text, prev);
            return self.edited(cx);
        }
        match (range, self.marked) {
            (Some(r), _) => {
                let target = self.cols(self.input_line(), &r);
                self.state.replace(target, text, composing);
            }
            (None, Some(m)) => self.state.replace(m, text, true),
            // plain typing goes to every cursor
            (None, None) => {
                self.state.exec_with(Command::Type(text.to_string()), &self.lang.kinds());
            }
        }
        self.edited(cx);
        if plain {
            self.suggest_typed(text, cx);
        }
    }

    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, new_text: &str, new_selected: Option<Range<usize>>, _w: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.rename_input_mut() {
            input.replace_and_mark(range, new_text, new_selected);
            return cx.notify();
        }
        if self.read_only {
            return;
        }
        if self.state.selections().len() > 1 && let Some(prev) = self.replace_prev(&range) {
            // every cursor composes the same text; a selection inside the composition can't be shown on all of them
            self.compose(new_text, prev);
            let head = self.state.primary().head;
            self.edited(cx);
            if !new_text.is_empty() {
                let start = Position { line: head.line, column: head.column.saturating_sub(col_len(new_text)) };
                self.marked = Some(TextRange { start, end: head });
            }
            return;
        }
        let target = match range {
            Some(r) => self.cols(self.input_line(), &r),
            None => self.default_target(),
        };
        self.state.replace(target, new_text, self.marked.is_some());
        let end = self.state.primary().head;
        let start = target.start;
        self.edited(cx);
        if new_text.is_empty() {
            return;
        }
        self.marked = Some(TextRange { start, end });
        if let Some(sel) = new_selected {
            let at = |o: usize| Position { line: start.line, column: start.column + o as u32 };
            self.state.exec(Command::SetCursors(vec![Selection { anchor: at(sel.start), head: at(sel.end) }]));
        }
    }

    fn bounds_for_range(&mut self, range: Range<usize>, element_bounds: Bounds<Pixels>, w: &mut Window, _cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        if let (Some(rename), Some(input)) = (self.rename.as_ref(), self.rename_input()) {
            let text = input.text();
            let shaped = shape(w, &self.font, &text, gpui::transparent_black());
            let x = |col: usize| f32::from(shaped.x_for_index(col_to_byte(&text, col as u32)));
            let (at_x, at_y) = self.point_at(w, rename.at);
            return Some(Bounds::new(point(element_bounds.left() + px(at_x + x(range.start)), element_bounds.top() + px(at_y)), size(px(x(range.end) - x(range.start)), px(self.font.line_height))));
        }
        let line = self.input_line();
        let text = self.state.buffer.line(line);
        let d = Display::new(&text, self.state.options.tab_size);
        let shaped = shape(w, &self.font, &d.text, gpui::transparent_black());
        let x = |col: usize| f32::from(shaped.x_for_index(d.to_display(col_to_byte(&text, col as u32))));
        let (left, right) = (x(range.start), x(range.end));
        Some(Bounds::new(
            point(element_bounds.left() + px(self.gutter + left - self.scroll_x), element_bounds.top() + px(self.line_top(line) - self.scroll_y)),
            size(px(right - left), px(self.font.line_height)),
        ))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, w: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        let pos = self.position_at(p, w);
        Some(pos.column as usize)
    }
}
