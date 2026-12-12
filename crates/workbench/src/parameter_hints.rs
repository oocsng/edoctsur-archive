//! LSP signature help (parameter hints): the widget and what an editor does with it (requests, keys, closing).
use crate::colors::color;
use crate::editor_view::{EditorFont, EditorView, scrollbar_width};
use crate::icons::icon;
use crate::lsp::LanguageServersGlobal;
use crate::markdown;
use crate::references::Stamp;
use crate::scale::ui_scale;
use crate::suggest::markup;
use edoctsur_editor::col_to_byte;
use edoctsur_lsp::client::{Pending, RpcError};
use edoctsur_lsp::uri::path_to_uri;
use edoctsur_text::Position;
use gpui::{
    AnyElement, App, Bounds, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Styled, StyledText,
    Task, TextRun, div, prelude::*, px,
};
use lsp_types::request::SignatureHelpRequest;
use lsp_types::{
    ParameterLabel, SignatureHelp, SignatureHelpContext, SignatureHelpParams, SignatureHelpTriggerKind, SignatureInformation, TextDocumentIdentifier,
    TextDocumentPositionParams,
};
use std::ops::Range;

// source: .cache/code-oss/src/vs/editor/contrib/parameterHints/browser/parameterHints.css
const MAX_WIDTH: f32 = 440.0;
const BORDER: f32 = 1.0;
const RADIUS: f32 = 8.0;
const LINE_HEIGHT_EM: f32 = 1.5;
const SIGNATURE_PAD_X: f32 = 5.0;
const SIGNATURE_PAD_Y: f32 = 4.0;
const DOCS_PAD_RIGHT: f32 = 10.0;
const DOCS_FONT_SIZE: f32 = 13.0;
const CONTROLS_MIN_WIDTH: f32 = 22.0;
const BUTTON_SIZE: f32 = 16.0;
const OVERLOADS_HEIGHT: f32 = 12.0;
const SEPARATOR_OPACITY: f32 = 0.5;

/// A reply being shown, and which of its signatures.
pub(crate) struct Model {
    pub(crate) current: usize,
    help: SignatureHelp,
}

impl Model {
    fn new(help: SignatureHelp) -> Self {
        let current = help.active_signature.map(|i| i as usize).filter(|&i| i < help.signatures.len()).unwrap_or(0);
        Model { current, help }
    }

    pub(crate) fn signature(&self) -> &SignatureInformation {
        &self.help.signatures[self.current]
    }

    /// The signature's own activeParameter wins over the reply's.
    fn active_parameter(&self) -> u32 {
        self.signature().active_parameter.or(self.help.active_parameter).unwrap_or(0)
    }

    /// The bytes of the label that are the active parameter.
    pub(crate) fn active_range(&self) -> Option<Range<usize>> {
        let sig = self.signature();
        let range = match &sig.parameters.as_ref()?.get(self.active_parameter() as usize)?.label {
            ParameterLabel::Simple(s) => sig.label.find(s.as_str()).map(|a| a..a + s.len()),
            ParameterLabel::LabelOffsets([a, b]) => Some(col_to_byte(&sig.label, *a)..col_to_byte(&sig.label, *b)),
        };
        range.filter(|r| r.start < r.end)
    }
}

#[derive(Default)]
pub(crate) struct HintsState {
    pub(crate) model: Option<Model>,
    /// Asked for and not closed since: edits and cursor moves ask again.
    active: bool,
    /// The delayed or running request; dropping it cancels it.
    request: Option<Task<()>>,
    /// The character a plain keystroke has just typed.
    pub(crate) typed: Option<char>,
    /// Cached extension signature-help result `(provider_handle, cache_id)` to release on close/replace.
    ext_release: Option<(u32, u32)>,
}

