//! Reusable single-line text input (own focus, IME, clipboard, horizontal scroll) and its line model.
use crate::app::{ChordPending, keystroke_name};
use crate::colors::{color, hsla, rgba_or};
use crate::keymap::{default_command_for, editor_command};
use crate::scale::ui_scale;
use edoctsur_editor::{Command, EditorState, Selection, col_len, col_to_byte};
use edoctsur_text::{Buffer, Position, Range as TextRange};
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, ShapedLine, SharedString, Styled,
    TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div, fill, font, point, px, size,
};
use std::ops::Range;

// source: .cache/code-oss/src/vs/editor/contrib/find/browser/findWidget.css (.monaco-inputbox height/padding)
const HEIGHT: f32 = 26.0;
const FONT_SIZE: f32 = 13.0;
const PAD_X: f32 = 4.0;
const PAD_Y: f32 = 2.0;
const BORDER: f32 = 1.0;
const RADIUS: f32 = 2.0;
const CARET_WIDTH: f32 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextInputEvent {
    Changed,
}

/// One-line text model: an `EditorState` over a single line, plus its IME composition range.
pub(crate) struct LineModel {
    state: EditorState,
    marked: Option<TextRange>,
}

impl LineModel {
    /// With all of the text selected.
    pub(crate) fn new(text: &str) -> Self {
        let mut state = EditorState::new(Buffer::from_bytes(strip(text).as_bytes()).unwrap_or_default());
        state.exec(Command::SelectAll);
        Self { state, marked: None }
    }

    pub(crate) fn text(&self) -> String {
        self.state.buffer.line(0)
    }

    pub(crate) fn primary(&self) -> Selection {
        self.state.primary()
    }

    fn version(&self) -> u64 {
        self.state.buffer.version()
    }

    fn set_text(&mut self, text: &str) {
        self.state = EditorState::new(Buffer::from_bytes(strip(text).as_bytes()).unwrap_or_default());
        self.state.exec(Command::SelectAll);
        self.marked = None;
    }

    fn select_all(&mut self) {
        self.state.exec(Command::SelectAll);
        self.marked = None;
    }

    fn selected_text(&self) -> String {
        self.state.buffer.text_in(self.state.primary().range())
    }

    fn set_selection(&mut self, anchor: u32, head: u32) {
        let len = self.state.buffer.line_len(0);
        let at = |c: u32| Position { line: 0, column: c.min(len) };
        self.state.exec(Command::SetCursors(vec![Selection { anchor: at(anchor), head: at(head) }]));
        self.marked = None;
    }

    fn cols(&self, r: &Range<usize>) -> TextRange {
        let len = self.state.buffer.line_len(0) as usize;
        let (a, z) = (r.start.min(len) as u32, r.end.min(len) as u32);
        TextRange { start: Position { line: 0, column: a.min(z) }, end: Position { line: 0, column: a.max(z) } }
    }

    /// What an input call replaces: its range, else the composition, else the selection.
    fn target(&self, range: Option<Range<usize>>) -> TextRange {
        range.map(|r| self.cols(&r)).or(self.marked).unwrap_or_else(|| self.state.primary().range())
    }

    pub(crate) fn text_for_range(&self, range: Range<usize>, adjusted: &mut Option<Range<usize>>) -> String {
        let r = self.cols(&range);
        *adjusted = Some(r.start.column as usize..r.end.column as usize);
        self.state.buffer.text_in(r)
    }

    pub(crate) fn selection(&self) -> UTF16Selection {
        let s = self.state.primary();
        UTF16Selection { range: s.start().column as usize..s.end().column as usize, reversed: s.head < s.anchor }
    }

    pub(crate) fn marked(&self) -> Option<Range<usize>> {
        self.marked.map(|m| m.start.column as usize..m.end.column as usize)
    }

    pub(crate) fn unmark(&mut self) {
        self.marked = None;
    }

    pub(crate) fn replace(&mut self, range: Option<Range<usize>>, text: &str) {
        let target = self.target(range);
        self.state.replace(target, &strip(text), self.marked.is_some());
        self.marked = None;
    }

    pub(crate) fn replace_and_mark(&mut self, range: Option<Range<usize>>, text: &str, selected: Option<Range<usize>>) {
        let (target, text) = (self.target(range), strip(text));
        self.state.replace(target, &text, self.marked.is_some());
        self.marked = None;
        if text.is_empty() {
            return;
        }
        self.marked = Some(TextRange { start: target.start, end: self.state.primary().head });
        if let Some(sel) = selected {
            let at = |o: usize| Position { line: 0, column: target.start.column + o as u32 };
            self.state.exec(Command::SetCursors(vec![Selection { anchor: at(sel.start), head: at(sel.end) }]));
        }
    }

