//! LSP completion: the list model (Code-OSS filtering and order), what an editor does with it (requests, keys, accepting)
//! and the suggest widget.
use crate::colors::color;
use crate::editor_view::{EditorFont, EditorView, scrollbar_width};
use crate::icons::icon;
use crate::lsp::LanguageServersGlobal;
use crate::markdown;
use crate::references::Stamp;
use crate::scale::ui_scale;
use crate::settings::SuggestSettings;
use edoctsur_editor::{col_to_byte, fuzzy::fuzzy_score, word_at};
use edoctsur_lsp::client::{Pending, RpcError};
use edoctsur_lsp::edits::to_buffer_edits;
use edoctsur_lsp::uri::path_to_uri;
use edoctsur_text::{Position, Range, StandardTokenType};
use gpui::{
    AnyElement, App, Bounds, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels,
    StatefulInteractiveElement, Styled, StyledText, Task, TextRun, div, prelude::*, px,
};
use lsp_types::request::{Completion, ResolveCompletionItem};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionParams, CompletionResponse, CompletionTextEdit,
    CompletionTriggerKind, Documentation, MarkupKind, TextDocumentIdentifier, TextDocumentPositionParams, TextEdit,
};
use std::time::Duration;

// source: .cache/code-oss/src/vs/editor/contrib/suggest/browser/suggestWidget.ts (defaultSize)
const WIDTH: f32 = 430.0;
const ROWS: usize = 12;
// source: .cache/code-oss/src/vs/editor/contrib/suggest/browser/media/suggest.css
const BORDER: f32 = 1.0;
const RADIUS: f32 = 8.0;
const ROW_PAD_RIGHT: f32 = 10.0;
const ICON_SIZE: f32 = 16.0;
const ICON_GAP: f32 = 4.0;
const SIGNATURE_OPACITY: f32 = 0.6;
const DETAIL_SCALE: f32 = 0.85;
const DETAILS_FONT_SIZE: f32 = 13.0;

/// Why a request is made, as the server is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trigger {
    Invoked,
    Character(char),
    Incomplete,
}

/// One completion item with the work done on it for the text typed so far.
struct Entry {
    item: CompletionItem,
    /// What the typed text is matched against.
    filter: String,
    /// The columns on the request line that the item replaces, and with what.
    start: u32,
    end: u32,
    text: String,
    score: i32,
    /// UTF-16 offsets in filter of the characters the typed text matched.
    matches: Vec<u32>,
    resolved: bool,
}

/// The items of one reply, filtered by what has been typed since. Items are matched from the start of their own edit, so
/// one that replaces more than the word being typed sees all of that text.
pub(crate) struct SuggestModel {
    line: u32,
    word_start: u32,
    request_col: u32,
    incomplete: bool,
    entries: Vec<Entry>,
    /// Indices into entries of the items that match, best first.
    shown: Vec<usize>,
    focus: usize,
    scroll: usize,
    details: bool,
}

impl SuggestModel {
    fn new(items: Vec<CompletionItem>, incomplete: bool, line: u32, word_start: u32, request_col: u32) -> Self {
        let entries = items
            .into_iter()
            .map(|item| {
                let (range, text) = match &item.text_edit {
                    Some(CompletionTextEdit::Edit(e)) => (Some(e.range), e.new_text.clone()),
                    Some(CompletionTextEdit::InsertAndReplace(e)) => (Some(e.insert), e.new_text.clone()),
                    None => (None, item.insert_text.clone().unwrap_or_else(|| item.label.clone())),
                };
                let single_line = |r: &lsp_types::Range| r.start.line == line && r.end.line == line && r.start.character <= request_col && r.start.character <= r.end.character;
                let (start, end) = range.filter(single_line).map_or((word_start, request_col), |r| (r.start.character, r.end.character));
                let filter = item.filter_text.clone().unwrap_or_else(|| item.label.clone());
                Entry { item, filter, start, end, text, score: 0, matches: Vec::new(), resolved: false }
            })
            .collect();
        SuggestModel { line, word_start, request_col, incomplete, entries, shown: Vec::new(), focus: 0, scroll: 0, details: false }
    }

    /// Scores every item against the text typed since its start, drops those that do not match and orders the rest:
    /// best score first, then sortText (or the label), then the label. The focus goes back to the best item.
    fn refilter(&mut self, line: &str, cursor: u32) {
        let mut kept = Vec::new();
        for (i, e) in self.entries.iter_mut().enumerate() {
            let (a, z) = (col_to_byte(line, e.start), col_to_byte(line, cursor));
            if a > z {
                continue;
            }
            let typed = &line[a..z];
            e.matches.clear();
            e.score = 0;
            if !typed.is_empty() {
                // matchOnWordStartOnly is on by default, so the first match cannot be weak
                let Some((score, matches)) = fuzzy_score(typed, &e.filter, false) else { continue };
                // The highlights are drawn on the label: when the server filters on other text (clangd's " printf(…)"
                // filters on "printf"), match the label again for them, keeping the filter text's score.
                let matches = if e.filter == e.item.label { matches } else { fuzzy_score(typed, &e.item.label, true).map(|(_, m)| m).unwrap_or_default() };
                (e.score, e.matches) = (score, matches);
            }
            kept.push(i);
        }
        let entries = &self.entries;
        let key = |i: usize| entries[i].item.sort_text.as_deref().unwrap_or(&entries[i].item.label);
        kept.sort_by(|&a, &b| {
            entries[b].score.cmp(&entries[a].score).then_with(|| key(a).cmp(key(b))).then_with(|| entries[a].item.label.cmp(&entries[b].item.label))
        });
        self.shown = kept;
        (self.focus, self.scroll) = (0, 0);
    }

    fn move_focus(&mut self, to: usize) {
        self.focus = to;
        if to < self.scroll {
            self.scroll = to;
        } else if to >= self.scroll + ROWS {
            self.scroll = to + 1 - ROWS;
        }
    }

    fn focused(&self) -> Option<&Entry> {
        self.shown.get(self.focus).map(|&i| &self.entries[i])
    }
}