impl HintsState {
    /// The widget, above the cursor line (below it when the cursor is near the top).
    pub(crate) fn render(&self, anchor: Option<(f32, f32)>, editor: Bounds<Pixels>, font: &EditorFont, cx: &App) -> Option<AnyElement> {
        let (m, (x, y)) = (self.model.as_ref()?, anchor?);
        let scale = ui_scale(cx);
        let (bg, border, fg, hi) =
            (color(cx, "editorHoverWidget.background"), color(cx, "editorHoverWidget.border"), color(cx, "editorHoverWidget.foreground"), color(cx, "editorHoverWidget.highlightForeground"));
        let sig = m.signature();
        let range = m.active_range();
        let size = DOCS_FONT_SIZE * scale;
        let line_height = px(size * LINE_HEIGHT_EM);

        let run = |len: usize, on: bool| {
            let mut f = font.font.clone();
            if on {
                f.weight = FontWeight::BOLD;
            }
            TextRun { len, font: f, color: if on { hi } else { fg }, background_color: None, underline: None, strikethrough: None }
        };
        let mut runs = Vec::new();
        let (a, z) = range.map_or((sig.label.len(), sig.label.len()), |r| (r.start, r.end));
        for (len, on) in [(a, false), (z - a, true), (sig.label.len() - z, false)] {
            if len > 0 {
                runs.push(run(len, on));
            }
        }

        let render_doc = |(text, is_markdown): (String, bool)| {
            if is_markdown { markdown::render(&text, font, cx) } else { div().child(text).into_any_element() }
        };
        let sig_doc = sig.documentation.as_ref().and_then(markup);
        let param = sig.parameters.as_ref().and_then(|p| p.get(m.active_parameter() as usize));
        let param_doc = param.and_then(|p| p.documentation.as_ref().and_then(markup)).map(|d| {
            let label = m.active_range().map(|r| sig.label[r].to_string()).unwrap_or_default();
            div()
                .flex()
                .flex_row()
                .gap(px(size / 2.0))
                .child(div().font_weight(FontWeight::BOLD).child(label))
                .child(div().flex_1().child(render_doc(d)))
        });
        let has_docs = sig_doc.is_some() || param_doc.is_some();

        let many = m.help.signatures.len() > 1;
        let (editor_w, editor_h) = (f32::from(editor.size.width) - scrollbar_width(scale), f32::from(editor.size.height));
        let lh = font.line_height;
        let left = x.min(editor_w - MAX_WIDTH * scale).max(0.0);
        let above = y >= 3.0 * lh; // shortcut: no measure of the widget, so near the top it goes below; refine when the height is known

        let mut widget = div()
            .id("parameter-hints")
            .debug_selector(|| "parameter-hints".into())
            .absolute()
            .left(px(left))
            .max_w(px(MAX_WIDTH * scale))
            .bg(bg)
            .text_color(fg)
            .font_family("Segoe UI")
            .text_size(px(size))
            .line_height(line_height)
            .border(px(BORDER))
            .border_color(border)
            .rounded(px(RADIUS * scale))
            .shadow_md()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .px(px(SIGNATURE_PAD_X * scale))
                            .py(px(SIGNATURE_PAD_Y * scale))
                            .font_family(font.font.family.clone())
                            .text_size(px(font.size))
                            .when(has_docs, |d| d.border_b_1().border_color(border.opacity(SEPARATOR_OPACITY)))
                            .child(StyledText::new(sig.label.clone()).with_runs(runs)),
                    )
                    .when(has_docs, |d| {
                        d.child(
                            div()
                                .w_full()
                                .pl(px(SIGNATURE_PAD_X * scale))
                                .pr(px(DOCS_PAD_RIGHT * scale))
                                .children(sig_doc.map(render_doc))
                                .children(param_doc),
                        )
                    }),
            )
            .when(many, |d| {
                d.child(
                    div()
                        .flex_none()
                        .min_w(px(CONTROLS_MIN_WIDTH * scale))
                        .px(px(2.0 * scale))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_end()
                        .child(icon("chevron-up", BUTTON_SIZE * scale, fg))
                        .child(
                            div()
                                .debug_selector(|| "parameter-hints-count".into())
                                .h(px(OVERLOADS_HEIGHT * scale))
                                .line_height(px(OVERLOADS_HEIGHT * scale))
                                .font_family(font.font.family.clone())
                                .child(format!("{}/{}", m.current + 1, m.help.signatures.len())),
                        )
                        .child(icon("chevron-down", BUTTON_SIZE * scale, fg)),
                )
            });
        widget = if above { widget.bottom(px(editor_h - y)) } else { widget.top(px(y + lh)) };
        Some(widget.into_any_element())
    }
}

