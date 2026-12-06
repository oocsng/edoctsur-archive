//! Painting and mouse handling. Only the visible lines are shaped; gpui caches shaped lines between frames.
use super::gutter::{gutter_width, line_numbers_width};
use super::syntax::{Run, line_runs};
use super::text::Display;
use super::{BLINK_MS, Drag, EditorFont, EditorView, SCROLLBAR_WIDTH};
use crate::colors::{ThemeGlobal, color, hsla};
use crate::scale::ui_scale;
use edoctsur_editor::{Command, Selection, brackets_in, col_len, col_to_byte, indent_guides, matching_bracket, word_at};
use edoctsur_syntax::{FontStyle, TokenStyle};
use edoctsur_text::{Position, Range as TextRange};
use edoctsur_theme::Rgba;
use gpui::{
    Bounds, ContentMask, Context, DispatchPhase, ElementInputHandler, FontWeight, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollEvent,
    ShapedLine, StrikethroughStyle, TextAlign, TextRun, UnderlineStyle, Window, fill, point, px, quad, size,
};
use std::ops::Range;

/// One colour, no styles: line numbers, whitespace marks and measuring.
pub(super) fn shape(window: &Window, font: &EditorFont, text: &str, color: Hsla) -> ShapedLine {
    let one = Run { len: text.len(), style: TokenStyle { foreground: Rgba { r: 0, g: 0, b: 0, a: 255 }, font_style: FontStyle::NONE }, marked: false };
    let runs: Vec<TextRun> = (!text.is_empty()).then(|| TextRun { color, ..text_run(font, &one) }).into_iter().collect();
    window.text_system().shape_line(text.to_string().into(), px(font.size), &runs, None)
}

/// Bold, italic, underline and strikethrough come from the token style; composition text is underlined.
fn text_run(font: &EditorFont, r: &Run) -> TextRun {
    let color = hsla(r.style.foreground);
    let has = |s| r.style.font_style.contains(s);
    let mut f = font.font.clone();
    if has(FontStyle::BOLD) {
        f.weight = FontWeight::BOLD;
    }
    if has(FontStyle::ITALIC) {
        f.style = gpui::FontStyle::Italic;
    }
    TextRun {
        len: r.len,
        font: f,
        color,
        background_color: None,
        underline: (r.marked || has(FontStyle::UNDERLINE)).then(|| UnderlineStyle { thickness: px(1.0), color: Some(color), wavy: false }),
        strikethrough: has(FontStyle::STRIKETHROUGH).then(|| StrikethroughStyle { thickness: px(1.0), color: Some(color) }),
    }
}

fn shape_runs(window: &Window, font: &EditorFont, text: &str, runs: &[Run]) -> ShapedLine {
    let runs: Vec<TextRun> = runs.iter().map(|r| text_run(font, r)).collect();
    window.text_system().shape_line(text.to_string().into(), px(font.size), &runs, None)
}

struct Shaped {
    line: u32,
    text: String,
    display: Display,
    shaped: ShapedLine,
}

impl Shaped {
    /// x offset (px, unscrolled) of a UTF-16 column.
    fn x_at(&self, column: u32) -> f32 {
        f32::from(self.shaped.x_for_index(self.display.to_display(col_to_byte(&self.text, column))))
    }
}

impl EditorView {
    pub(super) fn paint(&mut self, b: Bounds<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let fg = color(cx, "editor.foreground");
        let font = self.font.clone();
        let line_h = font.line_height;
        self.bounds = b;
        let scale = ui_scale(cx);
        let scrollbar_w = SCROLLBAR_WIDTH * scale;
        let digit_w = f32::from(shape(window, &font, "0", fg).width);
        let n = self.state.buffer.line_count();
        let gutter = gutter_width(n, digit_w, line_h, scale);
        self.gutter = gutter;
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        let view_w = (w - gutter - scrollbar_w).max(0.0);

        // Scrolling: vertical first (decides which lines exist), then horizontal from the shaped lines.
        let head = self.state.primary().head;
        if self.reveal {
            let top = head.line as f32 * line_h;
            if top < self.scroll_y {
                self.scroll_y = top;
            } else if top + line_h > self.scroll_y + h {
                self.scroll_y = top + line_h - h;
            }
        }
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll());
        let first = (self.scroll_y / line_h).floor() as u32;
        let end = (((self.scroll_y + h) / line_h).ceil() as u32).min(n);
        let tab = self.state.options.tab_size;

