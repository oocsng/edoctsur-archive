//! One-line text input that talks to the platform IME through gpui's EntityInputHandler.
use crate::text_line::{TextLine, byte_to_utf16, utf16_to_byte};
use gpui::{
    App, Bounds, Context, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Pixels, Point, Render, ShapedLine, TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div,
    fill, point, prelude::*, px, rgb, size,
};
use std::ops::Range;

pub struct LineInput {
    pub line: TextLine,
    focus_handle: FocusHandle,
    text_area: Option<Bounds<Pixels>>,
}

impl LineInput {
    pub fn new(cx: &mut Context<Self>) -> Self {
        LineInput {
            line: TextLine { text: String::new(), selection: 0..0, marked: None },
            focus_handle: cx.focus_handle(),
            text_area: None,
        }
    }

    /// Shapes the current text with the inherited text style; marked text gets an underline.
    fn shape(&self, window: &Window) -> ShapedLine {
        let st = window.text_style();
        let (marked_from, marked_to) = self.line.marked.clone().map_or((self.line.text.len(), self.line.text.len()), |m| (m.start, m.end));
        let runs: Vec<TextRun> = [(marked_from, false), (marked_to - marked_from, true), (self.line.text.len() - marked_to, false)]
            .into_iter()
            .filter(|(len, _)| *len > 0)
            .map(|(len, underlined)| TextRun {
                len,
                font: st.font(),
                color: st.color,
                background_color: None,
                underline: underlined.then(|| UnderlineStyle { thickness: px(1.), ..Default::default() }),
                strikethrough: None,
            })
            .collect();
        let font_px = st.font_size.to_pixels(window.rem_size());
        window.text_system().shape_line(self.line.text.clone().into(), font_px, &runs, None)
    }

    fn utf16(&self, r: &Range<usize>) -> Range<usize> {
        byte_to_utf16(&self.line.text, r.start)..byte_to_utf16(&self.line.text, r.end)
    }
}

impl Focusable for LineInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for LineInput {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _w: &mut Window, _cx: &mut Context<Self>) -> Option<String> {
        let (a, b) = (utf16_to_byte(&self.line.text, range.start), utf16_to_byte(&self.line.text, range.end));
        let (a, b) = (a.min(b), a.max(b));
        *adjusted = Some(self.utf16(&(a..b)));
        Some(self.line.text[a..b].to_string())
    }

    fn selected_text_range(&mut self, _ignore_disabled_input: bool, _w: &mut Window, _cx: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.utf16(&self.line.selection), reversed: false })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.line.marked.as_ref().map(|m| self.utf16(m))
    }

    fn unmark_text(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        self.line.unmark();
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _w: &mut Window, cx: &mut Context<Self>) {
        self.line.replace(range, text);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, new_text: &str, new_selected: Option<Range<usize>>, _w: &mut Window, cx: &mut Context<Self>) {
        self.line.replace_and_mark(range, new_text, new_selected);
        cx.notify();
    }

    fn bounds_for_range(&mut self, range: Range<usize>, element_bounds: Bounds<Pixels>, w: &mut Window, _cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let shaped = self.shape(w);
        let left = shaped.x_for_index(utf16_to_byte(&self.line.text, range.start));
        let right = shaped.x_for_index(utf16_to_byte(&self.line.text, range.end));
        Some(Bounds::new(
            point(element_bounds.left() + left, element_bounds.top()),
            size(right - left, element_bounds.size.height),
        ))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, w: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        let area = self.text_area?;
        let shaped = self.shape(w);
        Some(byte_to_utf16(&self.line.text, shaped.closest_index_for_x(p.x - area.left())))
    }
}

/// Canvas paint step: registers the IME handler, then draws the line and the caret.
fn paint_line(me: &Entity<LineInput>, focus: &FocusHandle, area: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    window.handle_input(focus, ElementInputHandler::new(area, me.clone()), cx);
    let (shaped, caret) = {
        let input = me.read(cx);
        (input.shape(window), input.line.selection.end)
    };
    let height = window.line_height();
    let _ = shaped.paint(area.origin, height, gpui::TextAlign::Left, None, window, cx);
    if focus.is_focused(window) {
        let caret_at = point(area.left() + shaped.x_for_index(caret), area.top());
        window.paint_quad(fill(Bounds::new(caret_at, size(px(1.5), height)), rgb(0xaeafad)));
    }
    me.update(cx, |input, _| input.text_area = Some(area));
}

impl Render for LineInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (me, focus) = (cx.entity(), self.focus_handle.clone());
        div()
            .id("line-input")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _w, cx| {
                if ev.keystroke.key == "backspace" {
                    this.line.backspace();
                    cx.notify();
                }
            }))
            .w_full()
            .px(px(8.))
            .child(canvas(|_area, _w, _cx| (), move |area, (), w, cx| paint_line(&me, &focus, area, w, cx)).w_full().h(window.line_height()))
    }
}