struct BegunHints {
    stamp: Stamp,
    at: Position,
    lsp_reply: Option<Pending<Option<SignatureHelp>>>,
    ext_reply: Option<Task<Option<crate::exthost::languages::ExtSignatureHelp>>>,
}

impl EditorView {
    /// Asks the server and extension providers for the signature at the cursor; a newer request replaces this one.
    pub(crate) fn hints_request(&mut self, kind: SignatureHelpTriggerKind, trigger: Option<char>, cx: &mut Context<Self>) {
        let Some(BegunHints { stamp, at, lsp_reply, ext_reply }) = self.begin_hints(kind, trigger, cx) else { return };
        self.hints.active = true;
        self.hints.request = Some(cx.spawn(async move |this, cx| {
            let lsp_res = match lsp_reply {
                Some(p) => Some(p.await),
                None => None,
            };
            let ext_res = match ext_reply {
                Some(t) => t.await,
                None => None,
            };
            let _ = this.update(cx, |v, cx| v.finish_hints(stamp, at, lsp_res, ext_res, cx));
        }));
    }

    fn begin_hints(&mut self, kind: SignatureHelpTriggerKind, trigger: Option<char>, cx: &mut Context<Self>) -> Option<BegunHints> {
        let at = self.state.primary().head;
        let showing = self.hints.model.as_ref().map(|m| SignatureHelp { active_signature: Some(m.current as u32), ..m.help.clone() });
        let ctx = SignatureHelpContext {
            trigger_kind: kind,
            trigger_character: trigger.map(String::from),
            is_retrigger: showing.is_some(),
            active_signature_help: showing,
        };
        let mut stamp = Stamp { doc: None, lsp_version: None, buf_version: self.state.buffer.version() };

        let lsp_reply = (|| {
            let (doc, path, lsp) = (self.lsp_doc()?, self.path.as_deref()?, cx.try_global::<LanguageServersGlobal>()?.0.clone());
            lsp.update(cx, |s, _| s.flush(doc));
            let (client, caps, lsp_version) = lsp.read(cx).server_for(doc)?;
            caps.signature_help_provider.as_ref()?;
            stamp.doc = Some(doc);
            stamp.lsp_version = Some(lsp_version);
            Some(client.request::<SignatureHelpRequest>(SignatureHelpParams {
                context: Some(ctx.clone()),
                text_document_position_params: TextDocumentPositionParams {
                    text_document: TextDocumentIdentifier { uri: path_to_uri(path) },
                    position: lsp_types::Position { line: at.line, character: at.column },
                },
                work_done_progress_params: Default::default(),
            }))
        })();

        let ext_reply = crate::exthost::languages::has_signature_help_providers(self.ext_doc(), cx)
            .then(|| crate::exthost::languages::signature_help(self.ext_doc(), at, &ctx, cx));

        if lsp_reply.is_none() && ext_reply.is_none() {
            return None;
        }
        Some(BegunHints { stamp, at, lsp_reply, ext_reply })
    }

    fn release_ext_hints(&mut self, cx: &App) {
        if let Some((handle, id)) = self.hints.ext_release.take() {
            crate::exthost::languages::release_signature_help(handle, id, cx);
        }
    }

    /// Shows the reply, unless the text or the cursor has moved since the request; none or no signatures closes.
    fn finish_hints(
        &mut self,
        stamp: Stamp,
        at: Position,
        lsp_reply: Option<Result<Option<SignatureHelp>, RpcError>>,
        ext_reply: Option<crate::exthost::languages::ExtSignatureHelp>,
        cx: &mut Context<Self>,
    ) {
        if !self.is_current(stamp, cx) || self.state.primary().head != at {
            if let Some(ext) = ext_reply {
                crate::exthost::languages::release_signature_help(ext.handle, ext.cache_id, cx);
            }
            return;
        }
        self.release_ext_hints(cx);
        if let Some(Ok(Some(help))) = lsp_reply
            && !help.signatures.is_empty()
        {
            if let Some(ext) = ext_reply {
                crate::exthost::languages::release_signature_help(ext.handle, ext.cache_id, cx);
            }
            self.hints.model = Some(Model::new(help));
            cx.notify();
            return;
        }
        if let Some(ext) = ext_reply
            && !ext.help.signatures.is_empty()
        {
            self.hints.ext_release = Some((ext.handle, ext.cache_id));
            self.hints.model = Some(Model::new(ext.help));
            cx.notify();
            return;
        }
        self.hints_close(cx);
    }