        // Syntax: feed the edits to the token cache, then tokenize to the last visible line within the frame budget.
        self.lang.sync_edits(&mut self.state.buffer);
        if !self.lang.tokenize(&self.state.buffer, end.saturating_sub(1)) {
            let me = cx.entity();
            window.on_next_frame(move |_, cx| me.update(cx, |_, cx| cx.notify()));
        }
        let (default_style, bracket_colors, unexpected) = {
            let theme = &cx.global::<ThemeGlobal>().0;
            let rgba = |key: &str| theme.color(key).unwrap_or(Rgba { r: 255, g: 0, b: 255, a: 255 });
            (
                TokenStyle { foreground: rgba("editor.foreground"), font_style: FontStyle::NONE },
                [1, 2, 3, 4, 5, 6].map(|i| rgba(&format!("editorBracketHighlight.foreground{i}"))),
                rgba("editorBracketHighlight.unexpectedBracket.foreground"),
            )
        };
        let kinds = self.lang.kinds();
        let config = self.lang.config.clone();
        let brackets = config.as_deref().map(|c| brackets_in(&self.state.buffer, c, &kinds, first..end)).unwrap_or_default();
        let marked_cols = self.marked_ranges();
        let lines: Vec<Shaped> = (first..end)
            .map(|line| {
                let text = self.state.buffer.line(line);
                let display = Display::new(&text, tab);
                let br: Vec<(Range<u32>, Rgba)> = brackets
                    .iter()
                    .filter(|b| b.range.start.line == line && b.range.end.line == line)
                    .map(|b| (b.range.start.column..b.range.end.column, if b.unmatched { unexpected } else { bracket_colors[b.depth as usize % 6] }))
                    .collect();
                let mk: Vec<Range<u32>> = marked_cols.iter().filter(|(l, _)| *l == line).map(|(_, r)| r.clone()).collect();
                let runs = line_runs(&text, &display, self.lang.tokens(line), default_style, &br, &mk);
                let shaped = shape_runs(window, &font, &display.text, &runs);
                Shaped { line, text, display, shaped }
            })
            .collect();
        let guides = indent_guides(&self.state.buffer, tab, config.as_deref().is_some_and(|c| c.off_side), first..end, head.line);
        let widest = lines.iter().map(|l| f32::from(l.shaped.width)).fold(0.0, f32::max);
        if self.reveal {
            if let Some(l) = lines.iter().find(|l| l.line == head.line) {
                let x = l.x_at(head.column);
                if x < self.scroll_x {
                    self.scroll_x = (x - 30.0 * scale).max(0.0);
                } else if x + 2.0 * scale > self.scroll_x + view_w {
                    self.scroll_x = x + 2.0 * scale - view_w + 30.0 * scale;
                }
            }
            self.reveal = false;
        }
        self.scroll_x = self.scroll_x.clamp(0.0, (widest + 32.0 * scale - view_w).max(0.0));

        let focused = self.focus.is_focused(window);
        let sels: Vec<Selection> = self.state.selections().to_vec();
        let (origin, lh) = (b.origin, px(line_h));
        let content = Bounds::new(point(origin.x + px(gutter), origin.y), size(px(view_w), b.size.height));
        let text_x = origin.x + px(gutter - self.scroll_x);
        let y_of = |line: u32| origin.y + px(line as f32 * line_h - self.scroll_y);
        let blink_on = (self.last_input.elapsed().as_millis() as u64 / BLINK_MS).is_multiple_of(2);
        let (hl_bg, hl_border) = (color(cx, "editor.lineHighlightBackground"), color(cx, "editor.lineHighlightBorder"));
        let sel_bg = color(cx, if focused { "editor.selectionBackground" } else { "editor.inactiveSelectionBackground" });
        let cursor = color(cx, "editorCursor.foreground");
        let (guide, guide_active, ws) = (color(cx, "editorIndentGuide.background1"), color(cx, "editorIndentGuide.activeBackground1"), color(cx, "editorWhitespace.foreground"));
        let (match_bg, match_border) = (color(cx, "editorBracketMatch.background"), color(cx, "editorBracketMatch.border"));
        let matches: Vec<(TextRange, TextRange)> = config
            .as_deref()
            .map(|c| sels.iter().filter(|s| s.is_empty() && (first..end).contains(&s.head.line)).filter_map(|s| matching_bracket(&self.state.buffer, c, &kinds, s.head)).collect())
            .unwrap_or_default();
        let (dot, arrow) = (shape(window, &font, "\u{b7}", ws), shape(window, &font, "\u{2192}", ws));

