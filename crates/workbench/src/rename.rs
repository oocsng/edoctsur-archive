//! LSP rename: the box over the symbol (F2) and what an editor does with it: requests, keys, closing.
use crate::colors::color;
use crate::editor_view::{EditorFont, EditorView};
use crate::keymap::default_command_for;
use crate::lsp::LanguageServersGlobal;
use crate::lsp::apply::apply_workspace_edit;
use crate::references::Stamp;
use crate::scale::ui_scale;
use crate::text_input::LineModel;
use edoctsur_editor::{col_to_byte, word_at};
use edoctsur_lsp::client::RpcError;
use edoctsur_lsp::uri::path_to_uri;
use edoctsur_text::{Position, Range as TextRange};
use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, Styled, Task, div, px,
};
use lsp_types::request::{PrepareRenameRequest, Rename as RenameRequest};
use lsp_types::{OneOf, PrepareRenameResponse, RenameParams, TextDocumentIdentifier, TextDocumentPositionParams};

// source: .cache/code-oss/src/vs/editor/contrib/rename/browser/renameWidget.css and renameWidget.ts (_updateStyles, minWidth)
const RADIUS: f32 = 4.0;
const BORDER: f32 = 1.0;
const INPUT_PADDING: f32 = 3.0;
const MIN_WIDTH: f32 = 200.0;
const MESSAGE_FONT_SIZE: f32 = 13.0;
const CARET_WIDTH: f32 = 1.0;
const NOT_RENAMEABLE: &str = "The element can't be renamed.";

/// A rename being asked for or typed: no input yet while prepareRename is out, and no input with a message when it failed.
pub(crate) struct Rename {
    /// Where the symbol starts: the box covers it.
    pub(crate) at: Position,
    /// The cursor when F2 was pressed: where the rename is asked for.
    pos: Position,
    old: String,
    pub(crate) input: Option<LineModel>,
    pub(crate) message: Option<String>,
    stamp: Stamp,
    /// Extension rename provider handle when rename is backed by an extension rather than LSP.
    ext_handle: Option<u32>,
    /// The running request; dropping it cancels it.
    task: Option<Task<()>>,
}

impl Rename {
    /// The box over the symbol with the message under it, or the message alone under the cursor line.
    pub(crate) fn render(&self, (x, y): (f32, f32), font: &EditorFont, measure: &dyn Fn(&str) -> f32, cx: &App) -> Option<AnyElement> {
        if self.input.is_none() && self.message.is_none() {
            return None;
        }
        let scale = ui_scale(cx);
        let lh = font.line_height;
        let inset = (BORDER + BORDER + INPUT_PADDING) * scale; // widget border, input border, input padding
        let mut widget = div()
            .id("rename-widget")
            .absolute()
            .min_w(px(MIN_WIDTH * scale))
            .bg(color(cx, "editorWidget.background"))
            .text_color(color(cx, "input.foreground"))
            .border(px(BORDER))
            .border_color(color(cx, "widget.border"))
            .rounded(px(RADIUS * scale))
            .shadow_md()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col();
        widget = match &self.input {
            Some(_) => widget.left(px(x - inset)).top(px(y - inset)),
            None => widget.left(px(x)).top(px(y + lh)),
        };
        if let Some(input) = &self.input {
            let text = input.text();
            let at = |col: u32| measure(&text[..col_to_byte(&text, col)]);
            let s = input.primary();
            let (from, to, caret) = (at(s.start().column), at(s.end().column), at(s.head.column));
            widget = widget.child(
                div()
                    .p(px(INPUT_PADDING * scale))
                    .bg(color(cx, "input.background"))
                    .border(px(BORDER))
                    .border_color(color(cx, "input.border"))
                    .rounded(px(RADIUS * scale))
                    .child(
                        div()
                            .debug_selector(|| "rename-box".into())
                            .relative()
                            .h(px(lh))
                            .font_family(font.font.family.clone())
                            .text_size(px(font.size))
                            .line_height(px(lh))
                            .whitespace_nowrap()
                            .child(div().absolute().top_0().left(px(from)).w(px(to - from)).h(px(lh)).bg(color(cx, "editor.selectionBackground")))
                            .child(text.clone())
                            .child(div().absolute().top_0().left(px(caret)).w(px(CARET_WIDTH * scale)).h(px(lh)).bg(color(cx, "editorCursor.foreground"))),
                    ),
            );
        }
        if let Some(message) = &self.message {
            widget = widget.child(
                div()
                    .debug_selector(|| "rename-message".into())
                    .px(px(INPUT_PADDING * scale))
                    .py(px(2.0 * scale))
                    .text_size(px(MESSAGE_FONT_SIZE * scale))
                    .font_family("Segoe UI")
                    .bg(color(cx, "inputValidation.errorBackground"))
                    .text_color(color(cx, "inputValidation.errorForeground"))
                    .border_t(px(BORDER))
                    .border_color(color(cx, "inputValidation.errorBorder"))
                    .child(message.clone()),
            );
        }
        Some(widget.into_any_element())
    }
}

