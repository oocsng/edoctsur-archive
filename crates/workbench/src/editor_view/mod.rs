//! The editor view: draws an EditorState and turns keys, mouse, IME text and the clipboard into editor commands.
mod element;
pub mod gutter;
mod input;
pub mod text;

use crate::app::{StatusInfo, keystroke_name};
use crate::colors::color;
use crate::keymap::{command_for, editor_command};
use edoctsur_editor::{Command, EditorState, Effect, Selection, col_len, visible_col};
use edoctsur_text::{Eol, Position, Range};
use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Point, Render, Styled, Window,
    canvas, div, px,
};
use gutter::LINE_HEIGHT;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use text::Display;

pub(crate) const SCROLLBAR_WIDTH: f32 = 14.0;
const BLINK_MS: u64 = 500;

pub(crate) enum Drag {
    /// Selecting with the mouse: the fixed end of the selection.
    Text(Position),
    /// Dragging the scrollbar slider; the distance from the slider's top to where it was grabbed.
    Slider(f32),
}

pub struct EditorView {
    pub state: EditorState,
    pub path: Option<PathBuf>,
    focus: FocusHandle,
    scroll_y: f32,
    scroll_x: f32,
    /// Scroll to the primary cursor on the next paint.
    reveal: bool,
    /// Last key or edit; the cursor blink restarts from it.
    last_input: Instant,
    /// IME composition range on the primary cursor's line.
    marked: Option<Range>,
    bounds: Bounds<Pixels>,
    gutter: f32,
    drag: Option<Drag>,
    slider_hover: bool,
    /// Whether the editor had focus when it was last rendered.
    focused: bool,
}

impl EditorView {
    pub fn new(state: EditorState, path: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        // Wakes the view at each blink phase boundary, only while it has focus (checked in paint through last_input).
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(wait) = this.read_with(cx, |v, _| BLINK_MS - v.last_input.elapsed().as_millis() as u64 % BLINK_MS) else { break };
                cx.background_executor().timer(Duration::from_millis(wait.max(1))).await;
                if this.update(cx, |v, cx| v.notify_if_focused(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        EditorView {
            state,
            path,
            focus: cx.focus_handle(),
            scroll_y: 0.0,
            scroll_x: 0.0,
            reveal: false,
            last_input: Instant::now(),
            marked: None,
            bounds: Bounds::default(),
            gutter: 0.0,
            drag: None,
            slider_hover: false,
            focused: false,
        }
    }

    fn notify_if_focused(&self, cx: &mut Context<Self>) {
        if self.focused {
            cx.notify();
        }
    }

    /// What the status bar shows for this editor.
    pub fn status(&self) -> StatusInfo {
        let head = self.state.primary().head;
        let tab = self.state.options.tab_size;
        StatusInfo {
            line: head.line,
            column: visible_col(&self.state.buffer.line(head.line), head.column, tab),
            spaces: tab,
            encoding: if self.state.buffer.has_bom() { "UTF-8 with BOM" } else { "UTF-8" }.to_string(),
            eol: match self.state.buffer.eol() {
                Eol::Lf => "LF",
                Eol::CrLf => "CRLF",
            },
            language: "Plain Text".to_string(),
        }
    }

    /// Lines in a page-up or page-down step.
    fn page(&self) -> u32 {
        ((f32::from(self.bounds.size.height) / LINE_HEIGHT) as u32).max(1)
    }

    /// Runs a command; copy and cut hand their text to the clipboard.
    pub(crate) fn run(&mut self, cmd: Command, cx: &mut Context<Self>) {
        if let Effect::Clipboard { text, per_cursor, whole_line } = self.state.exec(cmd) {
            let text = if self.state.buffer.eol() == Eol::CrLf { text.replace('\n', "\r\n") } else { text };
            let meta = serde_json::json!({ "per_cursor": per_cursor, "whole_line": whole_line });
            cx.write_to_clipboard(gpui::ClipboardItem::new_string_with_metadata(text, meta.to_string()));
        }
        self.edited(cx);
    }

    /// Something changed the text or the cursors: end any composition, show the cursor, scroll to it.
    pub(crate) fn edited(&mut self, cx: &mut Context<Self>) {
        self.marked = None;
        self.reveal = true;
        self.last_input = Instant::now();
        cx.notify();
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        let Some(text) = item.text() else { return };
        // Metadata is only there when our own copy wrote it; text from elsewhere pastes as plain text.
        let meta: Option<serde_json::Value> = item.metadata().and_then(|m| serde_json::from_str(m).ok());
        let per_cursor = meta.as_ref().and_then(|m| serde_json::from_value(m["per_cursor"].clone()).ok());
        let whole_line = meta.as_ref().and_then(|m| m["whole_line"].as_bool()).unwrap_or(false);
        self.run(Command::Paste { text: text.replace("\r\n", "\n"), per_cursor, whole_line }, cx);
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = command_for(&keystroke_name(&ev.keystroke)) else { return };
        if id == "editor.action.clipboardPasteAction" {
            self.paste(cx);
        } else if id == "removeSecondaryCursors" && self.state.selections().len() == 1 {
            return; // nothing to remove: Escape belongs to whoever else wants it
        } else if let Some(cmd) = editor_command(id, self.page()) {
            self.run(cmd, cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }

    pub(crate) fn max_scroll(&self) -> f32 {
        // scrollBeyondLastLine: the last line can reach the top of the viewport
        (self.state.buffer.line_count() - 1) as f32 * LINE_HEIGHT
    }

    /// (track height, slider top, slider length), or None when everything fits.
    pub(crate) fn slider(&self) -> Option<(f32, f32, f32)> {
        let max = self.max_scroll();
        if max <= 0.0 {
            return None;
        }
        let h = f32::from(self.bounds.size.height);
        let len = (h * h / (max + h)).clamp(20.0_f32.min(h), h);
        Some((h, self.scroll_y / max * (h - len), len))
    }

    pub(crate) fn scroll_by(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        self.scroll_y = (self.scroll_y + dy).clamp(0.0, self.max_scroll());
        self.scroll_x = (self.scroll_x + dx).max(0.0);
        cx.notify();
    }

    /// The text position under a window point.
    pub(crate) fn position_at(&self, p: Point<Pixels>, window: &Window) -> Position {
        let last = self.state.buffer.line_count() - 1;
        let y = f32::from(p.y - self.bounds.origin.y) + self.scroll_y;
        let line = ((y / LINE_HEIGHT).floor().max(0.0) as u32).min(last);
        let x = f32::from(p.x - self.bounds.origin.x) - self.gutter + self.scroll_x;
        let text = self.state.buffer.line(line);
        let d = Display::new(&text, self.state.options.tab_size);
        let shaped = element::shape(window, &d.text, gpui::transparent_black());
        let orig = d.to_orig(shaped.closest_index_for_x(px(x.max(0.0))));
        Position { line, column: col_len(&text[..orig]) }
    }

    pub(crate) fn select_to(&mut self, anchor: Position, head: Position, cx: &mut Context<Self>) {
        self.state.exec(Command::SetCursors(vec![Selection { anchor, head }]));
        self.last_input = Instant::now();
        cx.notify();
    }
}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.focused = self.focus.is_focused(window);
        let me = cx.entity();
        div()
            .id("editor")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(color(cx, "editor.background"))
            .on_key_down(cx.listener(Self::on_key_down))
            .child(canvas(|_, _, _| (), move |bounds, (), window, cx| me.update(cx, |v, cx| v.paint(bounds, window, cx))).size_full())
    }
}
