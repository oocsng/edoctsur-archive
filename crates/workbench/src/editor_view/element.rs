//! Painting and mouse handling. Only the visible lines are shaped; gpui caches shaped lines between frames.
use super::gutter::{gutter_width, line_numbers_width};
use super::text::Display;
use super::{BLINK_MS, Drag, EditorFont, EditorView, SCROLLBAR_WIDTH};
use crate::colors::color;
use edoctsur_editor::{Command, Selection, col_len, col_to_byte, word_at};
use edoctsur_text::Position;
use gpui::{
    Bounds, ContentMask, Context, DispatchPhase, ElementInputHandler, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollEvent,
    ShapedLine, TextAlign, TextRun, UnderlineStyle, Window, fill, point, px, quad, size,
};

pub(super) fn shape(window: &Window, font: &EditorFont, text: &str, color: Hsla) -> ShapedLine {
    shape_marked(window, font, text, color, None)
}

/// Like `shape`, with an underline under a byte range: the IME composition.
fn shape_marked(window: &Window, font: &EditorFont, text: &str, color: Hsla, marked: Option<std::ops::Range<usize>>) -> ShapedLine {
    let run = |len: usize, underlined: bool| TextRun {
        len,
        font: font.font.clone(),
        color,
        background_color: None,
        underline: underlined.then(|| UnderlineStyle { thickness: px(1.0), color: Some(color), wavy: false }),
        strikethrough: None,
    };
    let m = marked.unwrap_or(0..0);
    let runs: Vec<TextRun> = [(m.start, false), (m.end - m.start, true), (text.len() - m.end, false)].into_iter().filter(|(len, _)| *len > 0).map(|(len, u)| run(len, u)).collect();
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
        let digit_w = f32::from(shape(window, &font, "0", fg).width);
        let n = self.state.buffer.line_count();
        let gutter = gutter_width(n, digit_w, line_h);
        self.gutter = gutter;
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        let view_w = (w - gutter - SCROLLBAR_WIDTH).max(0.0);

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
        let lines: Vec<Shaped> = (first..end)
            .map(|line| {
                let text = self.state.buffer.line(line);
                let display = Display::new(&text, tab);
                let marked = self.marked.filter(|m| m.start.line == line).map(|m| display.to_display(col_to_byte(&text, m.start.column))..display.to_display(col_to_byte(&text, m.end.column)));
                let shaped = shape_marked(window, &font, &display.text, fg, marked);
                Shaped { line, text, display, shaped }
            })
            .collect();
        let widest = lines.iter().map(|l| f32::from(l.shaped.width)).fold(0.0, f32::max);
        if self.reveal {
            if let Some(l) = lines.iter().find(|l| l.line == head.line) {
                let x = l.x_at(head.column);
                if x < self.scroll_x {
                    self.scroll_x = (x - 30.0).max(0.0);
                } else if x + 2.0 > self.scroll_x + view_w {
                    self.scroll_x = x + 2.0 - view_w + 30.0;
                }
            }
            self.reveal = false;
        }
        self.scroll_x = self.scroll_x.clamp(0.0, (widest + 32.0 - view_w).max(0.0));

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

        window.handle_input(&self.focus, ElementInputHandler::new(b, cx.entity()), cx);
        window.with_content_mask(Some(ContentMask { bounds: content }), |window| {
            for l in &lines {
                let y = y_of(l.line);
                if sels.iter().any(|s| s.is_empty() && s.head.line == l.line) {
                    let row = Bounds::new(point(content.origin.x, y), size(px(view_w), lh));
                    window.paint_quad(fill(row, hl_bg));
                    window.paint_quad(quad(row, 0.0, gpui::transparent_black(), 2.0, hl_border, gpui::BorderStyle::Solid));
                }
                for s in sels.iter().filter(|s| !s.is_empty() && s.start().line <= l.line && l.line <= s.end().line) {
                    let from = if l.line == s.start().line { l.x_at(s.start().column) } else { 0.0 };
                    let mut to = if l.line == s.end().line { l.x_at(s.end().column) } else { l.x_at(col_len(&l.text)) };
                    if l.line < s.end().line {
                        to += digit_w; // the selected line break
                    }
                    window.paint_quad(fill(Bounds::new(point(text_x + px(from), y), size(px(to - from), lh)), sel_bg));
                }
                let _ = l.shaped.paint(point(text_x, y), lh, TextAlign::Left, None, window, cx);
                if focused && blink_on {
                    for s in sels.iter().filter(|s| s.head.line == l.line) {
                        window.paint_quad(fill(Bounds::new(point(text_x + px(l.x_at(s.head.column)), y), size(px(2.0), lh)), cursor));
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

        if let Some((track, top, len)) = self.slider() {
            let key = match (&self.drag, self.slider_hover) {
                (Some(Drag::Slider(_)), _) => "scrollbarSlider.activeBackground",
                (_, true) => "scrollbarSlider.hoverBackground",
                _ => "scrollbarSlider.background",
            };
            debug_assert!(top + len <= track + 0.5);
            window.paint_quad(fill(Bounds::new(point(b.right() - px(SCROLLBAR_WIDTH), origin.y + px(top)), size(px(SCROLLBAR_WIDTH), px(len))), color(cx, key)));
        }

        self.listen_mouse(b, window, cx);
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
        if f32::from(ev.position.x - b.origin.x) >= f32::from(b.size.width) - SCROLLBAR_WIDTH {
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
        let Some((track, top, len)) = self.slider() else { return };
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
                if let Some((track, _, len)) = self.slider() {
                    let top = (y - grab).clamp(0.0, track - len);
                    self.scroll_y = top / (track - len).max(1.0) * self.max_scroll();
                    cx.notify();
                }
            }
            None => {
                let over = x >= f32::from(b.size.width) - SCROLLBAR_WIDTH && self.slider().is_some_and(|(_, top, len)| y >= top && y <= top + len);
                if over != self.slider_hover {
                    self.slider_hover = over;
                    cx.notify();
                }
            }
        }
    }
}
