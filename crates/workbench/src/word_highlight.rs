//! Occurrence highlighting of the word at the cursor, as Code-OSS `editor/contrib/wordHighlighter`.
//! Extension providers are asked first, then the language server, then a textual search.
//! `"multiFile"` reaches the other visible editors in Code-OSS; there is one editor group here, so none exist.
use std::time::Duration;

use edoctsur_editor::{Command, Selection, col_len, word_at};
use edoctsur_lsp::client::Pending;
use edoctsur_text::{Buffer, Position, Range};
use gpui::{Context, Task};
use lsp_types::request::DocumentHighlightRequest;
use lsp_types::{DocumentHighlight, DocumentHighlightKind, DocumentHighlightParams, OneOf};

use crate::editor_view::{EditorView, Reveal};
use crate::exthost::languages as ext_languages;
use crate::lsp::LanguageServersGlobal;
use crate::settings::HighlightSettings;

// wordHighlighter.ts `runDelayer`
const DEBOUNCE_MS: u64 = 50;
// `restoreViewState`, which the trigger command runs
const TRIGGER_DELAY_MS: u64 = 250;
// wordHelper.ts `USUAL_WORD_SEPARATORS`
const SEPARATORS: &str = "`~!@#$%^&*()-=+[{]}\\|;:'\",.<>/?";
// textModel.ts `LIMIT_FIND_COUNT`
const LIMIT: usize = 999;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HighlightKind {
    Text,
    Read,
    Write,
}

impl HighlightKind {
    /// The middle of the theme keys: `editor.wordHighlight{}Background`.
    pub(crate) fn theme_part(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Read => "",
            Self::Write => "Strong",
        }
    }
}

#[derive(Default)]
pub(crate) struct WordHighlights {
    /// In document order.
    pub(crate) items: Vec<(Range, HighlightKind)>,
    /// The request in flight; dropping it cancels it.
    task: Option<Task<()>>,
    /// The buffer version and cursor the highlights answer.
    seen: Option<(u64, Selection)>,
    focused: bool,
}

/// Whole-word, case-sensitive matches of `word` (`textualHighlightProvider.ts`).
fn textual(buffer: &Buffer, word: &str) -> Vec<(Range, HighlightKind)> {
    let boundary = |c: Option<char>| c.is_none_or(|c| c == ' ' || c == '\t' || SEPARATORS.contains(c));
    let mut out = Vec::new();
    for line in 0..buffer.line_count() {
        let text = buffer.line(line);
        for (byte, found) in text.match_indices(word) {
            if boundary(text[..byte].chars().next_back()) && boundary(text[byte + found.len()..].chars().next()) {
                let start = col_len(&text[..byte]);
                let range = Range { start: Position { line, column: start }, end: Position { line, column: start + col_len(found) } };
                out.push((range, HighlightKind::Text));
                if out.len() == LIMIT {
                    return out;
                }
            }
        }
    }
    out
}

fn from_lsp(h: DocumentHighlight) -> (Range, HighlightKind) {
    let at = |p: lsp_types::Position| Position { line: p.line, column: p.character };
    let kind = match h.kind {
        Some(DocumentHighlightKind::WRITE) => HighlightKind::Write,
        Some(DocumentHighlightKind::READ) => HighlightKind::Read,
        _ => HighlightKind::Text,
    };
    (Range { start: at(h.range.start), end: at(h.range.end) }, kind)
}

fn contains(range: &Range, p: Position) -> bool {
    range.start <= p && p <= range.end
}

impl EditorView {
    fn highlight_key(&self) -> (u64, Selection) {
        (self.state.buffer.version(), self.state.primary())
    }

    /// Called on every render: a moved cursor asks again, an edit or a lost focus clears.
    pub(crate) fn word_highlight_sync(&mut self, focused: bool, cx: &mut Context<Self>) {
        let regained = focused && !self.highlights.focused;
        self.highlights.focused = focused;
        if !focused {
            self.word_highlight_stop();
            return;
        }
        let key = self.highlight_key();
        let seen = self.highlights.seen.replace(key);
        if !regained && seen == Some(key) {
            return;
        }
        // Typing only clears; the highlights come back when the cursor is next moved.
        if !regained && seen.is_some_and(|(version, _)| version != key.0) {
            self.word_highlight_stop();
        } else {
            let delay = cx.try_global::<HighlightSettings>().copied().unwrap_or_default().delay_ms;
            self.word_highlight_run(DEBOUNCE_MS, delay, cx);
        }
    }

    fn word_highlight_stop(&mut self) {
        self.highlights.items.clear();
        self.highlights.task = None;
    }

