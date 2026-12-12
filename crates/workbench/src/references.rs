//! Go to definition, implementation, type definition and references; the References side-bar view.
use crate::app::Workbench;
use crate::colors::color;
use crate::editor_area::TabContent;
use crate::editor_view::EditorView;
use crate::file_icons;
use crate::layout::LIST_ROW_HEIGHT;
use crate::lsp::{DocId, LanguageServersGlobal};
use crate::scale::ui_scale;
use edoctsur_editor::col_to_byte;
use edoctsur_lsp::client::RpcError;
use edoctsur_lsp::uri::{path_to_uri, uri_to_path};
use edoctsur_text::{Position, Range};
use gpui::{
    AnyElement, App, ClickEvent, Context, EventEmitter, InteractiveElement, IntoElement, ParentElement, ScrollStrategy,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use lsp_types::request::{GotoDefinition, GotoImplementation, GotoTypeDefinition, References};
use lsp_types::{
    GotoDefinitionParams, GotoDefinitionResponse, ReferenceContext, ReferenceParams, ServerCapabilities,
    TextDocumentIdentifier, TextDocumentPositionParams,
};
use serde_json::Value;
use std::future::Future;
use std::ops::Range as BytesRange;
use std::path::{Path, PathBuf};
use std::pin::Pin;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GotoKind {
    Definition,
    Implementation,
    TypeDefinition,
    References,
}

impl GotoKind {
    pub(crate) fn from_command(id: &str) -> Option<Self> {
        Some(match id {
            "editor.action.revealDefinition" => Self::Definition,
            "editor.action.goToImplementation" => Self::Implementation,
            "editor.action.goToTypeDefinition" => Self::TypeDefinition,
            "editor.action.goToReferences" | "references-view.findReferences" => Self::References,
            _ => return None,
        })
    }

    fn offered_by(self, caps: &ServerCapabilities) -> bool {
        let provider = match self {
            Self::Definition => serde_json::to_value(&caps.definition_provider),
            Self::Implementation => serde_json::to_value(&caps.implementation_provider),
            Self::TypeDefinition => serde_json::to_value(&caps.type_definition_provider),
            Self::References => serde_json::to_value(&caps.references_provider),
        };
        !matches!(provider, Ok(Value::Null | Value::Bool(false)) | Err(_))
    }
}

/// A file and the range in it that a request answered with.
pub(crate) type Place = (PathBuf, Range);

/// What an editor tells the workbench when a request found something.
pub(crate) struct Navigate {
    pub kind: GotoKind,
    pub places: Vec<Place>,
}

impl EventEmitter<Navigate> for EditorView {}

fn text_range(r: lsp_types::Range) -> Range {
    let at = |p: lsp_types::Position| Position { line: p.line, column: p.character };
    let (a, z) = (at(r.start), at(r.end));
    if a <= z { Range { start: a, end: z } } else { Range { start: z, end: a } }
}

/// Locations of any shape a server may answer with; a link selects its target's name, not the whole target.
fn places(reply: Option<GotoDefinitionResponse>) -> Vec<Place> {
    let found: Vec<(lsp_types::Uri, lsp_types::Range)> = match reply {
        None => Vec::new(),
        Some(GotoDefinitionResponse::Scalar(l)) => vec![(l.uri, l.range)],
        Some(GotoDefinitionResponse::Array(ls)) => ls.into_iter().map(|l| (l.uri, l.range)).collect(),
        Some(GotoDefinitionResponse::Link(ls)) => ls.into_iter().map(|l| (l.target_uri, l.target_selection_range)).collect(),
    };
    found.into_iter().filter_map(|(uri, r)| Some((uri_to_path(&uri)?, text_range(r)))).collect()
}

type Reply = Pin<Box<dyn Future<Output = Result<Option<GotoDefinitionResponse>, RpcError>>>>;

/// The document versions a request was made against; an answer for older ones is stale.
#[derive(Clone, Copy)]
pub(crate) struct Stamp {
    pub(crate) doc: Option<DocId>,
    pub(crate) lsp_version: Option<i32>,
    pub(crate) buf_version: u64,
}

pub(crate) struct Request {
    pub stamp: Stamp,
    pub reply: Reply,
}

/// Whether a reply is non-empty, for the ctrl+hover link.
pub(crate) fn found(reply: &Result<Option<GotoDefinitionResponse>, RpcError>) -> bool {
    matches!(reply, Ok(r) if !places(r.clone()).is_empty())
}

impl EditorView {
    /// Sends the request for `kind` at a position; None when neither LSP nor any extension offers it.
    pub(crate) fn begin_goto(&self, kind: GotoKind, at: Position, cx: &mut Context<Self>) -> Option<Request> {
        let mut stamp = Stamp { doc: None, lsp_version: None, buf_version: self.state.buffer.version() };

        let lsp_reply: Option<Reply> = (|| {
            let (doc, path, lsp) = (self.lsp_doc()?, self.path.as_deref()?, cx.try_global::<LanguageServersGlobal>()?.0.clone());
            lsp.update(cx, |s, _| s.flush(doc));
            let (client, caps, lsp_version) = lsp.read(cx).server_for(doc)?;
            if !kind.offered_by(&caps) {
                return None;
            }
            stamp.doc = Some(doc);
            stamp.lsp_version = Some(lsp_version);
            let position = TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri: path_to_uri(path) },
                position: lsp_types::Position { line: at.line, character: at.column },
            };
            let params = GotoDefinitionParams {
                text_document_position_params: position.clone(),
                work_done_progress_params: Default::default(),
                partial_result_params: Default::default(),
            };
            let reply: Reply = match kind {
                GotoKind::Definition => Box::pin(client.request::<GotoDefinition>(params)),
                GotoKind::Implementation => Box::pin(client.request::<GotoImplementation>(params)),
                GotoKind::TypeDefinition => Box::pin(client.request::<GotoTypeDefinition>(params)),
                GotoKind::References => {
                    let pending = client.request::<References>(ReferenceParams {
                        text_document_position: position,
                        work_done_progress_params: Default::default(),
                        partial_result_params: Default::default(),
                        context: ReferenceContext { include_declaration: true },
                    });
                    Box::pin(async move { pending.await.map(|r| r.map(GotoDefinitionResponse::Array)) })
                }
            };
            Some(reply)
        })();

        let ext_kind = match kind {
            GotoKind::Definition => Some(crate::exthost::languages::LocationKind::Definition),
            GotoKind::Implementation => Some(crate::exthost::languages::LocationKind::Implementation),
            GotoKind::References => Some(crate::exthost::languages::LocationKind::References),
            GotoKind::TypeDefinition => None,
        };
        let ext_task = ext_kind
            .filter(|&k| crate::exthost::languages::has_location_providers(k, self.ext_doc(), cx))
            .map(|k| crate::exthost::languages::locations(k, self.ext_doc(), at, true, cx));

        if lsp_reply.is_none() && ext_task.is_none() {
            return None;
        }

        let reply: Reply = match (lsp_reply, ext_task) {
            (Some(lsp), None) => lsp,
            (None, Some(ext)) => Box::pin(async move {
                let locs = ext.await;
                Ok((!locs.is_empty()).then_some(GotoDefinitionResponse::Array(locs)))
            }),
            (Some(lsp), Some(ext)) => Box::pin(async move {
                let (lsp_res, ext_locs) = (lsp.await, ext.await);
                let mut merged: Vec<lsp_types::Location> = match lsp_res {
                    Ok(Some(GotoDefinitionResponse::Scalar(l))) => vec![l],
                    Ok(Some(GotoDefinitionResponse::Array(ls))) => ls,
                    Ok(Some(GotoDefinitionResponse::Link(ls))) => ls
                        .into_iter()
                        .map(|l| lsp_types::Location { uri: l.target_uri, range: l.target_selection_range })
                        .collect(),
                    Ok(None) | Err(_) => Vec::new(),
                };
                for loc in ext_locs {
                    if !merged.iter().any(|m| m.uri == loc.uri && m.range == loc.range) {
                        merged.push(loc);
                    }
                }
                Ok((!merged.is_empty()).then_some(GotoDefinitionResponse::Array(merged)))
            }),
            (None, None) => unreachable!(),
        };
        Some(Request { stamp, reply })
    }

    /// False when the text changed since the request was made.
    pub(crate) fn is_current(&self, stamp: Stamp, cx: &App) -> bool {
        if self.state.buffer.version() != stamp.buf_version {
            return false;
        }
        match (stamp.doc, stamp.lsp_version) {
            (Some(doc), Some(v)) => {
                let lsp_version = cx.try_global::<LanguageServersGlobal>().and_then(|g| g.0.read(cx).server_for(doc).map(|(_, _, ver)| ver));
                lsp_version == Some(v)
            }
            _ => true,
        }
    }

    pub(crate) fn go_to(&mut self, kind: GotoKind, at: Position, cx: &mut Context<Self>) {
        let Some(Request { stamp, reply }) = self.begin_goto(kind, at, cx) else { return };
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            let _ = this.update(cx, |v, cx| {
                if let Ok(reply) = reply
                    && v.is_current(stamp, cx)
                {
                    let places = places(reply);
                    if !places.is_empty() {
                        cx.emit(Navigate { kind, places });
                    }
                }
            });
        })
        .detach();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    File { path: PathBuf, count: usize },
    /// The line's text without its indentation, and the match in it (byte offsets).
    Match { path: PathBuf, range: Range, text: String, hl: BytesRange<usize> },
}