/// The codicon and the symbolIcon colour key for each kind of item.
fn kind_icon(kind: Option<CompletionItemKind>) -> (&'static str, &'static str) {
    use CompletionItemKind as K;
    match kind {
        Some(K::METHOD) => ("symbol-method", "method"),
        Some(K::FUNCTION) => ("symbol-function", "function"),
        Some(K::CONSTRUCTOR) => ("symbol-constructor", "constructor"),
        Some(K::FIELD) => ("symbol-field", "field"),
        Some(K::VARIABLE) => ("symbol-variable", "variable"),
        Some(K::CLASS) => ("symbol-class", "class"),
        Some(K::STRUCT) => ("symbol-struct", "struct"),
        Some(K::INTERFACE) => ("symbol-interface", "interface"),
        Some(K::MODULE) => ("symbol-module", "module"),
        Some(K::PROPERTY) => ("symbol-property", "property"),
        Some(K::EVENT) => ("symbol-event", "event"),
        Some(K::OPERATOR) => ("symbol-operator", "operator"),
        Some(K::UNIT) => ("symbol-unit", "unit"),
        Some(K::VALUE) => ("symbol-value", "enumerator"),
        Some(K::CONSTANT) => ("symbol-constant", "constant"),
        Some(K::ENUM) => ("symbol-enum", "enumerator"),
        Some(K::ENUM_MEMBER) => ("symbol-enum-member", "enumeratorMember"),
        Some(K::KEYWORD) => ("symbol-keyword", "keyword"),
        Some(K::SNIPPET) => ("symbol-snippet", "snippet"),
        Some(K::TEXT) => ("symbol-text", "text"),
        Some(K::COLOR) => ("symbol-color", "color"),
        Some(K::FILE) => ("symbol-file", "file"),
        Some(K::REFERENCE) => ("symbol-reference", "reference"),
        Some(K::FOLDER) => ("symbol-folder", "folder"),
        Some(K::TYPE_PARAMETER) => ("symbol-type-parameter", "typeParameter"),
        _ => ("symbol-property", "property"),
    }
}

/// A label cut into runs of (bytes, matched), from the UTF-16 offsets of the matched characters.
pub(crate) fn highlight_spans(label: &str, matches: &[u32]) -> Vec<(usize, bool)> {
    let mut spans: Vec<(usize, bool)> = Vec::new();
    let mut at = 0u32;
    for ch in label.chars() {
        let hit = matches.contains(&at);
        at += ch.len_utf16() as u32;
        match spans.last_mut() {
            Some((len, h)) if *h == hit => *len += ch.len_utf8(),
            _ => spans.push((ch.len_utf8(), hit)),
        }
    }
    spans
}

/// The documentation of an item as (text, is markdown).
fn documentation(item: &CompletionItem) -> Option<(String, bool)> {
    markup(item.documentation.as_ref()?)
}

/// Documentation as (text, is markdown); none when it is blank.
pub(crate) fn markup(doc: &Documentation) -> Option<(String, bool)> {
    let (text, markdown) = match doc {
        Documentation::String(s) => (s.clone(), false),
        Documentation::MarkupContent(m) => (m.value.clone(), m.kind == MarkupKind::Markdown),
    };
    (!text.trim().is_empty()).then_some((text, markdown))
}

#[derive(Default)]
pub(crate) struct SuggestState {
    model: Option<SuggestModel>,
    /// The delayed or running request; dropping it cancels it.
    request: Option<Task<()>>,
    resolve: Option<Task<()>>,
    /// Cached extension completion lists `(provider_handle, cache_id)` to release on close/replace.
    ext_releases: Vec<(u32, u32)>,
}

impl SuggestState {
    pub(crate) fn is_visible(&self) -> bool {
        self.model.is_some()
    }

    #[cfg(test)]
    pub(crate) fn labels(&self) -> Vec<String> {
        self.model
            .as_ref()
            .map(|m| m.shown.iter().map(|&i| m.entries[i].item.label.clone()).collect())
            .unwrap_or_default()
    }

    /// The (line, column) the list is anchored at.
    pub(crate) fn word_start(&self) -> Option<(u32, u32)> {
        self.model.as_ref().map(|m| (m.line, m.word_start))
    }