type Prepared = Result<Option<PrepareRenameResponse>, RpcError>;

impl EditorView {
    pub(crate) fn rename_input(&self) -> Option<&LineModel> {
        self.rename.as_ref()?.input.as_ref()
    }

    pub(crate) fn rename_input_mut(&mut self) -> Option<&mut LineModel> {
        self.rename.as_mut()?.input.as_mut()
    }

    /// F2: asks prepareRename where the server or extension has it, else takes the word at the cursor.
    pub(crate) fn rename_start(&mut self, cx: &mut Context<Self>) {
        self.rename = None;
        self.suggest_close(cx);
        self.hints_close(cx);
        let pos = self.state.primary().head;

        let lsp_ready = (|| {
            let (doc, path, lsp) = (self.lsp_doc()?, self.path.as_deref()?, cx.try_global::<LanguageServersGlobal>()?.0.clone());
            lsp.update(cx, |s, _| s.flush(doc));
            let (client, caps, lsp_version) = lsp.read(cx).server_for(doc)?;
            let prepare = match caps.rename_provider {
                Some(OneOf::Left(true)) => false,
                Some(OneOf::Right(o)) => o.prepare_provider == Some(true),
                _ => return None,
            };
            Some((doc, path.to_path_buf(), client, lsp_version, prepare))
        })();

        if let Some((doc, path, client, lsp_version, prepare)) = lsp_ready {
            let stamp = Stamp { doc: Some(doc), lsp_version: Some(lsp_version), buf_version: self.state.buffer.version() };
            let mut rename = Rename { at: pos, pos, old: String::new(), input: None, message: None, stamp, ext_handle: None, task: None };
            if prepare {
                let reply = client.request::<PrepareRenameRequest>(TextDocumentPositionParams {
                    text_document: TextDocumentIdentifier { uri: path_to_uri(&path) },
                    position: lsp_types::Position { line: pos.line, character: pos.column },
                });
                rename.task = Some(cx.spawn(async move |this, cx| {
                    let reply = reply.await;
                    let _ = this.update(cx, |v, cx| {
                        if v.is_current(stamp, cx) {
                            v.rename_prepared(reply, cx);
                        }
                    });
                }));
                self.rename = Some(rename);
            } else {
                self.rename = Some(rename);
                self.rename_prepared(Ok(Some(PrepareRenameResponse::DefaultBehavior { default_behavior: true })), cx);
            }
            cx.notify();
            return;
        }

        if crate::exthost::languages::has_rename_providers(self.ext_doc(), cx) {
            let stamp = Stamp { doc: None, lsp_version: None, buf_version: self.state.buffer.version() };
            let mut rename = Rename { at: pos, pos, old: String::new(), input: None, message: None, stamp, ext_handle: None, task: None };
            let task = crate::exthost::languages::prepare_rename(self.ext_doc(), pos, cx);
            rename.task = Some(cx.spawn(async move |this, cx| {
                let res = task.await;
                let _ = this.update(cx, |v, cx| {
                    if !v.is_current(stamp, cx) {
                        return;
                    }
                    match res {
                        Some(crate::exthost::languages::ExtPrepareRename::Prepared { handle, range, text }) => {
                            if let Some(r) = v.rename.as_mut() {
                                r.ext_handle = Some(handle);
                            }
                            v.rename_prepared(
                                Ok(Some(PrepareRenameResponse::RangeWithPlaceholder { range, placeholder: text })),
                                cx,
                            );
                        }
                        Some(crate::exthost::languages::ExtPrepareRename::DefaultBehavior { handle }) => {
                            if let Some(r) = v.rename.as_mut() {
                                r.ext_handle = Some(handle);
                            }
                            v.rename_prepared(
                                Ok(Some(PrepareRenameResponse::DefaultBehavior { default_behavior: true })),
                                cx,
                            );
                        }
                        Some(crate::exthost::languages::ExtPrepareRename::Rejected(msg)) => {
                            v.rename_prepared(Err(RpcError { code: 0, message: msg }), cx);
                        }
                        None => v.rename_prepared(Ok(None), cx),
                    }
                });
            }));
            self.rename = Some(rename);
            cx.notify();
        }
    }