#[derive(Default)]
pub(crate) struct ReferencesState {
    pub rows: Vec<Row>,
    selected: Option<usize>,
    scroll: Option<UniformListScrollHandle>,
}

impl ReferencesState {
    /// Results grouped by file in the order the files first appear; `source` gives a file's text.
    // shortcut: a very long line is shown whole; clip it around the match if a minified file makes the view slow.
    fn new(places: &[Place], mut source: impl FnMut(&Path) -> String) -> Self {
        let mut files: Vec<&Path> = Vec::new();
        for (path, _) in places {
            if !files.contains(&path.as_path()) {
                files.push(path);
            }
        }
        let mut rows = Vec::new();
        for path in files {
            let mut ranges: Vec<Range> = places.iter().filter(|(p, _)| p == path).map(|(_, r)| *r).collect();
            ranges.sort_by_key(|r| (r.start.line, r.start.column));
            rows.push(Row::File { path: path.to_path_buf(), count: ranges.len() });
            let text = source(path);
            let lines: Vec<&str> = text.split('\n').collect();
            for range in ranges {
                let line = lines.get(range.start.line as usize).map_or("", |l| l.trim_end_matches('\r'));
                let start = col_to_byte(line, range.start.column);
                let end = if range.end.line == range.start.line { col_to_byte(line, range.end.column) } else { line.len() };
                let indent = line.len() - line.trim_start().len();
                let text = line[indent..].to_string();
                let hl = start.saturating_sub(indent).min(text.len())..end.saturating_sub(indent).min(text.len());
                rows.push(Row::Match { path: path.to_path_buf(), range, text, hl });
            }
        }
        Self { rows, selected: None, scroll: None }
    }
}