        window.handle_input(&self.focus, ElementInputHandler::new(b, cx.entity()), cx);
        window.with_content_mask(Some(ContentMask { bounds: content }), |window| {
            for l in &lines {
                let y = y_of(l.line);
                if sels.iter().any(|s| s.is_empty() && s.head.line == l.line) {
                    let row = Bounds::new(point(content.origin.x, y), size(px(view_w), lh));
                    window.paint_quad(fill(row, hl_bg));
                    window.paint_quad(quad(row, 0.0, gpui::transparent_black(), 2.0 * scale, hl_border, gpui::BorderStyle::Solid));
                }
                for s in sels.iter().filter(|s| !s.is_empty() && s.start().line <= l.line && l.line <= s.end().line) {
                    let from = if l.line == s.start().line { l.x_at(s.start().column) } else { 0.0 };
                    let mut to = if l.line == s.end().line { l.x_at(s.end().column) } else { l.x_at(col_len(&l.text)) };
                    if l.line < s.end().line {
                        to += digit_w; // the selected line break
                    }
                    window.paint_quad(fill(Bounds::new(point(text_x + px(from), y), size(px(to - from), lh)), sel_bg));
                }
                if let Some(g) = guides.get((l.line - first) as usize) {
                    for level in 0..g.levels {
                        let x = text_x + px(level as f32 * tab as f32 * digit_w);
                        window.paint_quad(fill(Bounds::new(point(x, y), size(px(1.0), lh)), if g.active == Some(level) { guide_active } else { guide }));
                    }
                }
                for r in matches.iter().flat_map(|(a, b)| [a, b]).filter(|r| r.start.line == l.line && r.end.line == l.line) {
                    let (x0, x1) = (l.x_at(r.start.column), l.x_at(r.end.column));
                    window.paint_quad(quad(Bounds::new(point(text_x + px(x0), y), size(px(x1 - x0), lh)), 0.0, match_bg, 1.0, match_border, gpui::BorderStyle::Solid));
                }
                let _ = l.shaped.paint(point(text_x, y), lh, TextAlign::Left, None, window, cx);
                // renderWhitespace "selection": spaces and tabs inside a selection
                for s in sels.iter().filter(|s| !s.is_empty() && s.start().line <= l.line && l.line <= s.end().line) {
                    let from = if l.line == s.start().line { s.start().column } else { 0 };
                    let to = if l.line == s.end().line { s.end().column } else { u32::MAX };
                    let mut col = 0;
                    for (byte, c) in l.text.char_indices() {
                        if col >= to {
                            break;
                        }
                        if col >= from && (c == ' ' || c == '\t') {
                            let x = f32::from(l.shaped.x_for_index(l.display.to_display(byte)));
                            let _ = (if c == ' ' { &dot } else { &arrow }).paint(point(text_x + px(x), y), lh, TextAlign::Left, None, window, cx);
                        }
                        col += c.len_utf16() as u32;
                    }
                }
                if focused && blink_on {
                    for s in sels.iter().filter(|s| s.head.line == l.line) {
                        window.paint_quad(fill(Bounds::new(point(text_x + px(l.x_at(s.head.column)), y), size(px(2.0 * scale), lh)), cursor));
                    }
                }
            }
        });

        // Line numbers, right-aligned in their column after the glyph margin.
        let numbers_right = origin.x + px(line_h + line_numbers_width(n, digit_w));
        for l in &lines {
            let active = l.line == head.line;
            let num = shape(window, &font, &(l.line + 1).to_string(), color(cx, if active { "editorLineNumber.activeForeground" } else { "editorLineNumber.foreground" }));
            let _ = num.paint(point(numbers_right - num.width, y_of(l.line)), lh, TextAlign::Left, None, window, cx);
        }

        if let Some((track, top, len)) = self.slider(scale) {
            let key = match (&self.drag, self.slider_hover) {
                (Some(Drag::Slider(_)), _) => "scrollbarSlider.activeBackground",
                (_, true) => "scrollbarSlider.hoverBackground",
                _ => "scrollbarSlider.background",
            };
            debug_assert!(top + len <= track + 0.5);
            window.paint_quad(fill(Bounds::new(point(b.right() - px(scrollbar_w), origin.y + px(top)), size(px(scrollbar_w), px(len))), color(cx, key)));
        }