    /// Opens the box on the symbol the server named, or shows why not.
    fn rename_prepared(&mut self, reply: Prepared, cx: &mut Context<Self>) {
        let Some(pos) = self.rename.as_ref().map(|r| r.pos) else { return };
        let buffer = &self.state.buffer;
        let range = |r: lsp_types::Range| {
            let (start, end) = (Position { line: r.start.line, column: r.start.character }, Position { line: r.end.line, column: r.end.character });
            buffer.clamp(start)..buffer.clamp(end)
        };
        let found = match reply {
            Ok(Some(PrepareRenameResponse::Range(r))) => Ok((range(r), None)),
            Ok(Some(PrepareRenameResponse::RangeWithPlaceholder { range: r, placeholder })) => Ok((range(r), Some(placeholder))),
            Ok(Some(PrepareRenameResponse::DefaultBehavior { .. })) => word_at(&buffer.line(pos.line), pos.column, &self.state.options.word_separators)
                .map(|(a, z)| (Position { line: pos.line, column: a }..Position { line: pos.line, column: z }, None))
                .ok_or_else(|| NOT_RENAMEABLE.to_string()),
            Ok(None) => Err(NOT_RENAMEABLE.to_string()),
            Err(e) => Err(e.message),
        };
        let found = found.map(|(r, placeholder)| (r.start, placeholder.unwrap_or_else(|| buffer.text_in(TextRange { start: r.start, end: r.end }))));
        let Some(rename) = self.rename.as_mut() else { return };
        rename.task = None;
        match found {
            Ok((at, old)) => {
                rename.at = at;
                rename.input = Some(LineModel::new(&old));
                rename.old = old;
            }
            Err(message) => rename.message = Some(message),
        }
        cx.notify();
    }