impl Workbench {
    /// The text of a file as the editor sees it: the open tab's, else the one on disk.
    fn source_of(&self, path: &Path, cx: &App) -> String {
        self.area
            .content
            .values()
            .find_map(|c| match c {
                TabContent::Text(v) if v.read(cx).path.as_deref() == Some(path) => Some(v.read(cx).full_text()),
                _ => None,
            })
            .or_else(|| std::fs::read_to_string(path).ok())
            .unwrap_or_default()
    }

    /// One result is opened; several are listed in the References view and the first is opened.
    /// Find References only lists: it must not move the user away from where they are.
    // shortcut: VS Code peeks several results in place; peek comes with the diff editor.
    pub(crate) fn show_locations(&mut self, kind: GotoKind, places: Vec<Place>, window: &mut Window, cx: &mut Context<Self>) {
        if kind == GotoKind::References || places.len() > 1 {
            self.references = ReferencesState::new(&places, |p| self.source_of(p, cx));
            self.show_references = true;
            self.layout.sidebar_visible = true;
            cx.notify();
        }
        if kind != GotoKind::References
            && let Some((path, range)) = places.into_iter().next()
        {
            self.open_at(path, range, window, cx);
        }
    }

    fn reference_activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.references.selected = Some(i);
        if let Some(Row::Match { path, range, .. }) = self.references.rows.get(i).cloned() {
            self.open_at(path, range, window, cx);
        }
        cx.notify();
    }

    pub(crate) fn render_references(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.references.rows.len();
        let scroll = self.references.scroll.get_or_insert_with(UniformListScrollHandle::new).clone();
        if let Some(i) = self.references.selected {
            scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        }
        div().id("references-view").debug_selector(|| "references-view".into()).size_full().child(
            uniform_list("references-rows", count, cx.processor(|this, range: std::ops::Range<usize>, _, cx| range.map(|i| this.reference_row(i, cx)).collect::<Vec<_>>()))
                .track_scroll(&scroll)
                .size_full(),
        )
    }

    fn reference_row(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        const INDENT: f32 = 22.0;
        let s = ui_scale(cx);
        let selected = self.references.selected == Some(i);
        let (hover_bg, sel_bg, sel_fg) = (color(cx, "list.hoverBackground"), color(cx, "list.activeSelectionBackground"), color(cx, "list.activeSelectionForeground"));
        let (fg, dim, highlight) = (color(cx, "foreground"), color(cx, "descriptionForeground"), color(cx, "list.highlightForeground"));
        let row_fg = if selected { sel_fg } else { fg };
        let content = match &self.references.rows[i] {
            Row::File { path, count } => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let dir = path.parent().map(|d| self.folder.as_deref().and_then(|f| d.strip_prefix(f).ok()).unwrap_or(d).to_string_lossy().into_owned()).unwrap_or_default();
                let icon = file_icons::file_icon(cx, &name, row_fg);
                let has_icon = icon.is_some();
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .pl(px(4. * s))
                    .children(icon)
                    .child(div().when(has_icon, |d| d.pl(px(6. * s))).flex_none().child(name))
                    .child(div().pl(px(6. * s)).min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(dim).child(dir))
                    .child(div().flex_none().px(px(8. * s)).ml_auto().text_color(dim).child(count.to_string()))
                    .into_any_element()
            }
            Row::Match { text, hl, .. } => div()
                .flex()
                .w_full()
                .pl(px(INDENT * s))
                .overflow_hidden()
                .whitespace_nowrap()
                .child(text[..hl.start].to_string())
                .child(div().text_color(highlight).child(text[hl.clone()].to_string()))
                .child(text[hl.end..].to_string())
                .into_any_element(),
        };
        div()
            .w_full()
            .h(px(LIST_ROW_HEIGHT * s))
            .px(px(4. * s))
            .child(
                div()
                    .id(("references-row", i))
                    .debug_selector(move || format!("references-row:{i}"))
                    .size_full()
                    .rounded(px(4. * s))
                    .flex()
                    .items_center()
                    .when(selected, |d| d.bg(sel_bg).text_color(sel_fg))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                    .child(content)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.reference_activate(i, window, cx))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;    use crate::lsp::test_support::{count_method, read_log, wait_until_vcx, with_syntax, write_script};
    use crate::lsp::{LanguageServers, LanguageServersGlobal};
    use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, point, px};
    use serde_json::{Value, json};
    use std::fs;

    const A: &str = "fn greet() {}\nfn main() { greet(); }\n";
    const B: &str = "// b\nfn target() {}\nfn other() {}\n";

    fn range(sl: u32, sc: u32, el: u32, ec: u32) -> Value {
        json!({"start": {"line": sl, "character": sc}, "end": {"line": el, "character": ec}})
    }

    fn loc(path: &Path, sl: u32, sc: u32, el: u32, ec: u32) -> Value {
        json!({"uri": path_to_uri(path).as_str(), "range": range(sl, sc, el, ec)})
    }

    /// A workbench on the folder with `a` open and its server ready; the server answers one `method` request with `reply`.
    fn boot<'a>(
        cx: &'a mut TestAppContext,
        dir: &Path,
        a: &Path,
        caps: Value,
        method: &str,
        reply: Value,
    ) -> (Entity<Workbench>, &'a mut VisualTestContext, PathBuf, Entity<LanguageServers>) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let (cmd, log) = write_script(
            dir,
            "goto.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": caps}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": method},
                {"reply": reply},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));
        let folder = dir.to_path_buf();
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(Some(folder), window, cx));
        let a = a.to_path_buf();
        wb.update_in(vcx, |wb, window, cx| wb.open_path(a, false, window, cx));
        vcx.run_until_parked();
        wait_until_vcx(vcx, |vcx| {
            let doc = wb.read_with(vcx, |wb, cx| wb.area.active_view().and_then(|v| v.read(cx).lsp_doc()));
            doc.is_some_and(|d| servers.read_with(vcx, |s, _| s.server_for(d).is_some()))
                && count_method(&log, "textDocument/didOpen") == 1
        });
        (wb, vcx, log, servers)
    }

    fn active_path(wb: &Entity<Workbench>, vcx: &mut VisualTestContext) -> Option<PathBuf> {
        wb.read_with(vcx, |wb, cx| wb.area.active_view().and_then(|v| v.read(cx).path.clone()))
    }

    fn selection(wb: &Entity<Workbench>, vcx: &mut VisualTestContext) -> ((u32, u32), (u32, u32)) {
        wb.read_with(vcx, |wb, cx| {
            let v = wb.area.active_view().unwrap().read(cx);
            let s = v.state.primary();
            ((s.anchor.line, s.anchor.column), (s.head.line, s.head.column))
        })
    }

    fn finish(servers: &Entity<LanguageServers>, vcx: &mut VisualTestContext) {
        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn f12_with_one_location_opens_and_selects_it(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.rs"), dir.path().join("b.rs"));
        fs::write(&a, A).unwrap();
        fs::write(&b, B).unwrap();
        let (wb, vcx, log, servers) =
            boot(cx, dir.path(), &a, json!({"definitionProvider": true}), "textDocument/definition", loc(&b, 1, 3, 1, 9));

        vcx.simulate_keystrokes("f12");
        wait_until_vcx(vcx, |vcx| active_path(&wb, vcx) == Some(b.clone()));
        assert_eq!(selection(&wb, vcx), ((1, 3), (1, 9)));
        let req = read_log(&log).into_iter().find(|m| m["method"] == "textDocument/definition").unwrap();
        assert_eq!(req["params"]["position"], json!({"line": 0, "character": 0}));
        assert_eq!(req["params"]["textDocument"]["uri"], path_to_uri(&a).as_str());
        let initialize = read_log(&log).into_iter().find(|m| m["method"] == "initialize").unwrap();
        assert_eq!(initialize["params"]["capabilities"]["textDocument"]["definition"]["linkSupport"], true);
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn location_links_use_target_selection_range(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.rs"), dir.path().join("b.rs"));
        fs::write(&a, A).unwrap();
        fs::write(&b, B).unwrap();
        let link = json!([{
            "originSelectionRange": range(0, 3, 0, 8),
            "targetUri": path_to_uri(&b).as_str(),
            "targetRange": range(1, 0, 1, 14),
            "targetSelectionRange": range(1, 3, 1, 9)
        }]);
        let (wb, vcx, _log, servers) =
            boot(cx, dir.path(), &a, json!({"typeDefinitionProvider": true}), "textDocument/typeDefinition", link);

        wb.update_in(vcx, |wb, window, cx| wb.run_command("editor.action.goToTypeDefinition", window, cx));
        wait_until_vcx(vcx, |vcx| active_path(&wb, vcx) == Some(b.clone()));
        assert_eq!(selection(&wb, vcx), ((1, 3), (1, 9)));
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn several_results_open_the_first_and_list_all_in_references(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.rs"), dir.path().join("b.rs"));
        fs::write(&a, A).unwrap();
        fs::write(&b, B).unwrap();
        let several = json!([loc(&b, 1, 3, 1, 9), loc(&a, 1, 12, 1, 17), loc(&b, 2, 3, 2, 8)]);
        let (wb, vcx, _log, servers) =
            boot(cx, dir.path(), &a, json!({"implementationProvider": true}), "textDocument/implementation", several);

        vcx.simulate_keystrokes("ctrl-f12");
        wait_until_vcx(vcx, |vcx| active_path(&wb, vcx) == Some(b.clone()));
        assert_eq!(selection(&wb, vcx), ((1, 3), (1, 9)));

        vcx.run_until_parked();
        let shown = wb.read_with(vcx, |wb, _| {
            wb.references
                .rows
                .iter()
                .map(|r| match r {
                    Row::File { path, count } => format!("{} {count}", path.file_name().unwrap().to_string_lossy()),
                    Row::Match { text, hl, .. } => format!("{}|{}", text, &text[hl.clone()]),
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(
            shown,
            ["b.rs 2", "fn target() {}|target", "fn other() {}|other", "a.rs 1", "fn main() { greet(); }|greet"]
        );
        assert!(vcx.debug_bounds("references-view").is_some(), "the References view is shown in the side bar");

        // A click on a row reveals it.
        let row = vcx.debug_bounds("references-row:4").expect("the last row is laid out");
        vcx.simulate_click(row.center(), Modifiers::none());
        wait_until_vcx(vcx, |vcx| active_path(&wb, vcx) == Some(a.clone()));
        assert_eq!(selection(&wb, vcx), ((1, 12), (1, 17)));
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn ctrl_click_goes_to_definition_and_plain_click_does_not(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.rs"), dir.path().join("b.rs"));
        fs::write(&a, A).unwrap();
        fs::write(&b, B).unwrap();
        let (wb, vcx, log, servers) =
            boot(cx, dir.path(), &a, json!({"definitionProvider": true}), "textDocument/definition", loc(&b, 1, 3, 1, 9));

        // Line 1 is "fn main() { greet(); }": column 14 is inside "greet".
        let pt = wb.read_with(vcx, |wb, cx| {
            let v = wb.area.active_view().unwrap().read(cx);
            let (b, lh) = (v.editor_bounds(), v.font_line_height());
            point(b.origin.x + px(v.editor_gutter() + 14.0 * 7.5), b.origin.y + px(1.5 * lh))
        });
        vcx.simulate_click(pt, Modifiers::none());
        vcx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(100));
        vcx.run_until_parked();
        assert_eq!(count_method(&log, "textDocument/definition"), 0);
        assert_eq!(active_path(&wb, vcx), Some(a.clone()));

        vcx.simulate_click(pt, Modifiers::control());
        wait_until_vcx(vcx, |vcx| active_path(&wb, vcx) == Some(b.clone()));
        let req = read_log(&log).into_iter().find(|m| m["method"] == "textDocument/definition").unwrap();
        assert_eq!(req["params"]["position"]["line"], 1);
        assert!((12..=17).contains(&req["params"]["position"]["character"].as_u64().unwrap()));
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn ctrl_hover_underlines_a_word_that_has_a_definition(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.rs"), dir.path().join("b.rs"));
        fs::write(&a, A).unwrap();
        fs::write(&b, B).unwrap();
        let (wb, vcx, _log, servers) =
            boot(cx, dir.path(), &a, json!({"definitionProvider": true}), "textDocument/definition", loc(&b, 1, 3, 1, 9));
        let view = wb.read_with(vcx, |wb, _| wb.area.active_view().unwrap().clone());
        let pt = view.read_with(vcx, |v, _| {
            let (b, lh) = (v.editor_bounds(), v.font_line_height());
            point(b.origin.x + px(v.editor_gutter() + 14.0 * 7.5), b.origin.y + px(1.5 * lh))
        });
        let linked = |vcx: &mut VisualTestContext| {
            view.read_with(vcx, |v, cx| v.line_text_runs(1, cx).iter().any(|r| r.underline.is_some_and(|u| !u.wavy)))
        };

        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        vcx.run_until_parked();
        assert!(!linked(vcx), "no link without ctrl");
        vcx.simulate_mouse_move(pt, None, Modifiers::control());
        wait_until_vcx(vcx, |vcx| linked(vcx));
        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        assert!(!linked(vcx), "the link goes when ctrl is released");
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn a_location_in_an_unopened_file_with_a_space_in_its_path_opens_it(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.rs");
        fs::write(&a, A).unwrap();
        let spaced = dir.path().join("my dir").join("x y.rs");
        fs::create_dir_all(spaced.parent().unwrap()).unwrap();
        fs::write(&spaced, B).unwrap();
        let (wb, vcx, _log, servers) =
            boot(cx, dir.path(), &a, json!({"definitionProvider": true}), "textDocument/definition", loc(&spaced, 2, 3, 2, 8));

        vcx.simulate_keystrokes("f12");
        wait_until_vcx(vcx, |vcx| active_path(&wb, vcx).is_some_and(|p| p.file_name().is_some_and(|n| n == "x y.rs")));
        assert_eq!(selection(&wb, vcx), ((2, 3), (2, 8)));
        finish(&servers, vcx);
    }
}