    /// Moving, selecting all and deleting; anything else is not the field's.
    pub(crate) fn key(&mut self, key: &str) -> bool {
        let Some(cmd) = default_command_for(key).and_then(|id| editor_command(id, 1)) else { return false };
        if !matches!(
            cmd,
            Command::CursorLeft { .. }
                | Command::CursorRight { .. }
                | Command::CursorWordStartLeft { .. }
                | Command::CursorWordEndRight { .. }
                | Command::CursorHome { .. }
                | Command::CursorEnd { .. }
                | Command::SelectAll
                | Command::DeleteLeft
                | Command::DeleteRight
                | Command::DeleteWordLeft
                | Command::DeleteWordRight
        ) {
            return false;
        }
        self.state.exec(cmd);
        self.marked = None;
        true
    }
}

fn strip(text: &str) -> String {
    text.replace(['\r', '\n'], "")
}

fn ui_font() -> gpui::Font {
    let mut f = font("Segoe UI");
    f.weight = FontWeight::NORMAL;
    f
}

fn shape_text(window: &Window, text: &str, font_size: f32, fg: Hsla, marked: Option<Range<usize>>) -> ShapedLine {
    if text.is_empty() {
        return window.text_system().shape_line(SharedString::default(), px(font_size), &[], None);
    }
    let f = ui_font();
    let make = |len: usize, underline: bool| TextRun {
        len,
        font: f.clone(),
        color: fg,
        background_color: None,
        underline: underline.then(|| UnderlineStyle { thickness: px(1.0), color: Some(fg), wavy: false }),
        strikethrough: None,
    };
    let mut runs = Vec::new();
    if let Some(m) = marked {
        let a = col_to_byte(text, m.start as u32);
        let b = col_to_byte(text, m.end as u32);
        if a > 0 {
            runs.push(make(a, false));
        }
        if b > a {
            runs.push(make(b - a, true));
        }
        if b < text.len() {
            runs.push(make(text.len() - b, false));
        }
    } else {
        runs.push(make(text.len(), false));
    }
    window.text_system().shape_line(text.to_string().into(), px(font_size), &runs, None)
}