    pub(crate) fn hints_close(&mut self, cx: &mut Context<Self>) {
        self.release_ext_hints(cx);
        if self.hints.active {
            self.hints = HintsState::default();
            cx.notify();
        }
    }

    /// The text or the cursors changed: a trigger character asks, a retrigger character asks while the widget is
    /// open, and anything else asks again while it is open so that leaving the call closes it.
    pub(crate) fn hints_sync(&mut self, cx: &mut Context<Self>) {
        let typed = self.hints.typed.take();
        let lsp_opts = match (self.lsp_doc(), cx.try_global::<LanguageServersGlobal>()) {
            (Some(doc), Some(lsp)) => lsp.0.read(cx).server_for(doc).and_then(|(_, caps, _)| caps.signature_help_provider),
            _ => None,
        };
        let (ext_triggers, ext_retriggers) = crate::exthost::languages::signature_help_triggers(self.ext_doc(), cx);
        if lsp_opts.is_none() && ext_triggers.is_empty() && ext_retriggers.is_empty() {
            return self.hints_close(cx);
        }
        let listed = |chars: &[String], c: char| chars.iter().any(|s| s.chars().eq([c]));
        let is_trigger = |c: char| {
            lsp_opts.as_ref().and_then(|o| o.trigger_characters.as_deref()).is_some_and(|t| listed(t, c))
                || listed(&ext_triggers, c)
        };
        let is_retrigger = |c: char| {
            lsp_opts.as_ref().and_then(|o| o.retrigger_characters.as_deref()).is_some_and(|t| listed(t, c))
                || listed(&ext_retriggers, c)
        };
        match typed {
            Some(c) if is_trigger(c) || (self.hints.active && is_retrigger(c)) => {
                self.hints_request(SignatureHelpTriggerKind::TRIGGER_CHARACTER, Some(c), cx)
            }
            _ if self.hints.active => self.hints_request(SignatureHelpTriggerKind::CONTENT_CHANGE, None, cx),
            _ => {}
        }
    }