    /// Enter: asks for the rename and applies what comes back; an error or an empty answer shows under the box.
    fn rename_commit(&mut self, cx: &mut Context<Self>) {
        let Some(rename) = self.rename.as_mut() else { return };
        let Some(name) = rename.input.as_ref().map(LineModel::text) else { return };
        if rename.task.is_some() {
            return;
        }
        if name.is_empty() || name == rename.old {
            return self.rename_close(cx);
        }
        rename.message = None;
        let (stamp, pos, ext_handle) = (rename.stamp, rename.pos, rename.ext_handle);
        if let Some(handle) = ext_handle {
            let ext_task = crate::exthost::languages::rename(self.ext_doc(), pos, name, Some(handle), cx);
            let task = cx.spawn(async move |this, cx| {
                let reply = ext_task.await;
                let Ok(true) = this.update(cx, |v, cx| v.is_current(stamp, cx)) else {
                    let _ = this.update(cx, |v, cx| v.rename_close(cx));
                    return;
                };
                let applied = match reply {
                    Some(Ok(edit)) => cx.update(|cx| apply_workspace_edit(edit, cx)),
                    Some(Err(msg)) => Err(msg),
                    None => Err("No result.".to_string()),
                };
                let _ = this.update(cx, |v, cx| match applied {
                    Ok(()) => v.rename_close(cx),
                    Err(message) => {
                        if let Some(r) = v.rename.as_mut() {
                            r.task = None;
                            r.message = Some(message);
                        }
                        cx.notify();
                    }
                });
            });
            if let Some(r) = self.rename.as_mut() {
                r.task = Some(task);
            }
            cx.notify();
            return;
        }
        let (Some(doc), Some(path), Some(lsp)) = (stamp.doc, self.path.as_deref(), cx.try_global::<LanguageServersGlobal>().map(|g| g.0.clone())) else { return };
        let Some((client, _, _)) = lsp.read(cx).server_for(doc) else { return self.rename_close(cx) };
        let reply = client.request::<RenameRequest>(RenameParams {
            text_document_position: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri: path_to_uri(path) },
                position: lsp_types::Position { line: pos.line, character: pos.column },
            },
            new_name: name,
            work_done_progress_params: Default::default(),
        });
        let task = cx.spawn(async move |this, cx| {
            let reply = reply.await;
            // the edit is applied outside any update of this view: it edits this view too
            let Ok(true) = this.update(cx, |v, cx| v.is_current(stamp, cx)) else {
                let _ = this.update(cx, |v, cx| v.rename_close(cx));
                return;
            };
            let applied = match reply {
                Ok(Some(edit)) => cx.update(|cx| apply_workspace_edit(edit, cx)),
                Ok(None) => Err("No result.".to_string()),
                Err(e) => Err(e.message),
            };
            let _ = this.update(cx, |v, cx| match applied {
                Ok(()) => v.rename_close(cx),
                Err(message) => {
                    if let Some(r) = v.rename.as_mut() {
                        r.task = None;
                        r.message = Some(message);
                    }
                    cx.notify();
                }
            });
        });
        if let Some(r) = self.rename.as_mut() {
            r.task = Some(task);
        }
        cx.notify();
    }

    pub(crate) fn rename_close(&mut self, cx: &mut Context<Self>) {
        if self.rename.take().is_some() {
            cx.notify();
        }
    }

    /// Keys while a rename is open. The box owns every key that means something to the editor; plain text goes
    /// through the input handler. Without a box (a request out, a message showing) any key dismisses it.
    pub(crate) fn rename_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(rename) = self.rename.as_mut() else { return false };
        let Some(input) = rename.input.as_mut() else {
            self.rename_close(cx);
            return false;
        };
        match key {
            "enter" => self.rename_commit(cx),
            "escape" => self.rename_close(cx),
            _ if input.key(key) => cx.notify(),
            _ if default_command_for(key).is_some() => {}
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::app::Workbench;
    use crate::editor_area::TabContent;
    use crate::editor_view::EditorView;
    use crate::lsp::test_support::{count_method, read_log, wait_until_vcx, with_syntax, write_script};
    use crate::lsp::{LanguageServers, LanguageServersGlobal};
    use edoctsur_editor::EditorState;
    use edoctsur_lsp::uri::path_to_uri;
    use edoctsur_text::Position;
    use gpui::{AppContext, Entity, EntityInputHandler, TestAppContext, VisualContext, VisualTestContext};
    use serde_json::{Value, json};
    use std::path::{Path, PathBuf};

    const TEXT: &str = "fn main() {\n    let foo = 1;\n    foo + 1;\n}\n";

    fn script(caps: Value, steps: Vec<Value>) -> Value {
        let mut script = vec![
            json!({"expect": "initialize"}),
            json!({"reply": {"capabilities": caps}}),
            json!({"expect": "initialized"}),
            json!({"expect": "textDocument/didOpen"}),
        ];
        script.extend(steps);
        script.extend([json!({"expect": "shutdown"}), json!({"reply": null}), json!({"expect": "exit"}), json!({"exit": 0})]);
        Value::Array(script)
    }

    /// An editor on a.rs with its cursor on foo and its server ready; steps is what the fake server does after didOpen.
    fn boot<'a>(cx: &'a mut TestAppContext, dir: &Path, caps: Value, steps: Vec<Value>) -> (Entity<EditorView>, &'a mut VisualTestContext, PathBuf, Entity<LanguageServers>) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let file = dir.join("a.rs");
        std::fs::write(&file, TEXT).unwrap();
        let (cmd, log) = write_script(dir, "rename.json", script(caps, steps));
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));
        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file), cx));
        vcx.focus(&view);
        ready(&view, &servers, &log, vcx);
        view.update(vcx, |v, cx| v.reveal_position(Position { line: 1, column: 10 }, cx));
        (view, vcx, log, servers)
    }

    fn ready(view: &Entity<EditorView>, servers: &Entity<LanguageServers>, log: &Path, vcx: &mut VisualTestContext) {
        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some()) && count_method(log, "textDocument/didOpen") >= 1
        });
    }

    fn finish(servers: &Entity<LanguageServers>, vcx: &mut VisualTestContext) {
        futures::executor::block_on(servers.update(vcx, |s, _| s.shutdown()));
    }

    fn boxed(view: &Entity<EditorView>, vcx: &mut VisualTestContext) -> Option<String> {
        view.read_with(vcx, |v, _| v.rename_input().map(|i| i.text()))
    }

    fn type_text(view: &Entity<EditorView>, vcx: &mut VisualTestContext, text: &str) {
        view.update_in(vcx, |v, window, cx| v.replace_text_in_range(None, text, window, cx));
    }

    fn requests(log: &Path, method: &str) -> Vec<Value> {
        read_log(log).into_iter().filter(|m| m["method"] == method).collect()
    }

    const PREPARE: fn() -> Value = || json!({"renameProvider": {"prepareProvider": true}});

    #[gpui::test]
    fn f2_opens_the_box_on_prepare_rename_range_with_text_selected(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let range = json!({"start": {"line": 1, "character": 8}, "end": {"line": 1, "character": 11}});
        let (view, vcx, log, servers) = boot(cx, dir.path(), PREPARE(), vec![json!({"expect": "textDocument/prepareRename"}), json!({"reply": range})]);
        vcx.simulate_keystrokes("f2");
        wait_until_vcx(vcx, |vcx| boxed(&view, vcx).is_some());
        assert_eq!(requests(&log, "textDocument/prepareRename")[0]["params"]["position"], json!({"line": 1, "character": 10}));
        assert_eq!(boxed(&view, vcx), Some("foo".into()));
        let selected = view.update_in(vcx, |v, w, cx| v.selected_text_range(false, w, cx).unwrap());
        assert_eq!(selected.range, 0..3, "the old name is selected");

        // the text of the box sits exactly over the symbol
        let widget = vcx.debug_bounds("rename-box").expect("the box is drawn");
        let editor = view.read_with(vcx, |v, _| v.editor_bounds());
        let (x, y) = view.update_in(vcx, |v, w, _| v.point_at(w, Position { line: 1, column: 8 }));
        assert!((f32::from(widget.origin.x - editor.origin.x) - x).abs() < 0.5, "left");
        assert!((f32::from(widget.origin.y - editor.origin.y) - y).abs() < 0.5, "top");
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn prepare_rename_error_shows_message_and_no_box(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, vcx, log, servers) = boot(
            cx,
            dir.path(),
            PREPARE(),
            vec![json!({"expect": "textDocument/prepareRename"}), json!({"reply_error": {"code": -32602, "message": "cannot rename here"}})],
        );
        vcx.simulate_keystrokes("f2");
        wait_until_vcx(vcx, |vcx| view.read_with(vcx, |v, _| v.rename.as_ref().is_some_and(|r| r.message.is_some())));
        assert_eq!(view.read_with(vcx, |v, _| v.rename.as_ref().unwrap().message.clone()), Some("cannot rename here".into()));
        assert!(boxed(&view, vcx).is_none());
        assert!(vcx.debug_bounds("rename-box").is_none());
        assert!(vcx.debug_bounds("rename-message").is_some());
        vcx.simulate_keystrokes("down");
        assert!(view.read_with(vcx, |v, _| v.rename.is_none()), "any key dismisses the message");
        assert!(requests(&log, "textDocument/rename").is_empty());
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn enter_applies_the_workspace_edit_across_two_files_one_unopened(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.rs"), dir.path().join("b.rs"));
        std::fs::write(&a, "fn foo() {}\nfoo();\n").unwrap();
        std::fs::write(&b, "foo();\n").unwrap();
        let edit = |l: u32, from: u32, to: u32| json!({"range": {"start": {"line": l, "character": from}, "end": {"line": l, "character": to}}, "newText": "bar"});
        let changes = json!({"changes": {path_to_uri(&a).as_str(): [edit(0, 3, 6), edit(1, 0, 3)], path_to_uri(&b).as_str(): [edit(0, 0, 3)]}});
        let (cmd, log) = write_script(
            dir.path(),
            "rename.json",
            script(json!({"renameProvider": true}), vec![json!({"expect": "textDocument/rename"}), json!({"reply": changes})]),
        );
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));
        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
            wb.open_path(a.clone(), false, window, cx);
            wb
        });
        let view = wb.read_with(vcx, |wb, _| wb.area.active_view().unwrap().clone());
        ready(&view, &servers, &log, vcx);
        vcx.focus(&view);
        view.update(vcx, |v, cx| v.reveal_position(Position { line: 0, column: 4 }, cx));

        vcx.simulate_keystrokes("f2");
        assert_eq!(boxed(&view, vcx), Some("foo".into()), "without prepareRename the box takes the word at the cursor");
        type_text(&view, vcx, "bar");
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "fn foo() {}\nfoo();\n", "typing goes to the box, not the buffer");
        vcx.simulate_keystrokes("enter");
        wait_until_vcx(vcx, |vcx| view.read_with(vcx, |v, _| v.full_text() == "fn bar() {}\nbar();\n"));

        let b_text = wb.read_with(vcx, |wb, cx| {
            let tab = wb.area.model.tabs().iter().find(|t| t.path.as_ref() == Some(&b)).expect("b.rs was opened");
            match wb.area.content.get(&tab.id) {
                Some(TabContent::Text(v)) => v.read(cx).full_text(),
                _ => panic!("b.rs is a text tab"),
            }
        });
        assert_eq!(b_text, "bar();\n");
        assert!(view.read_with(vcx, |v, _| v.rename.is_none()), "the box closes");
        let sent = &requests(&log, "textDocument/rename")[0]["params"];
        assert_eq!((sent["newName"].clone(), sent["position"].clone()), (json!("bar"), json!({"line": 0, "character": 4})));
        assert_eq!(sent["textDocument"]["uri"], path_to_uri(&a).as_str());
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn escape_cancels_without_a_request(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, vcx, log, servers) = boot(cx, dir.path(), json!({"renameProvider": true}), vec![]);
        vcx.simulate_keystrokes("f2");
        assert!(boxed(&view, vcx).is_some());
        type_text(&view, vcx, "bar");
        vcx.simulate_keystrokes("escape");
        assert!(view.read_with(vcx, |v, _| v.rename.is_none()));
        assert!(vcx.debug_bounds("rename-box").is_none());
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), TEXT);
        finish(&servers, vcx);
        assert_eq!(count_method(&log, "textDocument/rename") + count_method(&log, "textDocument/prepareRename"), 0);
    }

    #[gpui::test]
    fn the_box_edits_its_own_text_and_leaves_the_buffer_alone(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, vcx, _log, servers) = boot(cx, dir.path(), json!({"renameProvider": true}), vec![]);
        vcx.simulate_keystrokes("f2");
        type_text(&view, vcx, "xyz");
        vcx.simulate_keystrokes("home delete");
        assert_eq!(boxed(&view, vcx), Some("yz".into()));
        vcx.simulate_keystrokes("end backspace left");
        type_text(&view, vcx, "ế");
        assert_eq!(boxed(&view, vcx), Some("ếy".into()));
        vcx.simulate_keystrokes("ctrl-a backspace");
        assert_eq!(boxed(&view, vcx), Some("".into()));
        // an IME composition replaces itself until it is committed
        view.update_in(vcx, |v, w, cx| v.replace_and_mark_text_in_range(None, "ba", Some(2..2), w, cx));
        assert_eq!(view.update_in(vcx, |v, w, cx| v.marked_text_range(w, cx)), Some(0..2));
        type_text(&view, vcx, "bar");
        assert_eq!(boxed(&view, vcx), Some("bar".into()));
        assert_eq!(view.update_in(vcx, |v, w, cx| v.marked_text_range(w, cx)), None);
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), TEXT);
        finish(&servers, vcx);
    }
}