pub struct TextInput {
    model: LineModel,
    placeholder: SharedString,
    focus: FocusHandle,
    error: bool,
    read_only: bool,
    scroll_x: f32,
    reveal: bool,
    inner_bounds: Bounds<Pixels>,
    height: f32,
    inset_right: f32,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            model: LineModel::new(""),
            placeholder: placeholder.into(),
            focus: cx.focus_handle(),
            error: false,
            read_only: false,
            scroll_x: 0.0,
            reveal: false,
            inner_bounds: Bounds::default(),
            height: HEIGHT,
            inset_right: 0.0,
        }
    }

    /// A box `height` tall that keeps `inset_right` clear for buttons drawn over its end.
    pub(crate) fn sized(mut self, height: f32, inset_right: f32) -> Self {
        (self.height, self.inset_right) = (height, inset_right);
        self
    }

    pub fn text(&self) -> String {
        self.model.text()
    }

    /// Replaces the text and selects all without emitting `TextInputEvent::Changed`.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.model.set_text(text);
        self.reveal = true;
        cx.notify();
    }

    /// Replaces the text and places the caret at the end without emitting `TextInputEvent::Changed`.
    pub fn set_text_at_end(&mut self, text: &str, cx: &mut Context<Self>) {
        self.model.set_text(text);
        let end = self.model.primary().end().column;
        self.model.set_selection(end, end);
        self.reveal = true;
        cx.notify();
    }

    pub fn placeholder(&self) -> &str {
        self.placeholder.as_ref()
    }

    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) {
        let placeholder = placeholder.into();
        if self.placeholder != placeholder {
            self.placeholder = placeholder;
            cx.notify();
        }
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.model.select_all();
        self.reveal = true;
        cx.notify();
    }

    pub fn set_error(&mut self, error: bool, cx: &mut Context<Self>) {
        if self.error != error {
            self.error = error;
            cx.notify();
        }
    }

    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    fn after_edit(&mut self, changed: bool, cx: &mut Context<Self>) {
        self.reveal = true;
        if changed {
            cx.emit(TextInputEvent::Changed);
        }
        cx.notify();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let key = keystroke_name(&ev.keystroke);
        if let Some(id) = default_command_for(&key) {
            match id {
                "editor.action.clipboardCopyAction" => {
                    if !self.model.primary().is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(self.model.selected_text()));
                    }
                    cx.stop_propagation();
                    return;
                }
                "editor.action.clipboardCutAction" => {
                    if !self.model.primary().is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(self.model.selected_text()));
                        let before = self.model.version();
                        self.model.replace(None, "");
                        self.after_edit(self.model.version() != before, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "editor.action.clipboardPasteAction" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        let before = self.model.version();
                        self.model.replace(None, &text);
                        self.after_edit(self.model.version() != before, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        let before = self.model.version();
        if self.model.key(&key) {
            self.after_edit(self.model.version() != before, cx);
            cx.stop_propagation();
        }
    }

    fn column_at(&self, p: Point<Pixels>, window: &Window, cx: &App) -> u32 {
        let text = self.model.text();
        let font_size = FONT_SIZE * ui_scale(cx);
        let shaped = shape_text(window, &text, font_size, gpui::transparent_black(), None);
        let x = f32::from(p.x - self.inner_bounds.origin.x) + self.scroll_x;
        let byte = shaped.closest_index_for_x(px(x.max(0.0)));
        col_len(&text[..byte])
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let col = self.column_at(ev.position, window, cx);
        let anchor = if ev.modifiers.shift { self.model.primary().anchor.column } else { col };
        self.model.set_selection(anchor, col);
        self.reveal = true;
        cx.notify();
        cx.stop_propagation();
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let scale = ui_scale(cx);
        let pad_x = PAD_X * scale;
        let pad_y = PAD_Y * scale;
        let font_size = FONT_SIZE * scale;
        let caret_w = CARET_WIDTH * scale;
        let inner = Bounds::new(
            point(bounds.origin.x + px(pad_x), bounds.origin.y + px(pad_y)),
            size((bounds.size.width - px(2.0 * pad_x + self.inset_right * scale)).max(px(0.0)), (bounds.size.height - px(2.0 * pad_y)).max(px(0.0))),
        );
        self.inner_bounds = inner;

        let text = self.model.text();
        let fg = color(cx, "input.foreground");
        let placeholder_fg = color(cx, "input.placeholderForeground");
        let sel_bg = color(cx, "editor.selectionBackground");
        let caret_fg = color(cx, "editorCursor.foreground");

        let shaped = shape_text(window, &text, font_size, fg, self.model.marked());
        let sel = self.model.primary();
        let x_at = |col: u32| f32::from(shaped.x_for_index(col_to_byte(&text, col)));
        let caret_x = x_at(sel.head.column);
        let inner_w = f32::from(inner.size.width);
        let text_w = f32::from(shaped.width);

        if self.reveal {
            if caret_x < self.scroll_x {
                self.scroll_x = caret_x;
            } else if caret_x + caret_w > self.scroll_x + inner_w {
                self.scroll_x = caret_x + caret_w - inner_w;
            }
            self.reveal = false;
        }
        self.scroll_x = self.scroll_x.clamp(0.0, (text_w + caret_w - inner_w).max(0.0));

        window.handle_input(&self.focus, ElementInputHandler::new(bounds, cx.entity()), cx);

        let focused = self.focus.is_focused(window);
        let line_h = inner.size.height;
        let text_x = inner.origin.x - px(self.scroll_x);
        let text_y = inner.origin.y;

        window.with_content_mask(Some(ContentMask { bounds: inner }), |window| {
            if text.is_empty() {
                if !self.placeholder.is_empty() {
                    let ph = shape_text(window, &self.placeholder, font_size, placeholder_fg, None);
                    let _ = ph.paint(point(inner.origin.x, text_y), line_h, TextAlign::Left, None, window, cx);
                }
            } else {
                // Like a browser <input>, the selection shows only while focused.
                if focused && !sel.is_empty() {
                    let from = x_at(sel.start().column);
                    let to = x_at(sel.end().column);
                    window.paint_quad(fill(Bounds::new(point(text_x + px(from), text_y), size(px(to - from), line_h)), sel_bg));
                }
                let _ = shaped.paint(point(text_x, text_y), line_h, TextAlign::Left, None, window, cx);
            }
            if focused {
                window.paint_quad(fill(Bounds::new(point(text_x + px(caret_x), text_y), size(px(caret_w), line_h)), caret_fg));
            }
        });
    }
}

impl EntityInputHandler for TextInput {
    fn accepts_text_input(&self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        !self.read_only && !cx.try_global::<ChordPending>().is_some_and(|c| c.0)
    }

    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _window: &mut Window, _cx: &mut Context<Self>) -> Option<String> {
        Some(self.model.text_for_range(range, adjusted))
    }

    fn selected_text_range(&mut self, _ignore_disabled_input: bool, _window: &mut Window, _cx: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.model.selection())
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.model.marked()
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.model.unmark();
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _window: &mut Window, cx: &mut Context<Self>) {
        let before = self.model.version();
        self.model.replace(range, text);
        self.after_edit(self.model.version() != before, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.model.version();
        self.model.replace_and_mark(range, new_text, new_selected);
        self.after_edit(self.model.version() != before, cx);
    }

    fn bounds_for_range(&mut self, range: Range<usize>, _element_bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let text = self.model.text();
        let font_size = FONT_SIZE * ui_scale(cx);
        let shaped = shape_text(window, &text, font_size, gpui::transparent_black(), None);
        let x = |col: usize| f32::from(shaped.x_for_index(col_to_byte(&text, col as u32)));
        let (left, right) = (x(range.start), x(range.end));
        Some(Bounds::new(
            point(self.inner_bounds.origin.x + px(left - self.scroll_x), self.inner_bounds.origin.y),
            size(px((right - left).max(1.0)), self.inner_bounds.size.height),
        ))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        Some(self.column_at(p, window, cx) as usize)
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = ui_scale(cx);
        let focused = self.focus.is_focused(window);
        let border_color = if self.error {
            color(cx, "inputValidation.errorBorder")
        } else if focused {
            color(cx, "focusBorder")
        } else {
            rgba_or(cx, &["input.border"]).map_or(gpui::transparent_black(), hsla)
        };
        let me = cx.entity();
        div()
            .track_focus(&self.focus)
            .w_full()
            .h(px(self.height * scale))
            .bg(color(cx, "input.background"))
            .border(px(BORDER))
            .border_color(border_color)
            .rounded(px(RADIUS * scale))
            .overflow_hidden()
            .cursor_text()
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .child(canvas(|_, _, _| (), move |bounds, (), window, cx| me.update(cx, |v, cx| v.paint(bounds, window, cx))).size_full())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use edoctsur_theme::Theme;
    use gpui::{Entity, TestAppContext, VisualContext, VisualTestContext};
    use std::cell::Cell;
    use std::rc::Rc;

    fn boot(cx: &mut TestAppContext) -> (Entity<TextInput>, &mut VisualTestContext) {
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
        let (input, vcx) = cx.add_window_view(|_, cx| TextInput::new("Search", cx));
        vcx.focus(&input);
        vcx.run_until_parked();
        (input, vcx)
    }

    #[gpui::test]
    fn types_moves_and_deletes(cx: &mut TestAppContext) {
        let (input, vcx) = boot(cx);
        vcx.simulate_keystrokes("h e l l o");
        assert_eq!(input.read_with(vcx, |i, _| i.text()), "hello");
        vcx.simulate_keystrokes("home shift-end x");
        assert_eq!(input.read_with(vcx, |i, _| i.text()), "x");
        vcx.simulate_keystrokes("space w o r d");
        assert_eq!(input.read_with(vcx, |i, _| i.text()), "x word");
        vcx.simulate_keystrokes("ctrl-backspace");
        assert_eq!(input.read_with(vcx, |i, _| i.text()), "x ");
    }

    #[gpui::test]
    fn ime_composition_marks_then_commits(cx: &mut TestAppContext) {
        let (input, vcx) = boot(cx);
        input.update_in(vcx, |i, w, cx| {
            i.replace_and_mark_text_in_range(None, "e", None, w, cx);
            assert_eq!(i.marked_text_range(w, cx), Some(0..1));
            i.replace_and_mark_text_in_range(None, "\u{ea}", None, w, cx);
            assert_eq!(i.marked_text_range(w, cx), Some(0..1));
            i.replace_text_in_range(None, "\u{1ebf}", w, cx);
            assert_eq!(i.marked_text_range(w, cx), None);
        });
        assert_eq!(input.read_with(vcx, |i, _| i.text()), "\u{1ebf}");
    }

    #[gpui::test]
    fn clipboard_round_trip(cx: &mut TestAppContext) {
        let (input, vcx) = boot(cx);
        vcx.simulate_keystrokes("a b c");
        assert_eq!(input.read_with(vcx, |i, _| i.text()), "abc");
        vcx.simulate_keystrokes("ctrl-a ctrl-x");
        assert_eq!(input.read_with(vcx, |i, _| i.text()), "");
        assert_eq!(vcx.read_from_clipboard().and_then(|c| c.text()), Some("abc".into()));
        vcx.simulate_keystrokes("ctrl-v");
        assert_eq!(input.read_with(vcx, |i, _| i.text()), "abc");
    }

    #[gpui::test]
    fn changed_fires_once_per_edit(cx: &mut TestAppContext) {
        let (input, vcx) = boot(cx);
        let count = Rc::new(Cell::new(0usize));
        let c = count.clone();
        vcx.update(|_, cx| {
            cx.subscribe(&input, move |_, _: &TextInputEvent, _| {
                c.set(c.get() + 1);
            })
            .detach();
        });
        vcx.simulate_keystrokes("a b c");
        assert_eq!(count.get(), 3);
        input.update(vcx, |i, cx| i.set_text("hello", cx));
        vcx.run_until_parked();
        assert_eq!(count.get(), 3);
        assert_eq!(input.read_with(vcx, |i, _| i.text()), "hello");
    }
}