    /// Keys while the widget is open; up and down are its only while it has more than one signature.
    pub(crate) fn hints_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if !self.hints.active {
            return false;
        }
        match (key, self.hints.model.as_mut()) {
            ("escape", _) => self.hints_close(cx),
            ("up" | "down", Some(m)) if m.help.signatures.len() > 1 => {
                let n = m.help.signatures.len();
                m.current = if key == "up" { (m.current + n - 1) % n } else { (m.current + 1) % n };
                cx.notify();
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::editor_view::EditorView;
    use crate::lsp::test_support::{read_log, wait_until_vcx, with_syntax, write_script};
    use crate::lsp::{LanguageServers, LanguageServersGlobal};
    use edoctsur_editor::Command;
    use edoctsur_editor::EditorState;
    use edoctsur_text::Position;
    use gpui::{AppContext, Entity, EntityInputHandler, TestAppContext, VisualContext, VisualTestContext};
    use serde_json::{Value, json};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// An editor on a.rs with its server ready; steps is what the fake server does after didOpen.
    fn boot<'a>(cx: &'a mut TestAppContext, dir: &Path, caps: Value, steps: Vec<Value>) -> (Entity<EditorView>, &'a mut VisualTestContext, PathBuf, Entity<LanguageServers>) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let file = dir.join("a.rs");
        std::fs::write(&file, "fn main() {\n\n\n\n    f\n}\n").unwrap();
        let mut script = vec![
            json!({"expect": "initialize"}),
            json!({"reply": {"capabilities": caps}}),
            json!({"expect": "initialized"}),
            json!({"expect": "textDocument/didOpen"}),
        ];
        script.extend(steps);
        script.extend([json!({"expect": "shutdown"}), json!({"reply": null}), json!({"expect": "exit"}), json!({"exit": 0})]);
        let (cmd, log) = write_script(dir, "hints.json", Value::Array(script));
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));
        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file), cx));
        vcx.focus(&view);
        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some()) && crate::lsp::test_support::count_method(&log, "textDocument/didOpen") == 1
        });
        view.update(vcx, |v, cx| v.reveal_position(Position { line: 4, column: 5 }, cx));
        (view, vcx, log, servers)
    }

    fn type_text(view: &Entity<EditorView>, vcx: &mut VisualTestContext, text: &str) {
        view.update_in(vcx, |v, window, cx| v.replace_text_in_range(None, text, window, cx));
    }

    fn requests(log: &Path) -> Vec<Value> {
        read_log(log).into_iter().filter(|m| m["method"] == "textDocument/signatureHelp").collect()
    }

    fn open(vcx: &mut VisualTestContext) -> bool {
        vcx.debug_bounds("parameter-hints").is_some()
    }

    /// The highlighted part of the shown signature and which signature it is.
    fn active(view: &Entity<EditorView>, vcx: &mut VisualTestContext) -> Option<(usize, String)> {
        view.read_with(vcx, |v, _| v.hints.model.as_ref().map(|m| (m.current, m.signature().label[m.active_range().unwrap()].to_string())))
    }

    fn sig(label: &str, params: &[&str]) -> Value {
        json!({"label": label, "parameters": params.iter().map(|p| json!({"label": p})).collect::<Vec<_>>()})
    }

    fn finish(servers: &Entity<LanguageServers>, vcx: &mut VisualTestContext) {
        futures::executor::block_on(servers.update(vcx, |s, _| s.shutdown()));
    }

    fn settle(vcx: &mut VisualTestContext) {
        vcx.run_until_parked();
        std::thread::sleep(Duration::from_millis(100));
        vcx.run_until_parked();
    }

    const CAPS: fn() -> Value = || json!({"signatureHelpProvider": {"triggerCharacters": ["("], "retriggerCharacters": [","]}});

    #[gpui::test]
    fn trigger_character_opens_and_retrigger_character_updates(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let one = json!({"signatures": [sig("f(a: i32, b: i32)", &["a: i32", "b: i32"])], "activeParameter": 0});
        let two = json!({"signatures": [sig("f(a: i32, b: i32)", &["a: i32", "b: i32"])], "activeParameter": 1});
        let (view, vcx, log, servers) = boot(
            cx,
            dir.path(),
            CAPS(),
            vec![
                json!({"expect": "textDocument/signatureHelp"}),
                json!({"reply": one}),
                json!({"expect": "textDocument/signatureHelp"}),
                json!({"reply": two}),
            ],
        );
        type_text(&view, vcx, ",");
        settle(vcx);
        assert!(requests(&log).is_empty(), "a retrigger character does nothing while the widget is closed");

        type_text(&view, vcx, "(");
        wait_until_vcx(vcx, open);
        let first = requests(&log).remove(0);
        assert_eq!(first["params"]["position"], json!({"line": 4, "character": 7}));
        assert_eq!(first["params"]["context"], json!({"triggerKind": 2, "triggerCharacter": "(", "isRetrigger": false}));
        assert_eq!(active(&view, vcx), Some((0, "a: i32".into())));
        let (widget, editor) = (vcx.debug_bounds("parameter-hints").unwrap(), view.read_with(vcx, |v, _| v.editor_bounds()));
        let line = view.read_with(vcx, |v, _| v.font_line_height());
        assert!(widget.bottom() <= editor.origin.y + px_f(4.0 * line) + px_f(0.5), "the widget sits above the cursor line");

        type_text(&view, vcx, ",");
        wait_until_vcx(vcx, |vcx| requests(&log).len() == 2 && active(&view, vcx) == Some((0, "b: i32".into())));
        let second = requests(&log).remove(1);
        assert_eq!(second["params"]["context"]["triggerKind"], 2);
        assert_eq!(second["params"]["context"]["triggerCharacter"], ",");
        assert_eq!(second["params"]["context"]["isRetrigger"], true);
        assert_eq!(second["params"]["context"]["activeSignatureHelp"]["activeParameter"], 0, "the server is given what was showing");
        finish(&servers, vcx);
    }

    fn px_f(v: f32) -> gpui::Pixels {
        gpui::px(v)
    }

    #[gpui::test]
    fn up_down_cycle_overloads_and_escape_closes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let three = json!({"signatures": [sig("f(a)", &["a"]), sig("f(b)", &["b"]), sig("f(c)", &["c"])], "activeSignature": 0});
        let one = json!({"signatures": [sig("g(a)", &["a"])]});
        let (view, vcx, _log, servers) = boot(
            cx,
            dir.path(),
            CAPS(),
            vec![json!({"expect": "textDocument/signatureHelp"}), json!({"reply": three}), json!({"expect": "textDocument/signatureHelp"}), json!({"reply": one})],
        );
        type_text(&view, vcx, "(");
        wait_until_vcx(vcx, open);
        assert_eq!(active(&view, vcx), Some((0, "a".into())));
        vcx.simulate_keystrokes("down");
        assert_eq!(active(&view, vcx), Some((1, "b".into())));
        vcx.simulate_keystrokes("up up");
        assert_eq!(active(&view, vcx), Some((2, "c".into())), "up from the first wraps to the last");
        vcx.simulate_keystrokes("down");
        assert_eq!(active(&view, vcx).unwrap().0, 0);
        let before = view.read_with(vcx, |v, _| v.state.primary().head);
        vcx.simulate_keystrokes("escape");
        assert!(!open(vcx));
        assert_eq!(view.read_with(vcx, |v, _| v.state.primary().head), before);

        // a single signature leaves up and down to the editor
        vcx.simulate_keystrokes("ctrl-shift-space");
        wait_until_vcx(vcx, open);
        assert_eq!(active(&view, vcx), Some((0, "a".into())));
        vcx.simulate_keystrokes("up");
        assert!(view.read_with(vcx, |v, _| v.state.primary().head.line) < before.line, "up moved the cursor");
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn active_parameter_from_signature_overrides_the_top_level_one(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut first = sig("f(a: i32, b: i32)", &["a: i32", "b: i32"]);
        first["activeParameter"] = json!(1);
        let offsets = json!({"label": "g(x, yy)", "parameters": [{"label": [2, 3]}, {"label": [5, 7]}]});
        let help = json!({"signatures": [first, offsets], "activeSignature": 0, "activeParameter": 0});
        let (view, vcx, _log, servers) = boot(cx, dir.path(), CAPS(), vec![json!({"expect": "textDocument/signatureHelp"}), json!({"reply": help})]);
        type_text(&view, vcx, "(");
        wait_until_vcx(vcx, open);
        assert_eq!(active(&view, vcx), Some((0, "b: i32".into())), "the signature's own activeParameter wins");
        vcx.simulate_keystrokes("down");
        assert_eq!(active(&view, vcx), Some((1, "x".into())), "the top level one applies to a signature without its own; labels may be offsets");
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn moving_out_of_the_call_closes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let help = json!({"signatures": [sig("f(a)", &["a"])]});
        let (view, vcx, log, servers) = boot(
            cx,
            dir.path(),
            CAPS(),
            vec![
                json!({"expect": "textDocument/signatureHelp"}),
                json!({"reply": help}),
                json!({"expect": "textDocument/signatureHelp"}),
                json!({"reply": null}),
                json!({"expect": "textDocument/signatureHelp"}),
                json!({"reply": help}),
                json!({"expect": "textDocument/signatureHelp"}),
                json!({"reply": {"signatures": []}}),
            ],
        );
        type_text(&view, vcx, "(");
        wait_until_vcx(vcx, open);
        view.update(vcx, |v, cx| v.run(Command::CursorLeft { select: false }, cx));
        wait_until_vcx(vcx, |vcx| requests(&log).len() == 2 && !open(vcx));
        assert_eq!(requests(&log)[1]["params"]["context"]["triggerKind"], 3, "a cursor move retriggers as a content change");
        assert_eq!(requests(&log)[1]["params"]["context"]["isRetrigger"], true);

        vcx.simulate_keystrokes("ctrl-shift-space");
        wait_until_vcx(vcx, open);
        assert_eq!(requests(&log)[2]["params"]["context"]["triggerKind"], 1, "ctrl+shift+space is Invoked");
        type_text(&view, vcx, "x");
        wait_until_vcx(vcx, |vcx| requests(&log).len() == 4 && !open(vcx));
        finish(&servers, vcx);
    }
}