    /// The widget, below the start of the word being completed (above it when there is no room), with the details pane to its right.
    pub(crate) fn render(&self, anchor: Option<(f32, f32)>, editor: Bounds<Pixels>, font: &EditorFont, cx: &App) -> Option<AnyElement> {
        let (m, (x, y)) = (self.model.as_ref()?, anchor?);
        let scale = ui_scale(cx);
        let lh = font.line_height;
        let width = WIDTH * scale;
        let rows = m.shown.len().min(ROWS);
        let list_h = rows as f32 * lh + 2.0 * BORDER;
        let (bg, border, fg) = (color(cx, "editorSuggestWidget.background"), color(cx, "editorSuggestWidget.border"), color(cx, "editorSuggestWidget.foreground"));

        let docs = m.focused().filter(|_| m.details).and_then(|e| {
            let detail = e.item.detail.clone().filter(|d| !d.is_empty());
            let doc = documentation(&e.item);
            (detail.is_some() || doc.is_some()).then(|| {
                div()
                    .id("suggest-details")
                    .debug_selector(|| "suggest-details".into())
                    .w(px(width))
                    .max_h(px(list_h))
                    .overflow_y_scroll()
                    .bg(bg)
                    .text_color(fg)
                    .font_family("Segoe UI")
                    .text_size(px(DETAILS_FONT_SIZE * scale))
                    .border(px(BORDER))
                    .border_color(border)
                    .rounded(px(RADIUS * scale))
                    .flex()
                    .flex_col()
                    .when_some(detail, |d, t| d.child(div().opacity(0.7).pl(px(5.0 * scale)).py(px(4.0 * scale)).child(t)))
                    .when_some(doc, |d, (t, md)| {
                        let body = if md { markdown::render(&t, font, cx) } else { div().child(t).into_any_element() };
                        d.child(div().px(px(5.0 * scale)).py(px(4.0 * scale)).child(body))
                    })
            })
        });

        let editor_w = f32::from(editor.size.width) - scrollbar_width(scale);
        let editor_h = f32::from(editor.size.height);
        let total_w = if docs.is_some() { 2.0 * width } else { width };
        let left = x.min(editor_w - total_w).max(0.0);
        let top = if y + lh + list_h > editor_h && y >= list_h { y - list_h } else { y + lh };

        let sel_bg = color(cx, "editorSuggestWidget.selectedBackground");
        let sel_fg = color(cx, "editorSuggestWidget.selectedForeground");
        let sel_icon = color(cx, "editorSuggestWidget.selectedIconForeground");
        let outline = color(cx, "editorSuggestWidget.focusOutline");
        let (hi, focus_hi) = (color(cx, "editorSuggestWidget.highlightForeground"), color(cx, "editorSuggestWidget.focusHighlightForeground"));
        let list_rows: Vec<AnyElement> = (m.scroll..m.scroll + rows)
            .map(|i| {
                let focused = i == m.focus;
                let e = &m.entries[m.shown[i]];
                let (glyph, key) = kind_icon(e.item.kind);
                let icon_color = if focused { sel_icon } else { color(cx, &format!("symbolIcon.{key}Foreground")) };
                let (text_color, hi_color) = if focused { (sel_fg, focus_hi) } else { (fg, hi) };
                let runs: Vec<TextRun> = highlight_spans(&e.item.label, &e.matches)
                    .into_iter()
                    .map(|(len, hit)| {
                        let mut f = font.font.clone();
                        if hit {
                            f.weight = FontWeight::BOLD;
                        }
                        TextRun { len, font: f, color: if hit { hi_color } else { text_color }, background_color: None, underline: None, strikethrough: None }
                    })
                    .collect();
                let signature = e.item.label_details.as_ref().and_then(|d| d.detail.clone());
                let detail = e.item.detail.clone().filter(|d| focused && !m.details && !d.is_empty());
                div()
                    .id(("suggest-row", i))
                    .debug_selector(move || format!("suggest-row:{i}"))
                    .relative()
                    .w_full()
                    .h(px(lh))
                    .flex()
                    .items_center()
                    .pl(px(2.0 * scale))
                    .pr(px(ROW_PAD_RIGHT * scale))
                    .text_color(text_color)
                    .when(focused, |d| d.bg(sel_bg))
                    .child(div().flex_none().ml(px(2.0 * scale)).mr(px(ICON_GAP * scale)).child(icon(glyph, ICON_SIZE * scale, icon_color)))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(StyledText::new(e.item.label.clone()).with_runs(runs))
                            .when_some(signature, |d, t| d.child(div().opacity(SIGNATURE_OPACITY).child(t))),
                    )
                    .when_some(detail, |d, t| {
                        d.child(div().flex_none().max_w_1_2().overflow_hidden().whitespace_nowrap().ml(px(font.size)).opacity(0.7).text_size(px(font.size * DETAIL_SCALE)).child(t))
                    })
                    .when(focused, |d| d.child(div().absolute().top_0().left_0().size_full().border(px(1.0)).border_color(outline)))
                    .into_any_element()
            })
            .collect();

        Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .flex()
                .flex_row()
                .items_start()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .debug_selector(|| "suggest-widget".into())
                        .w(px(width))
                        .h(px(list_h))
                        .bg(bg)
                        .border(px(BORDER))
                        .border_color(border)
                        .rounded(px(RADIUS * scale))
                        .shadow_md()
                        .overflow_hidden()
                        .font_family(font.font.family.clone())
                        .text_size(px(font.size))
                        .flex()
                        .flex_col()
                        .children(list_rows),
                )
                .children(docs)
                .into_any_element(),
        )
    }
}

struct Begun {
    stamp: Stamp,
    at: Position,
    word_start: u32,
    lsp_reply: Option<Pending<Option<CompletionResponse>>>,
    ext_reply: Option<Task<Vec<crate::exthost::languages::ExtCompletionList>>>,
}

impl EditorView {
    #[cfg(test)]
    pub(crate) fn suggest_labels(&self) -> Vec<String> {
        self.suggest.labels()
    }

    fn suggest_settings(cx: &App) -> SuggestSettings {
        cx.try_global::<SuggestSettings>().copied().unwrap_or_default()
    }

    /// Asks the server and extension providers for completions at the cursor, after delay when there is one; a newer request replaces this one.
    pub(crate) fn suggest_request(&mut self, trigger: Trigger, delay: Option<Duration>, cx: &mut Context<Self>) {
        self.suggest.request = Some(cx.spawn(async move |this, cx| {
            if let Some(d) = delay {
                cx.background_executor().timer(d).await;
            }
            let Ok(Some(Begun { stamp, at, word_start, lsp_reply, ext_reply })) = this.update(cx, |v, cx| v.begin_completion(trigger, cx)) else { return };
            let lsp_res = match lsp_reply {
                Some(p) => Some(p.await),
                None => None,
            };
            let ext_res = match ext_reply {
                Some(t) => t.await,
                None => Vec::new(),
            };
            let _ = this.update(cx, |v, cx| v.finish_completion(stamp, at, word_start, lsp_res, ext_res, cx));
        }));
    }

