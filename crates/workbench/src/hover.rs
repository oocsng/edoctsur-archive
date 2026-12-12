//! Editor hover widget: diagnostics and LSP `textDocument/hover` rendered with Markdown.
use crate::colors::color;
use crate::editor_view::{EditorFont, EditorView, scrollbar_width};
use crate::markdown;
use crate::scale::ui_scale;
use edoctsur_text::Position;
use gpui::{StyledText, TextRun, 
    AnyElement, App, Bounds, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Point, StatefulInteractiveElement, Styled, Task, canvas, div, px,
};
use lsp_types::{
    Diagnostic, Hover, HoverContents, HoverProviderCapability, MarkedString, MarkupKind,
    NumberOrString, ServerCapabilities,
};
use std::cell::Cell;
use std::rc::Rc;

// source: .cache/code-oss/src/vs/editor/contrib/hover/browser/hover.css
const HOVER_BORDER_WIDTH: f32 = 1.0;
// source: .cache/code-oss/src/vs/editor/contrib/hover/browser/hover.css
const HOVER_BORDER_RADIUS: f32 = 8.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const HOVER_PAD_Y: f32 = 4.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const HOVER_PAD_X: f32 = 8.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const HOVER_MAX_WIDTH: f32 = 500.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const HOVER_RULE_HEIGHT: f32 = 1.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const HOVER_LINE_HEIGHT_EM: f32 = 1.5;
// source: .cache/code-oss/src/vs/editor/contrib/hover/browser/contentHoverWidget.ts
const HOVER_MIN_MAX_HEIGHT: f32 = 250.0;

const HOVER_BODY_FONT_SIZE: f32 = 13.0;
const HOVER_GAP: f32 = 2.0;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HoverAnchor {
    pub position: Position,
    pub col_start: u32,
    pub col_end: u32,
    pub left: f32,
    pub top: f32,
    pub line_height: f32,
}