    fn word_highlight_run(&mut self, debounce: u64, delay: u64, cx: &mut Context<Self>) {
        let enabled = cx.try_global::<HighlightSettings>().copied().unwrap_or_default().enabled;
        let sel = self.state.primary();
        let (start, end) = (sel.start(), sel.end());
        let word = (enabled && start.line == end.line)
            .then(|| self.state.buffer.line(start.line))
            .and_then(|line| {
                let (from, to) = word_at(&line, start.column, &self.state.options.word_separators)?;
                if from > start.column || to < end.column {
                    return None;
                }
                let units: Vec<u16> = line.encode_utf16().collect();
                Some(String::from_utf16_lossy(&units[from as usize..to as usize]))
            });
        let Some(word) = word else {
            self.word_highlight_stop();
            return;
        };
        // Still on an occurrence of the same symbol: keep what is shown.
        if self.highlights.items.iter().any(|(r, _)| contains(r, sel.head)) {
            return;
        }
        self.word_highlight_stop();
        self.highlights.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(debounce)).await;
            let wait = cx.background_executor().timer(Duration::from_millis(delay));
            let Ok((ext, lsp)) = this.update(cx, |v, cx| {
                (ext_languages::document_highlights(v.ext_doc(), start, cx), v.lsp_highlights(start, cx))
            }) else {
                return;
            };
            let mut found = ext.await;
            if found.is_none()
                && let Some(pending) = lsp
            {
                found = pending.await.ok().flatten().map(|list| list.into_iter().map(from_lsp).collect());
            }
            wait.await;
            let _ = this.update(cx, |v, cx| {
                let mut items = found.unwrap_or_else(|| textual(&v.state.buffer, &word));
                items.sort_by_key(|(r, _)| (r.start, r.end));
                v.highlights.items = items;
                cx.notify();
            });
        }));
    }

    fn lsp_highlights(&self, at: Position, cx: &mut Context<Self>) -> Option<Pending<Option<Vec<DocumentHighlight>>>> {
        let (doc, path) = (self.lsp_doc()?, self.path.as_deref()?);
        let lsp = cx.try_global::<LanguageServersGlobal>()?.0.clone();
        lsp.update(cx, |s, _| s.flush(doc));
        let (client, caps, _) = lsp.read(cx).server_for(doc)?;
        if !matches!(caps.document_highlight_provider, Some(OneOf::Left(true) | OneOf::Right(_))) {
            return None;
        }
        let params = DocumentHighlightParams {
            text_document_position_params: lsp_types::TextDocumentPositionParams {
                text_document: lsp_types::TextDocumentIdentifier { uri: edoctsur_lsp::uri::path_to_uri(path) },
                position: lsp_types::Position { line: at.line, character: at.column },
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        Some(client.request::<DocumentHighlightRequest>(params))
    }

    /// `editor.action.wordHighlight.next`, `.prev` and `.trigger`.
    pub(crate) fn word_highlight_command(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let forward = match id {
            "editor.action.wordHighlight.next" => true,
            "editor.action.wordHighlight.prev" => false,
            "editor.action.wordHighlight.trigger" => {
                self.highlights.seen = Some(self.highlight_key());
                self.word_highlight_run(DEBOUNCE_MS, TRIGGER_DELAY_MS, cx);
                return true;
            }
            _ => return false,
        };
        let len = self.highlights.items.len();
        if len == 0 {
            return true;
        }
        let head = self.state.primary().head;
        let here = self.highlights.items.iter().position(|(r, _)| contains(r, head));
        let next = match (here, forward) {
            (Some(i), true) => (i + 1) % len,
            (Some(i), false) => (i + len - 1) % len,
            (None, true) => 0,
            (None, false) => len - 1,
        };
        let range = self.highlights.items[next].0;
        self.state.exec(Command::SetCursors(vec![Selection::caret(range.start)]));
        self.code_actions_on_cursor_or_edit(cx);
        self.schedule_exthost_properties(cx);
        self.reveal = Reveal::CenterIfOutside(range);
        self.last_input = std::time::Instant::now();
        cx.notify();
        true
    }

    pub(crate) fn has_word_highlights(&self) -> bool {
        !self.highlights.items.is_empty()
    }

    /// (line, start column, end column, kind) of every highlight.
    #[cfg(test)]
    pub(crate) fn word_highlights(&self) -> Vec<(u32, u32, u32, HighlightKind)> {
        self.highlights.items.iter().map(|(r, k)| (r.start.line, r.start.column, r.end.column, *k)).collect()
    }
}

#[cfg(test)]
mod tests;