    fn begin_completion(&mut self, trigger: Trigger, cx: &mut Context<Self>) -> Option<Begun> {
        let sel = self.state.primary();
        let at = sel.head;
        if !sel.is_empty() {
            return None;
        }
        let line = self.state.buffer.line(at.line);
        let word_start = word_at(&line, at.column, &self.state.options.word_separators).map_or(at.column, |(a, _)| a.min(at.column));
        let (trigger_kind, trigger_character) = match trigger {
            Trigger::Invoked => (CompletionTriggerKind::INVOKED, None),
            Trigger::Character(c) => (CompletionTriggerKind::TRIGGER_CHARACTER, Some(c.to_string())),
            Trigger::Incomplete => (CompletionTriggerKind::TRIGGER_FOR_INCOMPLETE_COMPLETIONS, None),
        };
        let ctx = CompletionContext { trigger_kind, trigger_character };
        let mut stamp = Stamp { doc: None, lsp_version: None, buf_version: self.state.buffer.version() };

        let lsp_reply = (|| {
            let (doc, path, lsp) = (self.lsp_doc()?, self.path.as_deref()?, cx.try_global::<LanguageServersGlobal>()?.0.clone());
            lsp.update(cx, |s, _| s.flush(doc));
            let (client, caps, lsp_version) = lsp.read(cx).server_for(doc)?;
            caps.completion_provider.as_ref()?;
            stamp.doc = Some(doc);
            stamp.lsp_version = Some(lsp_version);
            Some(client.request::<Completion>(CompletionParams {
                text_document_position: TextDocumentPositionParams {
                    text_document: TextDocumentIdentifier { uri: path_to_uri(path) },
                    position: lsp_types::Position { line: at.line, character: at.column },
                },
                work_done_progress_params: Default::default(),
                partial_result_params: Default::default(),
                context: Some(ctx.clone()),
            }))
        })();

        let ext_reply = crate::exthost::languages::has_completion_providers(self.ext_doc(), cx)
            .then(|| crate::exthost::languages::completion(self.ext_doc(), at, &ctx, cx));

        if lsp_reply.is_none() && ext_reply.is_none() {
            return None;
        }

        Some(Begun { stamp, at, word_start, lsp_reply, ext_reply })
    }

    fn release_ext_completions(&mut self, cx: &App) {
        for (handle, id) in self.suggest.ext_releases.drain(..) {
            crate::exthost::languages::release_completion(handle, id, cx);
        }
    }

    /// Shows the list for a reply, unless the text or the cursor has moved since the request.
    fn finish_completion(
        &mut self,
        stamp: Stamp,
        at: Position,
        word_start: u32,
        lsp_reply: Option<Result<Option<CompletionResponse>, RpcError>>,
        ext_lists: Vec<crate::exthost::languages::ExtCompletionList>,
        cx: &mut Context<Self>,
    ) {
        if !self.is_current(stamp, cx) || self.state.primary().head != at {
            for list in ext_lists {
                if let Some(id) = list.cache_id {
                    crate::exthost::languages::release_completion(list.handle, id, cx);
                }
            }
            return;
        }
        // no provider answered: leave what is showing
        if ext_lists.is_empty() && !matches!(lsp_reply, Some(Ok(Some(_)))) {
            return;
        }
        let mut items = Vec::new();
        let mut incomplete = false;
        if let Some(Ok(Some(reply))) = lsp_reply {
            match reply {
                CompletionResponse::Array(arr) => items.extend(arr),
                CompletionResponse::List(list) => {
                    items.extend(list.items);
                    incomplete |= list.is_incomplete;
                }
            }
        }
        self.release_ext_completions(cx);
        for list in ext_lists {
            if let Some(id) = list.cache_id {
                self.suggest.ext_releases.push((list.handle, id));
            }
            incomplete |= list.is_incomplete;
            items.extend(list.items);
        }
        let mut model = SuggestModel::new(items, incomplete, at.line, word_start, at.column);
        model.details = self.suggest.model.as_ref().is_some_and(|m| m.details);
        model.refilter(&self.state.buffer.line(at.line), at.column);
        self.suggest.model = (!model.shown.is_empty()).then_some(model);
        self.resolve_focused(cx);
        cx.notify();
    }

    /// Asks the server or extension provider for the documentation and detail of the focused item; the others are left alone.
    fn resolve_focused(&mut self, cx: &mut Context<Self>) {
        self.suggest.resolve = None;
        let Some(m) = &self.suggest.model else { return };
        let Some(&idx) = m.shown.get(m.focus) else { return };
        if m.entries[idx].resolved {
            return;
        }
        if let Some((handle, cache_id, supports_resolve)) = crate::exthost::convert::ext_completion_meta(&m.entries[idx].item) {
            if !supports_resolve {
                return;
            }
            let Some(cache_id) = cache_id else { return };
            let stamp = Stamp { doc: None, lsp_version: None, buf_version: self.state.buffer.version() };
            let task = crate::exthost::languages::resolve_completion(handle, cache_id, cx);
            self.suggest.resolve = Some(cx.spawn(async move |this, cx| {
                let reply = task.await;
                let _ = this.update(cx, |v, cx| {
                    if let Some(item) = reply
                        && v.is_current(stamp, cx)
                        && let Some(e) = v.suggest.model.as_mut().and_then(|m| m.entries.get_mut(idx))
                    {
                        if item.documentation.is_some() {
                            e.item.documentation = item.documentation;
                        }
                        if item.detail.is_some() {
                            e.item.detail = item.detail;
                        }
                        if item.additional_text_edits.is_some() {
                            e.item.additional_text_edits = item.additional_text_edits;
                        }
                        if item.command.is_some() {
                            e.item.command = item.command;
                        }
                        e.resolved = true;
                        cx.notify();
                    }
                });
            }));
            return;
        }
        let (Some(doc), Some(lsp)) = (self.lsp_doc(), cx.try_global::<LanguageServersGlobal>()) else { return };
        let Some((client, caps, lsp_version)) = lsp.0.read(cx).server_for(doc) else { return };
        if !caps.completion_provider.is_some_and(|c| c.resolve_provider == Some(true)) {
            return;
        }
        let stamp = Stamp { doc: Some(doc), lsp_version: Some(lsp_version), buf_version: self.state.buffer.version() };
        let pending = client.request::<ResolveCompletionItem>(m.entries[idx].item.clone());
        self.suggest.resolve = Some(cx.spawn(async move |this, cx| {
            let reply = pending.await;
            let _ = this.update(cx, |v, cx| {
                if let Ok(item) = reply
                    && v.is_current(stamp, cx)
                    && let Some(e) = v.suggest.model.as_mut().and_then(|m| m.entries.get_mut(idx))
                    && e.item.label == item.label
                {
                    e.item.documentation = item.documentation;
                    e.item.detail = item.detail;
                    e.resolved = true;
                    cx.notify();
                }
            });
        }));
    }