impl HoverAnchor {
    fn same_span(&self, other: &Self) -> bool {
        self.position.line == other.position.line
            && self.col_start == other.col_start
            && self.col_end == other.col_end
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HoverDiagnostic {
    pub message: String,
    pub source_code: Option<String>,
}

impl HoverDiagnostic {
    pub(crate) fn from_lsp(d: &Diagnostic) -> Self {
        let source = d.source.as_deref().filter(|s| !s.is_empty());
        let code = d.code.as_ref().and_then(|c| {
            let s = match c {
                NumberOrString::Number(n) => n.to_string(),
                NumberOrString::String(s) => s.clone(),
            };
            (!s.is_empty()).then_some(s)
        });
        let source_code = match (source, code.as_deref()) {
            (Some(s), Some(c)) => Some(format!("{s}({c})")),
            (Some(s), None) => Some(s.to_string()),
            (None, Some(c)) => Some(format!("({c})")),
            (None, None) => None,
        };
        Self {
            message: d.message.clone(),
            source_code,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HoverContent {
    Markdown(String),
    PlainText(String),
}

pub(crate) fn hover_supported(caps: &ServerCapabilities) -> bool {
    matches!(
        caps.hover_provider,
        Some(HoverProviderCapability::Simple(true) | HoverProviderCapability::Options(_))
    )
}

fn marked_string_to_content(ms: &MarkedString) -> Option<HoverContent> {
    match ms {
        MarkedString::String(s) => (!s.trim().is_empty()).then(|| HoverContent::Markdown(s.clone())),
        MarkedString::LanguageString(ls) => {
            (!ls.value.trim().is_empty()).then(|| {
                HoverContent::Markdown(format!("```{}\n{}\n```", ls.language, ls.value))
            })
        }
    }
}

pub(crate) fn extract_hover_contents(hover: &Hover) -> Vec<HoverContent> {
    match &hover.contents {
        HoverContents::Scalar(ms) => marked_string_to_content(ms).into_iter().collect(),
        HoverContents::Array(items) => items.iter().filter_map(marked_string_to_content).collect(),
        HoverContents::Markup(mc) => {
            if mc.value.trim().is_empty() {
                Vec::new()
            } else if mc.kind == MarkupKind::PlainText {
                vec![HoverContent::PlainText(mc.value.clone())]
            } else {
                vec![HoverContent::Markdown(mc.value.clone())]
            }
        }
    }
}

struct ActiveHover {
    anchor: HoverAnchor,
    diagnostics: Vec<HoverDiagnostic>,
    contents: Vec<HoverContent>,
}

impl ActiveHover {
    fn estimated_height(&self, scale: f32, inner_w: f32, code_font: &EditorFont) -> f32 {
        let body_size = HOVER_BODY_FONT_SIZE * scale;
        let body_lh = body_size * HOVER_LINE_HEIGHT_EM;
        let char_w = (body_size * 0.55).max(1.0);
        let mut h = HOVER_BORDER_WIDTH * 2.0;

        if !self.diagnostics.is_empty() {
            h += HOVER_PAD_Y * 2.0 * scale;
            for (i, d) in self.diagnostics.iter().enumerate() {
                if i > 0 {
                    h += 4.0 * scale;
                }
                let chars = d.message.chars().count()
                    + d.source_code.as_ref().map_or(0, |s| s.chars().count() + 1);
                let lines = ((chars as f32 * code_font.size * 0.55) / inner_w).ceil().max(1.0)
                    + d.message.matches('\n').count() as f32;
                h += lines * code_font.line_height;
            }
        }

        if !self.diagnostics.is_empty() && !self.contents.is_empty() {
            h += HOVER_RULE_HEIGHT;
        }

        for (i, c) in self.contents.iter().enumerate() {
            if i > 0 {
                h += HOVER_RULE_HEIGHT;
            }
            h += HOVER_PAD_Y * 2.0 * scale;
            h += match c {
                HoverContent::Markdown(md) => markdown::estimate_height(md, inner_w, scale, code_font),
                HoverContent::PlainText(text) => {
                    let lines: f32 = text
                        .lines()
                        .map(|l| ((l.chars().count().max(1) as f32 * char_w) / inner_w).ceil().max(1.0))
                        .sum();
                    lines.max(1.0) * body_lh
                }
            };
        }
        h
    }
}

#[derive(Default)]
pub(crate) struct HoverState {
    generation: u64,
    pending_anchor: Option<HoverAnchor>,
    active: Option<ActiveHover>,
    widget_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    task: Option<Task<()>>,
}

impl HoverState {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.active.is_some()
    }

    pub(crate) fn contains_point(&self, p: Point<Pixels>) -> bool {
        self.active.is_some() && self.widget_bounds.get().is_some_and(|b| b.contains(&p))
    }

    pub(crate) fn matches_active(&self, anchor: &HoverAnchor) -> bool {
        self.active.as_ref().is_some_and(|a| a.anchor.same_span(anchor))
    }

    pub(crate) fn matches_pending(&self, anchor: &HoverAnchor) -> bool {
        self.pending_anchor.as_ref().is_some_and(|a| a.same_span(anchor))
    }

    pub(crate) fn start_pending(&mut self, anchor: HoverAnchor, cx: &mut Context<EditorView>) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.task = None;
        self.pending_anchor = Some(anchor);
        if self.active.take().is_some() {
            self.widget_bounds.set(None);
            cx.notify();
        }
        self.generation
    }

    pub(crate) fn set_task(&mut self, task: Task<()>) {
        self.task = Some(task);
    }

    pub(crate) fn show(
        &mut self,
        anchor: HoverAnchor,
        diagnostics: Vec<HoverDiagnostic>,
        contents: Vec<HoverContent>,
        cx: &mut Context<EditorView>,
    ) {
        if diagnostics.is_empty() && contents.is_empty() {
            return;
        }
        self.pending_anchor = None;
        self.active = Some(ActiveHover { anchor, diagnostics, contents });
        cx.notify();
    }

    pub(crate) fn hide(&mut self, cx: &mut Context<EditorView>) {
        self.generation = self.generation.wrapping_add(1);
        self.task = None;
        self.pending_anchor = None;
        self.widget_bounds.set(None);
        if self.active.take().is_some() {
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(crate) fn diagnostic_messages(&self) -> Vec<String> {
        self.active
            .as_ref()
            .map(|a| a.diagnostics.iter().map(|d| d.message.clone()).collect())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn content_texts(&self) -> Vec<String> {
        self.active
            .as_ref()
            .map(|a| {
                a.contents
                    .iter()
                    .map(|c| match c {
                        HoverContent::Markdown(s) | HoverContent::PlainText(s) => s.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn hover_contents(&self) -> Vec<HoverContent> {
        self.active
            .as_ref()
            .map(|a| a.contents.clone())
            .unwrap_or_default()
    }

    pub(crate) fn render(
        &self,
        editor_bounds: Bounds<Pixels>,
        code_font: &EditorFont,
        cx: &App,
    ) -> Option<AnyElement> {
        let active = self.active.as_ref()?;
        let scale = ui_scale(cx);
        let bg = color(cx, "editorHoverWidget.background");
        let border = color(cx, "editorHoverWidget.border");
        let fg = color(cx, "editorHoverWidget.foreground");

        let editor_w = (f32::from(editor_bounds.size.width) - scrollbar_width(scale)).max(120.0);
        let editor_h = f32::from(editor_bounds.size.height);
        let max_w = (HOVER_MAX_WIDTH * scale).min((editor_w - 8.0 * scale).max(120.0));
        let max_h_cap = (editor_h * 0.25).max(HOVER_MIN_MAX_HEIGHT * scale);

        let gap = HOVER_GAP * scale;
        let space_above = (active.anchor.top - gap).max(0.0);
        let space_below = (editor_h - (active.anchor.top + active.anchor.line_height) - gap).max(0.0);
        let inner_w = (max_w - HOVER_PAD_X * 2.0 * scale - HOVER_BORDER_WIDTH * 2.0).max(80.0);
        let est_h = active.estimated_height(scale, inner_w, code_font).min(max_h_cap);
        let place_above = if space_above < 24.0 * scale && space_below > space_above {
            false
        } else {
            space_above >= est_h || space_above >= space_below
        };
        let max_h = (if place_above { space_above } else { space_below })
            .min(max_h_cap)
            .max(24.0 * scale);
        let left = if active.anchor.left + max_w <= editor_w {
            active.anchor.left.max(0.0)
        } else {
            (editor_w - max_w).max(0.0).min(active.anchor.left.max(0.0))
        };

        let body_size = HOVER_BODY_FONT_SIZE * scale;
        let body_lh = body_size * HOVER_LINE_HEIGHT_EM;
        let mut sections: Vec<AnyElement> = Vec::new();

        if !active.diagnostics.is_empty() {
            let diag_rows: Vec<AnyElement> = active
                .diagnostics
                .iter()
                .map(|d| {
                    // Code-OSS (markerHoverParticipant): the message in the editor font, then the source inline at 0.6 opacity.
                    let run = |len: usize, color| TextRun {
                        len,
                        font: code_font.font.clone(),
                        color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let mut text = d.message.clone();
                    let mut runs = vec![run(text.len(), fg)];
                    if let Some(sc) = &d.source_code {
                        let tail = format!(" {sc}");
                        runs.push(run(tail.len(), fg.opacity(0.6)));
                        text.push_str(&tail);
                    }
                    div()
                        .w_full()
                        .text_size(px(code_font.size))
                        .line_height(px(code_font.line_height))
                        .child(StyledText::new(text).with_runs(runs))
                        .into_any_element()
                })
                .collect();
            sections.push(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.0 * scale))
                    .px(px(HOVER_PAD_X * scale))
                    .py(px(HOVER_PAD_Y * scale))
                    .children(diag_rows)
                    .into_any_element(),
            );
        }

        if !active.diagnostics.is_empty() && !active.contents.is_empty() {
            sections.push(div().w_full().h(px(HOVER_RULE_HEIGHT)).bg(border).into_any_element());
        }

        for (idx, content) in active.contents.iter().enumerate() {
            if idx > 0 {
                sections.push(div().w_full().h(px(HOVER_RULE_HEIGHT)).bg(border).into_any_element());
            }
            let body = match content {
                HoverContent::Markdown(md) => markdown::render(md, code_font, cx),
                HoverContent::PlainText(text) => div()
                    .w_full()
                    .text_size(px(body_size))
                    .line_height(px(body_lh))
                    .child(text.clone())
                    .into_any_element(),
            };
            sections.push(
                div()
                    .w_full()
                    .px(px(HOVER_PAD_X * scale))
                    .py(px(HOVER_PAD_Y * scale))
                    .child(body)
                    .into_any_element(),
            );
        }

        let bounds_cell = Rc::clone(&self.widget_bounds);
        let mut container = div()
            .id("editor-hover")
            .debug_selector(|| "editor-hover".into())
            .absolute()
            .left(px(left))
            .max_w(px(max_w))
            .max_h(px(max_h))
            .overflow_y_scroll()
            .bg(bg)
            .text_color(fg)
            .font_family("Segoe UI")
            .border(px(HOVER_BORDER_WIDTH))
            .border_color(border)
            .rounded(px(HOVER_BORDER_RADIUS * scale))
            .shadow_md()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .children(sections)
            .child(
                canvas(|_, _, _| (), move |bounds, (), _, _| bounds_cell.set(Some(bounds)))
                    .absolute()
                    .inset_0(),
            );

        container = if place_above {
            container.bottom(px(editor_h - active.anchor.top + gap))
        } else {
            container.top(px(active.anchor.top + active.anchor.line_height + gap))
        };

        Some(container.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use crate::editor_view::EditorView;
    use crate::lsp::test_support::{count_method, read_log, wait_until_vcx, with_syntax, write_script};
    use crate::lsp::{LanguageServers, LanguageServersGlobal};
    use edoctsur_editor::{Command, EditorState};
    use edoctsur_lsp::uri::path_to_uri;
    use gpui::{AppContext, Modifiers, Pixels, Point, TestAppContext, point, px};
    use serde_json::json;
    use std::fs;
    use std::time::Duration;

    fn word_point(view: &gpui::Entity<EditorView>, vcx: &mut gpui::VisualTestContext, line: u32, col: u32) -> (Point<Pixels>, Pixels) {
        view.read_with(vcx, |v, _| {
            let b = v.editor_bounds();
            let lh = v.font_line_height();
            let top = b.origin.y + px(line as f32 * lh);
            let center_y = top + px(lh * 0.5);
            // Approximate x inside the word using gutter + 7.5px per ASCII char (Consolas 14px ~7.7px).
            let x = b.origin.x + px(v.editor_gutter() + col as f32 * 7.5 + 3.0);
            (point(x, center_y), top)
        })
    }

    #[gpui::test]
    fn resting_300ms_on_a_word_requests_hover_and_shows_it_above_the_word(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let content = "\n\n\n\n\nfn greet() {}\nfn main() { greet(); }\n";
        fs::write(&file, content).unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "hover_basic.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"hoverProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/hover"},
                {"reply": {
                    "contents": {
                        "kind": "markdown",
                        "value": "```rust\nfn greet()\n```\n\nSays **hello**."
                    }
                }},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });
        vcx.run_until_parked();

        // Line 5: "fn greet() {}" — column 4 is inside "greet".
        let (pt, word_top) = word_point(&view, vcx, 5, 4);
        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        vcx.run_until_parked();

        // Before 300ms, no hover request yet.
        vcx.background_executor.advance_clock(Duration::from_millis(200));
        vcx.run_until_parked();
        assert_eq!(count_method(&log, "textDocument/hover"), 0);
        assert!(vcx.debug_bounds("editor-hover").is_none());

        // Reaching 300ms fires textDocument/hover and shows the widget above the word.
        vcx.background_executor.advance_clock(Duration::from_millis(100));
        wait_until_vcx(vcx, |vcx| {
            count_method(&log, "textDocument/hover") == 1
                && vcx.debug_bounds("editor-hover").is_some()
        });

        let hover_req = read_log(&log)
            .into_iter()
            .find(|m| m["method"] == "textDocument/hover")
            .expect("hover request logged");
        assert_eq!(hover_req["params"]["position"]["line"], 5);
        let col = hover_req["params"]["position"]["character"].as_u64().unwrap();
        assert!((3..=8).contains(&col), "expected character in 'greet', got {col}");

        let hover_bounds = vcx.debug_bounds("editor-hover").expect("hover widget laid out");
        assert!(
            hover_bounds.bottom() <= word_top + px(1.0),
            "expected hover bottom ({:?}) above word top ({:?})",
            hover_bounds.bottom(),
            word_top
        );

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn moving_away_or_typing_hides_hover_and_a_late_reply_is_dropped(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let content = "\n\n\n\n\nfn greet() {}\n";
        fs::write(&file, content).unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "hover_hide_stale.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"hoverProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/hover"},
                {"reply": {"contents": {"kind": "markdown", "value": "first hover"}}},
                {"expect": "textDocument/hover"},
                {"expect": "textDocument/didChange"},
                {"reply": {"contents": {"kind": "markdown", "value": "stale late hover"}}},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });
        vcx.run_until_parked();

        // 1. Show hover on "greet", then move far away -> hides immediately.
        let (pt, _) = word_point(&view, vcx, 5, 4);
        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        vcx.background_executor.advance_clock(Duration::from_millis(300));
        wait_until_vcx(vcx, |vcx| vcx.debug_bounds("editor-hover").is_some());

        let (away_pt, _) = word_point(&view, vcx, 0, 0);
        vcx.simulate_mouse_move(away_pt, None, Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("editor-hover").is_none(), "moving away must hide hover");

        // 2. Trigger a second hover request; before the server replies, type a character.
        // The server replies only after seeing textDocument/didChange; that late reply must be dropped.
        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        vcx.background_executor.advance_clock(Duration::from_millis(300));
        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/hover") == 2);

        view.update(vcx, |v, cx| v.run(Command::Type("x".into()), cx));
        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/didChange") == 1);
        std::thread::sleep(Duration::from_millis(50));
        vcx.run_until_parked();

        assert!(
            vcx.debug_bounds("editor-hover").is_none(),
            "late hover reply after typing must be dropped"
        );

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn hover_on_a_squiggle_shows_the_diagnostic_even_without_a_server_reply(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let content = "\n\n\n\n\nlet bad_var = 1;\n";
        fs::write(&file, content).unwrap();
        let uri = path_to_uri(&file);

        let (cmd, log) = write_script(
            dir.path(),
            "hover_diag_only.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"hoverProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"send": {
                    "jsonrpc": "2.0",
                    "method": "textDocument/publishDiagnostics",
                    "params": {
                        "uri": uri.as_str(),
                        "diagnostics": [{
                            "range": {"start": {"line": 5, "character": 4}, "end": {"line": 5, "character": 11}},
                            "severity": 1,
                            "source": "rustc",
                            "code": "E0425",
                            "message": "cannot find value `bad_var`"
                        }]
                    }
                }},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        wait_until_vcx(vcx, |vcx| {
            count_method(&log, "textDocument/didOpen") == 1
                && servers.read_with(vcx, |s, _| s.diagnostics().for_path(&file).len() == 1)
        });
        vcx.run_until_parked();

        // Line 5: "let bad_var = 1;" — column 5 is inside "bad_var".
        let (pt, _) = word_point(&view, vcx, 5, 5);
        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        vcx.background_executor.advance_clock(Duration::from_millis(300));
        wait_until_vcx(vcx, |vcx| vcx.debug_bounds("editor-hover").is_some());

        let diag_msgs = view.read_with(vcx, |v, _| v.hover_diagnostic_messages());
        assert_eq!(diag_msgs, vec!["cannot find value `bad_var`"]);

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn decoration_hover_message_shows(cx: &mut TestAppContext) {
        use crate::exthost::decorations::decode_decoration_options;
        use crate::exthost::{ExtHostGlobal, ExtHostService};
        use edoctsur_exthost::host::StartError;

        cx.background_executor.allow_parking();
        with_syntax(cx);
        let svc = ExtHostService::with_starter(|_| Err(StartError::CodeOssNotFound));
        let eh = cx.new(|_| svc);
        cx.update(|cx| cx.set_global(ExtHostGlobal(eh.clone())));

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let content = "\n\n\n\n\nlet speling = 1;\n";
        fs::write(&file, content).unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "hover_deco_and_lsp.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"hoverProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/hover"},
                {"reply": {
                    "contents": {
                        "kind": "markdown",
                        "value": "LSP hover info"
                    }
                }},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        eh.update(vcx, |s, _| {
            s.decorations_mut().register("cspell".into(), json!({ "textDecoration": "underline wavy" }));
        });
        view.update(vcx, |v, cx| {
            let ranges = decode_decoration_options(
                json!([{
                    "range": { "startLineNumber": 6, "startColumn": 5, "endLineNumber": 6, "endColumn": 12 },
                    "hoverMessage": { "value": "Unknown word: **speling**" }
                }])
                .as_array()
                .unwrap(),
            );
            v.decorations.set("cspell".into(), ranges);
            cx.notify();
        });
        vcx.run_until_parked();

        // Line 5 ("let speling = 1;"), column 6 is inside "speling".
        let (pt, _) = word_point(&view, vcx, 5, 6);
        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        vcx.background_executor.advance_clock(Duration::from_millis(300));
        wait_until_vcx(vcx, |vcx| {
            count_method(&log, "textDocument/hover") == 1
                && view.read_with(vcx, |v, _| v.hover_content_texts().len() == 2)
        });

        let contents = view.read_with(vcx, |v, _| v.hover_content_texts());
        assert_eq!(contents, vec!["Unknown word: **speling**", "LSP hover info"]);

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }
}