        self.listen_mouse(b, window, cx);
        if let Some(t) = self.input_at.take() {
            eprintln!("edoctsur: input to end of paint {:.2} ms", t.elapsed().as_secs_f64() * 1000.0);
        }
    }

    /// The IME composition on every cursor's line (UTF-16 columns): all cursors compose the same text.
    fn marked_ranges(&self) -> Vec<(u32, Range<u32>)> {
        let Some(m) = self.marked else { return vec![] };
        let sels = self.state.selections();
        if sels.len() < 2 {
            return vec![(m.start.line, m.start.column..m.end.column)];
        }
        let len = m.end.column - m.start.column;
        sels.iter().map(|s| (s.head.line, s.head.column.saturating_sub(len)..s.head.column)).collect()
    }

    fn listen_mouse(&self, b: Bounds<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let line_h = self.font.line_height;
        let me = cx.entity();
        window.on_mouse_event({
            let me = me.clone();
            move |ev: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left && b.contains(&ev.position) {
                    me.update(cx, |v, cx| v.mouse_down(ev, window, cx));
                }
            }
        });
        window.on_mouse_event({
            let me = me.clone();
            move |ev: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    me.update(cx, |v, cx| v.mouse_move(ev, window, cx));
                }
            }
        });
        window.on_mouse_event({
            let me = me.clone();
            move |ev: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
                    me.update(cx, |v, cx| {
                        if v.drag.take().is_some() {
                            cx.notify();
                        }
                    });
                }
            }
        });
        window.on_mouse_event(move |ev: &ScrollEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && b.contains(&ev.position) {
                let d = ev.delta.pixel_delta(px(line_h));
                // wheel up is positive; the system's lines-per-notch setting (3 by default) is already in the delta
                me.update(cx, |v, cx| v.scroll_by(-f32::from(d.x), -f32::from(d.y), cx));
            }
        });
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let b = self.bounds;
        if f32::from(ev.position.x - b.origin.x) >= f32::from(b.size.width) - SCROLLBAR_WIDTH * ui_scale(cx) {
            self.scrollbar_down(f32::from(ev.position.y - b.origin.y), cx);
            return;
        }
        self.marked = None;
        let pos = self.position_at(ev.position, window);
        let st = &mut self.state;
        let anchor = match ev.click_count {
            1 if ev.modifiers.alt => {
                let mut all = vec![Selection::caret(pos)];
                all.extend_from_slice(st.selections());
                st.exec(Command::SetCursors(all));
                self.last_input = std::time::Instant::now();
                cx.notify();
                return;
            }
            1 if ev.modifiers.shift => st.primary().anchor,
            1 => pos,
            2 => {
                let line = st.buffer.line(pos.line);
                let (a, z) = word_at(&line, pos.column, &st.options.word_separators).unwrap_or((pos.column, pos.column));
                self.drag = Some(Drag::Text(Position { line: pos.line, column: a }));
                self.select_to(Position { line: pos.line, column: a }, Position { line: pos.line, column: z }, cx);
                return;
            }
            _ => {
                let a = Position { line: pos.line, column: 0 };
                let z = if pos.line + 1 < st.buffer.line_count() { Position { line: pos.line + 1, column: 0 } } else { Position { line: pos.line, column: st.buffer.line_len(pos.line) } };
                self.drag = Some(Drag::Text(a));
                self.select_to(a, z, cx);
                return;
            }
        };
        self.drag = Some(Drag::Text(anchor));
        self.select_to(anchor, pos, cx);
    }

    fn scrollbar_down(&mut self, y: f32, cx: &mut Context<Self>) {
        let Some((track, top, len)) = self.slider(ui_scale(cx)) else { return };
        if y >= top && y <= top + len {
            self.drag = Some(Drag::Slider(y - top));
        } else {
            // a click on the track pages towards it
            self.scroll_by(0.0, if y < top { -track } else { track }, cx);
        }
    }

    fn mouse_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let b = self.bounds;
        let (x, y) = (f32::from(ev.position.x - b.origin.x), f32::from(ev.position.y - b.origin.y));
        if ev.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
        }
        match self.drag {
            Some(Drag::Text(anchor)) => {
                // dragging past an edge scrolls
                let over = if y < 0.0 { y } else { (y - f32::from(b.size.height)).max(0.0) };
                if over != 0.0 {
                    self.scroll_by(0.0, over / 2.0, cx);
                }
                let head = self.position_at(ev.position, window);
                self.select_to(anchor, head, cx);
            }
            Some(Drag::Slider(grab)) => {
                if let Some((track, _, len)) = self.slider(ui_scale(cx)) {
                    let top = (y - grab).clamp(0.0, track - len);
                    self.scroll_y = top / (track - len).max(1.0) * self.max_scroll();
                    cx.notify();
                }
            }
            None => {
                let scale = ui_scale(cx);
                let over = x >= f32::from(b.size.width) - SCROLLBAR_WIDTH * scale && self.slider(scale).is_some_and(|(_, top, len)| y >= top && y <= top + len);
                if over != self.slider_hover {
                    self.slider_hover = over;
                    cx.notify();
                }
            }
        }
    }
}