    pub(crate) fn suggest_close(&mut self, cx: &mut Context<Self>) {
        self.release_ext_completions(cx);
        if self.suggest.model.is_some() || self.suggest.request.is_some() {
            self.suggest = SuggestState::default();
            cx.notify();
        }
    }

    /// Text was typed: a trigger character asks at once; a word character asks after the quick suggestions delay, where
    /// quick suggestions are on, or again when the list so far is incomplete; anything else cancels a pending ask.
    pub(crate) fn suggest_typed(&mut self, typed: &str, cx: &mut Context<Self>) {
        let mut chars = typed.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else { return };
        let (settings, head) = (Self::suggest_settings(cx), self.state.primary().head);
        let lsp_trigger = match (self.lsp_doc(), cx.try_global::<LanguageServersGlobal>()) {
            (Some(doc), Some(lsp)) => lsp
                .0
                .read(cx)
                .server_for(doc)
                .and_then(|(_, caps, _)| caps.completion_provider?.trigger_characters)
                .is_some_and(|t| t.iter().any(|s| s.chars().eq([c]))),
            _ => false,
        };
        let ext_trigger = crate::exthost::languages::completion_trigger_characters(self.ext_doc(), cx)
            .iter()
            .any(|s| s.chars().eq([c]));
        if lsp_trigger || ext_trigger {
            return self.suggest_request(Trigger::Character(c), None, cx);
        }
        if c.is_whitespace() || self.state.options.word_separators.contains(c) {
            self.suggest.request = None;
            return;
        }
        let delay = Some(Duration::from_millis(settings.quick_delay_ms));
        if let Some(m) = &self.suggest.model {
            if m.incomplete {
                self.suggest_request(Trigger::Incomplete, delay, cx);
            }
            return;
        }
        let allowed = match self.token_kind_at(Position { line: head.line, column: head.column.saturating_sub(1) }) {
            StandardTokenType::Comment => settings.quick_comments,
            StandardTokenType::String => settings.quick_strings,
            _ => settings.quick_other,
        };
        if allowed {
            self.suggest_request(Trigger::Invoked, delay, cx);
        }
    }

    /// The text or the cursors changed: refilter the open list, or close it once the cursor has left the word.
    pub(crate) fn suggest_sync(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.suggest.model.as_mut() else { return };
        let sel = self.state.primary();
        let line = self.state.buffer.line(m.line);
        let typed = (sel.head.line == m.line && sel.head.column >= m.word_start && sel.is_empty())
            .then(|| &line[col_to_byte(&line, m.word_start)..col_to_byte(&line, sel.head.column)]);
        let in_word = typed.is_some_and(|t| !t.chars().any(|c| c.is_whitespace() || self.state.options.word_separators.contains(c)));
        if in_word {
            m.refilter(&line, sel.head.column);
        }
        if in_word && !m.shown.is_empty() {
            self.resolve_focused(cx);
        } else {
            self.suggest_close(cx);
        }
    }

    /// Keys while the list is open; false for the keys that are not the list's.
    pub(crate) fn suggest_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(m) = self.suggest.model.as_mut() else {
            if key == "escape" {
                self.suggest.request = None; // an ask still waiting must not open the list after Escape
            }
            return false;
        };
        let n = m.shown.len();
        match key {
            "escape" => return self.close_and_consume(cx),
            "up" => m.move_focus((m.focus + n - 1) % n),
            "down" => m.move_focus((m.focus + 1) % n),
            "pageup" => m.move_focus(m.focus.saturating_sub(ROWS - 1)),
            "pagedown" => m.move_focus((m.focus + ROWS - 1).min(n - 1)),
            "ctrl-space" => m.details = !m.details,
            "tab" => return self.accept_and_consume(cx),
            "enter" if Self::suggest_settings(cx).accept_on_enter => return self.accept_and_consume(cx),
            _ => return false,
        }
        self.resolve_focused(cx);
        cx.notify();
        true
    }

    fn close_and_consume(&mut self, cx: &mut Context<Self>) -> bool {
        self.suggest_close(cx);
        true
    }

    fn accept_and_consume(&mut self, cx: &mut Context<Self>) -> bool {
        self.accept_suggestion(cx);
        true
    }

    /// Inserts the focused item at every cursor that has the same text before it as the primary cursor, together with the
    /// item's additional edits, as one undo step.
    fn accept_suggestion(&mut self, cx: &mut Context<Self>) {
        let releases = std::mem::take(&mut self.suggest.ext_releases);
        let command = self.insert_suggestion(cx);
        // deferred: a command can't reach the window while a key press is updating it. It goes out before the
        // release, which drops the arguments the host cached for it.
        cx.defer(move |cx| {
            if let Some(cmd) = command
                && let Some(eh) = cx.try_global::<crate::exthost::ExtHostGlobal>().map(|g| g.0.clone())
            {
                crate::exthost::ExtHostService::execute_command(&eh, cmd.command, cmd.arguments.unwrap_or_default(), cx);
            }
            for (handle, id) in releases {
                crate::exthost::languages::release_completion(handle, id, cx);
            }
        });
    }

    /// The edit half of accepting; returns the command the item asks to run afterwards.
    fn insert_suggestion(&mut self, cx: &mut Context<Self>) -> Option<lsp_types::Command> {
        let m = self.suggest.model.take()?;
        self.suggest = SuggestState::default();
        let e = m.focused()?;
        let post_cmd = e.item.command.clone();
        let head = self.state.primary().head;
        // the item's range was made for the text at the request: it follows what was typed since
        let end = if e.end >= m.request_col { (e.end + head.column).saturating_sub(m.request_col) } else { e.end };
        let (before, after) = (head.column.saturating_sub(e.start), end.saturating_sub(head.column));
        let buffer = &self.state.buffer;
        let prefix = buffer.text_in(Range { start: Position { line: head.line, column: head.column - before }, end: head });
        let at = |line: u32, column: u32| lsp_types::Position { line, character: column };
        let mut edits: Vec<TextEdit> = Vec::new();
        for s in self.state.selections() {
            let h = s.head;
            let from = Position { line: h.line, column: h.column.saturating_sub(before) };
            if s.is_empty() && h.column >= before && buffer.text_in(Range { start: from, end: h }) == prefix {
                let to = (h.column + after).min(buffer.line_len(h.line));
                edits.push(TextEdit { range: lsp_types::Range { start: at(h.line, from.column), end: at(h.line, to) }, new_text: e.text.clone() });
            }
        }
        edits.extend(e.item.additional_text_edits.clone().unwrap_or_default());
        match to_buffer_edits(buffer, &edits) {
            Ok(edits) => {
                self.apply_server_edits(&edits, false, cx);
                post_cmd
            }
            Err(err) => {
                if let (Some(doc), Some(lsp)) = (self.lsp_doc(), cx.try_global::<LanguageServersGlobal>()) {
                    let lsp = lsp.0.clone();
                    if let Some(id) = lsp.read(cx).server_id_for(doc) {
                        lsp.update(cx, |s, cx| s.log_output(id, format!("completion edits rejected: {err}"), cx));
                    }
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::editor_view::EditorView;
    use crate::lsp::test_support::{count_method, read_log, wait_until_vcx, with_syntax, write_script};
    use crate::lsp::{LanguageServers, LanguageServersGlobal};
    use edoctsur_editor::{Command, EditorState, Selection};
    use edoctsur_text::Position;
    use gpui::{AppContext, Entity, EntityInputHandler, TestAppContext, VisualContext, VisualTestContext};
    use serde_json::{Value, json};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// An editor on the given text (a.rs) with its server ready; steps is what the fake server does after didOpen.
    fn boot<'a>(
        cx: &'a mut TestAppContext,
        dir: &Path,
        text: &str,
        caps: Value,
        steps: Vec<Value>,
    ) -> (Entity<EditorView>, &'a mut VisualTestContext, PathBuf, Entity<LanguageServers>) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let file = dir.join("a.rs");
        std::fs::write(&file, text).unwrap();
        let mut script = vec![
            json!({"expect": "initialize"}),
            json!({"reply": {"capabilities": caps}}),
            json!({"expect": "initialized"}),
            json!({"expect": "textDocument/didOpen"}),
        ];
        script.extend(steps);
        script.extend([json!({"expect": "shutdown"}), json!({"reply": null}), json!({"expect": "exit"}), json!({"exit": 0})]);
        let (cmd, log) = write_script(dir, "complete.json", Value::Array(script));
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));
        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file), cx));
        vcx.focus(&view);
        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some()) && count_method(&log, "textDocument/didOpen") == 1
        });
        (view, vcx, log, servers)
    }

    fn pos(line: u32, column: u32) -> Position {
        Position { line, column }
    }

    fn type_text(view: &Entity<EditorView>, vcx: &mut VisualTestContext, text: &str) {
        view.update_in(vcx, |v, window, cx| v.replace_text_in_range(None, text, window, cx));
    }

    fn cursor(view: &Entity<EditorView>, vcx: &mut VisualTestContext, at: Position) {
        view.update(vcx, |v, cx| v.reveal_position(at, cx));
    }

    fn text(view: &Entity<EditorView>, vcx: &mut VisualTestContext) -> String {
        view.read_with(vcx, |v, _| v.full_text())
    }

    fn open(vcx: &mut VisualTestContext) -> bool {
        vcx.debug_bounds("suggest-widget").is_some()
    }

    fn rows(vcx: &mut VisualTestContext) -> usize {
        const NAMES: [&str; 12] = [
            "suggest-row:0", "suggest-row:1", "suggest-row:2", "suggest-row:3", "suggest-row:4", "suggest-row:5",
            "suggest-row:6", "suggest-row:7", "suggest-row:8", "suggest-row:9", "suggest-row:10", "suggest-row:11",
        ];
        NAMES.iter().filter(|n| vcx.debug_bounds(n).is_some()).count()
    }

    fn requests(log: &Path) -> Vec<Value> {
        read_log(log).into_iter().filter(|m| m["method"] == "textDocument/completion").collect()
    }

    fn items(labels: &[&str]) -> Value {
        Value::Array(labels.iter().map(|l| json!({"label": l, "kind": 3})).collect())
    }

    /// Lets the clock and the fake server run, so that a request that should not have been sent has shown up.
    fn settle(vcx: &mut VisualTestContext) {
        vcx.background_executor.advance_clock(Duration::from_millis(50));
        vcx.run_until_parked();
        std::thread::sleep(Duration::from_millis(100));
        vcx.run_until_parked();
    }

    fn finish(servers: &Entity<LanguageServers>, vcx: &mut VisualTestContext) {
        futures::executor::block_on(servers.update(vcx, |s, _| s.shutdown()));
    }

    #[gpui::test]
    fn typing_a_word_char_requests_after_10ms_and_trigger_characters_request_at_once(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, vcx, log, servers) = boot(
            cx,
            dir.path(),
            "fn main() {\n    \n}\n",
            json!({"completionProvider": {"triggerCharacters": ["."]}}),
            vec![
                json!({"expect": "textDocument/completion"}),
                json!({"reply": items(&["alpha", "able"])}),
                json!({"expect": "textDocument/completion"}),
                json!({"reply": items(&[])}),
            ],
        );
        cursor(&view, vcx, pos(1, 4));
        type_text(&view, vcx, "a");
        vcx.run_until_parked();
        vcx.background_executor.advance_clock(Duration::from_millis(9));
        vcx.run_until_parked();
        std::thread::sleep(Duration::from_millis(100));
        assert!(requests(&log).is_empty(), "nothing is asked before the 10 ms are up");
        vcx.background_executor.advance_clock(Duration::from_millis(1));
        wait_until_vcx(vcx, |_| requests(&log).len() == 1);
        let first = requests(&log).remove(0);
        assert_eq!(first["params"]["position"], json!({"line": 1, "character": 5}));
        assert_eq!(first["params"]["context"]["triggerKind"], 1);

        wait_until_vcx(vcx, open);
        assert_eq!(rows(vcx), 2);
        let widget = vcx.debug_bounds("suggest-widget").unwrap();
        assert_eq!(f32::from(widget.size.width), 430.0);
        let row = vcx.debug_bounds("suggest-row:0").unwrap();
        assert_eq!(f32::from(row.size.height), view.read_with(vcx, |v, _| v.font_line_height()));

        // the clock is not advanced: a trigger character does not wait
        type_text(&view, vcx, ".");
        wait_until_vcx(vcx, |_| requests(&log).len() == 2);
        let second = requests(&log).remove(1);
        assert_eq!(second["params"]["context"], json!({"triggerKind": 2, "triggerCharacter": "."}));
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn no_quick_suggestions_inside_strings_or_comments(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let src = "fn main() {\n    let s = \"ab\"; // cd\n    \n}\n";
        let (view, vcx, log, servers) = boot(
            cx,
            dir.path(),
            src,
            json!({"completionProvider": {}}),
            vec![json!({"expect": "textDocument/completion"}), json!({"reply": items(&[])})],
        );
        let line = src.lines().nth(1).unwrap();
        let in_string = line.find("ab").unwrap() as u32 + 1;
        cursor(&view, vcx, pos(1, in_string));
        type_text(&view, vcx, "x");
        settle(vcx);
        cursor(&view, vcx, pos(1, line.len() as u32 + 1));
        type_text(&view, vcx, "x");
        settle(vcx);
        assert!(requests(&log).is_empty(), "neither a string nor a comment opens the list on its own");

        cursor(&view, vcx, pos(2, 4));
        type_text(&view, vcx, "x");
        settle(vcx);
        wait_until_vcx(vcx, |_| !requests(&log).is_empty());
        let all = requests(&log);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0]["params"]["position"], json!({"line": 2, "character": 5}));
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn typing_refilters_locally_and_an_incomplete_list_is_re_requested(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, vcx, log, servers) = boot(
            cx,
            dir.path(),
            "fn main() {\n    \n}\n",
            json!({"completionProvider": {}}),
            vec![
                json!({"expect": "textDocument/completion"}),
                json!({"reply": items(&["alpha", "alpine", "also", "beta"])}),
                json!({"expect": "textDocument/completion"}),
                json!({"reply": {"isIncomplete": true, "items": items(&["alpha", "alphabet"])}}),
                json!({"expect": "textDocument/completion"}),
                json!({"reply": items(&["alpha"])}),
            ],
        );
        cursor(&view, vcx, pos(1, 4));
        type_text(&view, vcx, "a");
        settle(vcx);
        wait_until_vcx(vcx, open);
        assert_eq!(rows(vcx), 3, "alpha, alpine and also start with a; beta does not");
        type_text(&view, vcx, "l");
        settle(vcx);
        assert_eq!(rows(vcx), 3);
        type_text(&view, vcx, "p");
        settle(vcx);
        assert_eq!((rows(vcx), requests(&log).len()), (2, 1), "a complete list is filtered without asking again");

        vcx.simulate_keystrokes("escape");
        assert!(!open(vcx));
        type_text(&view, vcx, "h");
        settle(vcx);
        wait_until_vcx(vcx, |vcx| requests(&log).len() == 2 && open(vcx));
        assert_eq!(rows(vcx), 2);
        type_text(&view, vcx, "a");
        settle(vcx);
        wait_until_vcx(vcx, |vcx| requests(&log).len() == 3 && rows(vcx) == 1);
        assert_eq!(requests(&log)[2]["params"]["context"]["triggerKind"], 3, "TriggerForIncompleteCompletions");
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn enter_and_tab_accept_text_edit_and_additional_text_edits_as_one_undo_step(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let item = json!([{
            "label": "foo", "kind": 3,
            "textEdit": {"range": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 6}}, "newText": "foo()"},
            "additionalTextEdits": [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "use b::foo;\n"}]
        }]);
        let (view, vcx, log, servers) = boot(
            cx,
            dir.path(),
            "use a;\nfn main() {\n    f\n}\n",
            json!({"completionProvider": {}}),
            vec![
                json!({"expect": "textDocument/completion"}),
                json!({"reply": item}),
                json!({"expect": "textDocument/completion"}),
                json!({"reply": item}),
            ],
        );
        let before = "use a;\nfn main() {\n    fo\n}\n";
        let after = "use b::foo;\nuse a;\nfn main() {\n    foo()\n}\n";
        cursor(&view, vcx, pos(2, 5));
        type_text(&view, vcx, "o");
        settle(vcx);
        wait_until_vcx(vcx, open);
        vcx.simulate_keystrokes("enter");
        assert_eq!(text(&view, vcx), after);
        assert_eq!(view.read_with(vcx, |v, _| v.state.primary().head), pos(3, 9));
        assert!(!open(vcx));
        view.update(vcx, |v, cx| v.run(Command::Undo, cx));
        assert_eq!(text(&view, vcx), before, "one undo reverts the edit and the additional edit together");

        vcx.simulate_keystrokes("ctrl-space");
        wait_until_vcx(vcx, |vcx| requests(&log).len() == 2 && open(vcx));
        assert_eq!(requests(&log)[1]["params"]["context"]["triggerKind"], 1, "ctrl+space is Invoked");
        vcx.simulate_keystrokes("tab");
        assert_eq!(text(&view, vcx), after);
        view.update(vcx, |v, cx| v.run(Command::Undo, cx));
        assert_eq!(text(&view, vcx), before);
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn accept_applies_at_every_cursor_with_the_same_prefix(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, vcx, _log, servers) = boot(
            cx,
            dir.path(),
            "f\nf\ng\n",
            json!({"completionProvider": {}}),
            vec![json!({"expect": "textDocument/completion"}), json!({"reply": items(&["foo"])})],
        );
        view.update(vcx, |v, _| {
            v.state.exec(Command::SetCursors(vec![
                Selection::caret(pos(0, 1)),
                Selection::caret(pos(1, 1)),
                Selection::caret(pos(2, 1)),
            ]));
        });
        type_text(&view, vcx, "o");
        settle(vcx);
        wait_until_vcx(vcx, open);
        assert_eq!(text(&view, vcx), "fo\nfo\ngo\n");
        vcx.simulate_keystrokes("enter");
        assert_eq!(text(&view, vcx), "foo\nfoo\ngo\n", "the cursor on go has another prefix and is left alone");
        let heads = view.read_with(vcx, |v, _| v.state.selections().iter().map(|s| s.head).collect::<Vec<_>>());
        assert_eq!(heads, [pos(0, 3), pos(1, 3), pos(2, 2)]);
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn escape_closes_and_a_reply_for_an_older_version_is_dropped(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, vcx, log, servers) = boot(
            cx,
            dir.path(),
            "fn main() {\n    \n}\n",
            json!({"completionProvider": {}}),
            vec![
                json!({"expect": "textDocument/completion"}),
                json!({"reply": items(&["alpha"])}),
                json!({"expect": "textDocument/completion"}),
                // answered only once the server has seen the newer text
                json!({"expect": "textDocument/didChange"}),
                json!({"reply": items(&["alpha"])}),
            ],
        );
        cursor(&view, vcx, pos(1, 4));
        type_text(&view, vcx, "a");
        settle(vcx);
        wait_until_vcx(vcx, open);
        vcx.simulate_keystrokes("escape");
        assert!(!open(vcx));
        assert_eq!(view.read_with(vcx, |v, _| v.state.selections().len()), 1);

        type_text(&view, vcx, "l");
        settle(vcx);
        wait_until_vcx(vcx, |_| requests(&log).len() == 2);
        // the text changes while the request is out, and the server is told
        let edit = edoctsur_text::Edit { range: edoctsur_text::Range { start: pos(0, 0), end: pos(0, 0) }, text: "/".into() };
        view.update(vcx, |v, cx| v.apply_server_edits(&[edit], false, cx));
        assert_eq!(view.read_with(vcx, |v, _| v.state.primary().head), pos(1, 6), "the cursor has not moved, only the text has changed");
        let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
        servers.update(vcx, |s, _| s.flush(doc));
        for _ in 0..40 {
            vcx.run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!open(vcx), "the reply was for the text before the edit");
        finish(&servers, vcx);
    }

    #[gpui::test]
    fn ctrl_space_shows_the_resolved_documentation_of_the_focused_item(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let resolved = json!({"label": "alpha", "kind": 3, "detail": "fn alpha()", "documentation": {"kind": "markdown", "value": "**Docs** for alpha"}});
        let (view, vcx, log, servers) = boot(
            cx,
            dir.path(),
            "fn main() {\n    \n}\n",
            json!({"completionProvider": {"resolveProvider": true}}),
            vec![
                json!({"expect": "textDocument/completion"}),
                json!({"reply": items(&["apple", "alpha"])}),
                json!({"expect": "completionItem/resolve"}),
                json!({"reply": resolved}),
            ],
        );
        cursor(&view, vcx, pos(1, 4));
        type_text(&view, vcx, "a");
        settle(vcx);
        wait_until_vcx(vcx, open);
        wait_until_vcx(vcx, |_| count_method(&log, "completionItem/resolve") == 1);
        let resolves = |log: &Path| read_log(log).into_iter().filter(|m| m["method"] == "completionItem/resolve").collect::<Vec<_>>();
        assert_eq!(resolves(&log)[0]["params"]["label"], "alpha", "only the focused item is resolved");
        assert!(vcx.debug_bounds("suggest-details").is_none());

        vcx.simulate_keystrokes("ctrl-space");
        wait_until_vcx(vcx, |vcx| vcx.debug_bounds("suggest-details").is_some());
        let (list, details) = (vcx.debug_bounds("suggest-widget").unwrap(), vcx.debug_bounds("suggest-details").unwrap());
        assert_eq!(f32::from(details.size.width), 430.0);
        assert_eq!(details.origin.x, list.origin.x + list.size.width, "the details pane sits to the right of the list");
        vcx.simulate_keystrokes("ctrl-space");
        wait_until_vcx(vcx, |vcx| vcx.debug_bounds("suggest-details").is_none());

        vcx.simulate_keystrokes("down");
        wait_until_vcx(vcx, |_| resolves(&log).len() == 2);
        assert_eq!(resolves(&log)[1]["params"]["label"], "apple");
        finish(&servers, vcx);
    }

    fn item(label: &str, sort_text: Option<&str>) -> lsp_types::CompletionItem {
        lsp_types::CompletionItem { label: label.into(), sort_text: sort_text.map(Into::into), ..Default::default() }
    }

    fn order(model: &super::SuggestModel) -> Vec<&str> {
        model.shown.iter().map(|&i| model.entries[i].item.label.as_str()).collect()
    }

    #[test]
    fn the_list_is_ordered_by_score_then_sort_text_then_label() {
        let items = || vec![item("zeta", Some("0")), item("beta", None), item("also", Some("alpha")), item("alpha", None)];
        let mut m = super::SuggestModel::new(items(), false, 0, 0, 0);
        m.refilter("", 0);
        assert_eq!(order(&m), ["zeta", "alpha", "also", "beta"], "no score yet: sortText, else the label, then the label");

        let mut m = super::SuggestModel::new(vec![item("axb", Some("0")), item("ab", Some("1")), item("xb", None)], false, 0, 0, 2);
        m.refilter("ab", 2);
        assert_eq!(order(&m), ["ab", "axb"], "the better match first whatever its sortText; xb does not match");
        assert_eq!(m.entries[m.shown[0]].matches, [0, 1]);
    }

    #[test]
    fn matched_characters_are_cut_out_of_the_label_by_utf16_offset() {
        // the snowman is one UTF-16 unit and three bytes
        assert_eq!(super::highlight_spans("a\u{2603}bc", &[0, 2]), [(1, true), (3, false), (1, true), (1, false)]);
        assert_eq!(super::highlight_spans("abc", &[]), [(3, false)]);
    }

    #[test]
    fn highlights_come_from_the_label_when_the_filter_text_differs() {
        let item = lsp_types::CompletionItem { label: " printf(const char *, ...)".into(), filter_text: Some("printf".into()), ..Default::default() };
        let mut m = super::SuggestModel::new(vec![item], false, 0, 0, 0);
        m.refilter("pri", 3);
        assert_eq!(m.entries[0].matches, [1, 2, 3]);
    }
}
