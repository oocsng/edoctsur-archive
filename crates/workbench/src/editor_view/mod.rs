//! The editor view: draws an EditorState and turns keys, mouse, IME text and the clipboard into editor commands.
mod element;
pub mod gutter;
mod input;
mod syntax;
pub mod text;

use crate::app::{StatusInfo, keystroke_name};
use crate::code_actions::CodeActionsState;
use crate::hover::HoverState;
use crate::word_highlight::WordHighlights;
use crate::keymap::{command_for, editor_command};
use crate::when::ContextKeys;
use crate::lsp::{DocId, LanguageServersGlobal};
use crate::parameter_hints::HintsState;
use crate::references::GotoKind;
use crate::suggest::{SuggestState, Trigger};
use lsp_types::SignatureHelpTriggerKind;
use edoctsur_editor::{Command, EditorState, Effect, Selection, TokenKinds, col_len, col_to_byte, visible_col};
use edoctsur_text::{Eol, Position, Range, StandardTokenType};
use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Point, Render, Styled, Window,
    canvas, div, point, px, size,
};
use crate::settings::EditorFontSettings;
use std::path::PathBuf;
use std::time::{Duration, Instant};
pub use syntax::{Syntax, SyntaxGlobal};
use syntax::ViewLanguage;
use text::Display;

/// The editor keeps its own `editor.scrollbar.verticalScrollbarSize` (14); Modern UI's 8 px default only reaches other scrollables.
/// Slider corner radius: Modern UI's `--vscode-cornerRadius-small`.
pub(crate) const SCROLLBAR_WIDTH: f32 = 14.0;
pub(crate) const SCROLLBAR_SLIDER_RADIUS: f32 = 4.0;
const BLINK_MS: u64 = 500;

pub(crate) fn scrollbar_width(scale: f32) -> f32 {
    SCROLLBAR_WIDTH * scale
}

pub(crate) fn scrollbar_slider_radius(scale: f32) -> f32 {
    SCROLLBAR_SLIDER_RADIUS * scale
}

pub(crate) enum Drag {
    /// Selecting with the mouse: the fixed end of the selection.
    Text(Position),
    /// Dragging the scrollbar slider; the distance from the slider's top to where it was grabbed.
    Slider(f32),
    /// Resizing the problem zone: where the pointer was and how tall the zone was.
    Zone { y: f32, lines: i32 },
}

/// The editor font, resolved from the user's settings (`crate::settings`) at startup and again when they change.
#[derive(Clone, Debug, PartialEq)]
pub struct EditorFont {
    pub font: gpui::Font,
    pub size: f32,
    pub line_height: f32,
}

impl gpui::Global for EditorFont {}

impl Default for EditorFont {
    fn default() -> Self {
        EditorFont::resolve(&EditorFontSettings::default(), &[], 1.0)
    }
}

impl EditorFont {
    /// Uses the first family in the setting that is installed; the generic "monospace" means Consolas, as in VS Code on Windows.
    /// The remaining families become fallbacks. Ligatures map to VS Code's "liga"/"calt" on or off.
    pub fn resolve(s: &EditorFontSettings, installed: &[String], scale: f32) -> EditorFont {
        let real = |f: &String| if f.eq_ignore_ascii_case("monospace") { "Consolas".to_string() } else { f.clone() };
        let families: Vec<String> = s.families.iter().map(real).collect();
        let pick = families.iter().position(|f| installed.iter().any(|i| i.eq_ignore_ascii_case(f))).unwrap_or(0);
        let family = families.get(pick).cloned().unwrap_or_else(|| "Consolas".into());
        let rest: Vec<String> = families.into_iter().enumerate().filter(|(i, _)| *i != pick).map(|(_, f)| f).collect();
        let on = u32::from(s.ligatures);
        let mut font = gpui::font(family);
        font.features = gpui::FontFeatures(std::sync::Arc::new(vec![("liga".into(), on), ("calt".into(), on)]));
        font.fallbacks = (!rest.is_empty()).then(|| gpui::FontFallbacks::from_fonts(rest));
        EditorFont { font, size: s.size * scale, line_height: s.line_height * scale }
    }
}

/// The word under the mouse while ctrl is held; `active` once the server has a definition for it.
struct Link {
    line: u32,
    cols: std::ops::Range<u32>,
    active: bool,
    /// Dropping it cancels the request.
    _task: gpui::Task<()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reveal {
    None,
    /// Minimal scroll to keep the primary cursor in view.
    Minimal,
    /// Centre the range vertically if it is not fully visible in the viewport.
    CenterIfOutside(Range),
    /// Always centre the range vertically in the viewport.
    Center(Range),
    /// Scroll the range's first line to the top of the viewport.
    AtTop(Range),
    /// Show the cursor's line and the problem zone under it.
    Marker,
}

pub struct EditorView {
    pub state: EditorState,
    pub path: Option<PathBuf>,
    focus: FocusHandle,
    pub(crate) scroll_y: f32,
    scroll_x: f32,
    /// Scroll target for the next paint.
    pub(crate) reveal: Reveal,
    /// Last key or edit; the cursor blink restarts from it.
    pub(crate) last_input: Instant,
    /// IME composition range on the primary cursor's line.
    marked: Option<Range>,
    pub(crate) bounds: Bounds<Pixels>,
    gutter: f32,
    pub(crate) drag: Option<Drag>,
    pub(crate) highlights: WordHighlights,
    pub(crate) marker: Option<crate::marker_nav::MarkerZone>,
    slider_hover: bool,
    /// Whether the editor had focus when it was last rendered.
    focused: bool,
    pub(crate) font: EditorFont,
    lang: ViewLanguage,
    lsp_doc: Option<DocId>,
    lsp_buffer_version: u64,
    ext_doc: crate::exthost::documents::DocMirror,
    ext_last_selections: Vec<Selection>,
    ext_last_visible: Range,
    ext_last_options: (u32, bool),
    ext_props_scheduled: bool,
    pub(crate) hover: HoverState,
    pub(crate) suggest: SuggestState,
    pub(crate) hints: HintsState,
    pub(crate) rename: Option<crate::rename::Rename>,
    pub(crate) find: Option<crate::find_widget::FindWidget>,
    pub(crate) last_find_query: edoctsur_search::TextQuery,
    pub(crate) code_actions: CodeActionsState,
    pub(crate) semantic: syntax::SemanticState,
    pub(crate) decorations: crate::exthost::decorations::EditorDecorations,
    link: Option<Link>,
    /// When the input being painted arrived; only set with EDOCTSUR_TRACE_LATENCY.
    input_at: Option<Instant>,
    pub(crate) read_only: bool,
    pub(crate) output_channel: Option<crate::exthost::ChannelId>,
    output_rev: Option<u64>,
    _output_poll: Option<gpui::Task<()>>,
}

/// `EDOCTSUR_TRACE_LATENCY=1` logs input-handler-to-end-of-paint CPU time for each edit.
fn trace_latency() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("EDOCTSUR_TRACE_LATENCY").is_some())
}

impl EditorView {
    pub fn new(mut state: EditorState, path: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let lang = ViewLanguage::new(cx.try_global::<SyntaxGlobal>().map(|s| s.0.clone()), &mut state, path.as_deref());
        let lsp_buffer_version = state.buffer.version();
        let lsp_doc = match (path.as_deref(), cx.try_global::<LanguageServersGlobal>()) {
            (Some(p), Some(lsp)) => {
                let lsp = lsp.0.clone();
                let text = state.buffer.text_in(Range { start: Position { line: 0, column: 0 }, end: Position { line: u32::MAX, column: u32::MAX } });
                lsp.update(cx, |s, cx| s.open(p, &lang.id, text, cx))
            }
            _ => None,
        };
        let ext_uri = match path.as_deref() {
            Some(p) => edoctsur_exthost::uri::file_uri(p),
            None => crate::exthost::documents::untitled_uri(&format!("Untitled-{}", cx.entity_id().as_u64())),
        };
        let ext_doc = crate::exthost::documents::DocMirror::new(ext_uri, lang.id.clone());
        let ext_last_selections = state.selections().to_vec();
        let ext_last_options = (state.options.tab_size, state.options.insert_spaces);
        let last_line = state.buffer.line_count().saturating_sub(1);
        let ext_last_visible = Range {
            start: Position { line: 0, column: 0 },
            end: Position { line: last_line, column: state.buffer.line_len(last_line) },
        };
        let ed_id = format!("e{}", cx.entity_id().as_u64());
        cx.on_release(move |v, cx| {
            if let (Some(doc), Some(lsp)) = (v.lsp_doc.take(), cx.try_global::<LanguageServersGlobal>()) {
                let lsp = lsp.0.clone();
                lsp.update(cx, |s, _| s.closed(doc));
            }
            if let Some(eh) = cx.try_global::<crate::exthost::ExtHostGlobal>() {
                let eh = eh.0.clone();
                eh.update(cx, |s, _| s.documents_mut().unregister_view(&ed_id));
            }
        })
        .detach();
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
        cx.observe_global::<SyntaxGlobal>(|v, cx| {
            if let Some(s) = cx.try_global::<SyntaxGlobal>().map(|s| s.0.clone()) {
                if v.lang.same_languages(&s) {
                    v.lang.set_syntax(s, &mut v.state.buffer);
                } else {
                    v.reload_language(s, cx);
                }
            }
            v.semantic_restyle(cx);
            cx.notify();
        })
        .detach();
        cx.observe_global::<crate::colors::ThemeGlobal>(|v, cx| {
            v.semantic_restyle(cx);
        })
        .detach();
        cx.observe_global::<EditorFont>(|v, cx| {
            v.font = cx.global::<EditorFont>().clone();
            cx.notify();
        })
        .detach();
        if let Some(lsp) = cx.try_global::<LanguageServersGlobal>() {
            let lsp = lsp.0.clone();
            cx.observe(&lsp, |v, lsp, cx| {
                if let Some(path) = v.path.as_deref() {
                    let rev = lsp.read(cx).diagnostics().rev_for(path);
                    if rev != v.code_actions.diag_rev {
                        v.code_actions.diag_rev = rev;
                        v.code_actions_schedule(cx);
                    }
                }
                // Not only this file's: the zone counts the problems of every file.
                if v.marker.is_some() {
                    cx.emit(crate::marker_nav::MarkerRequest::Refresh);
                }
                v.semantic_maybe_schedule(cx);
                cx.notify();
            })
            .detach();
        }
        if let Some(eh) = cx.try_global::<crate::exthost::ExtHostGlobal>() {
            let eh = eh.0.clone();
            cx.observe(&eh, |v, _, cx| {
                v.semantic_maybe_schedule(cx);
            })
            .detach();
        }
        let mut view = EditorView {
            state,
            path,
            focus: cx.focus_handle(),
            scroll_y: 0.0,
            scroll_x: 0.0,
            reveal: Reveal::None,
            last_input: Instant::now(),
            marked: None,
            bounds: Bounds::default(),
            gutter: 0.0,
            drag: None,
            highlights: WordHighlights::default(),
            marker: None,
            font: cx.try_global::<EditorFont>().cloned().unwrap_or_default(),
            slider_hover: false,
            focused: false,
            lang,
            lsp_doc,
            lsp_buffer_version,
            ext_doc,
            ext_last_selections,
            ext_last_visible,
            ext_last_options,
            ext_props_scheduled: false,
            hover: HoverState::default(),
            suggest: SuggestState::default(),
            hints: HintsState::default(),
            rename: None,
            find: None,
            last_find_query: edoctsur_search::TextQuery::default(),
            code_actions: CodeActionsState::default(),
            semantic: syntax::SemanticState::default(),
            decorations: crate::exthost::decorations::EditorDecorations::default(),
            link: None,
            input_at: None,
            read_only: false,
            output_channel: None,
            output_rev: None,
            _output_poll: None,
        };
        view.semantic_maybe_schedule(cx);
        view
    }

    pub fn lsp_doc(&self) -> Option<DocId> {
        self.lsp_doc
    }

    pub fn ext_doc(&self) -> &crate::exthost::documents::DocMirror {
        &self.ext_doc
    }

    pub(crate) fn font_size(&self) -> f32 {
        self.font.size
    }

    pub(crate) fn set_ext_doc_uri(&mut self, uri: serde_json::Value) {
        self.ext_doc.uri = uri;
    }

    /// Currently visible line range in the editor viewport.
    pub(crate) fn visible_range(&self) -> Range {
        let n = self.state.buffer.line_count();
        let h = f32::from(self.bounds.size.height);
        let lines = self.lines_in_view(h);
        let first = lines.start;
        let last = if h > 0.0 { lines.end - 1 } else { n.saturating_sub(1) };
        Range {
            start: Position { line: first, column: 0 },
            end: Position { line: last, column: self.state.buffer.line_len(last) },
        }
    }

    pub(crate) fn set_selections(&mut self, sels: Vec<Selection>, cx: &mut Context<Self>) {
        if sels.is_empty() {
            return;
        }
        self.state.exec(Command::SetCursors(sels));
        self.code_actions_on_cursor_or_edit(cx);
        self.schedule_exthost_properties(cx);
        self.last_input = Instant::now();
        cx.notify();
    }

    pub(crate) fn set_editor_options(
        &mut self,
        tab_size: Option<u32>,
        insert_spaces: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if let Some(t) = tab_size {
            self.state.options.tab_size = t;
        }
        if let Some(s) = insert_spaces {
            self.state.options.insert_spaces = s;
        }
        self.schedule_exthost_properties(cx);
        cx.notify();
    }

    pub(crate) fn reveal_range_mode(&mut self, range: Range, reveal_type: u32, cx: &mut Context<Self>) {
        let clamped = Range {
            start: self.state.buffer.clamp(range.start),
            end: self.state.buffer.clamp(range.end),
        };
        self.reveal = match reveal_type {
            1 => Reveal::Center(clamped),
            2 => Reveal::CenterIfOutside(clamped),
            3 => Reveal::AtTop(clamped),
            _ => Reveal::CenterIfOutside(clamped),
        };
        self.schedule_exthost_properties(cx);
        cx.notify();
    }

    pub(crate) fn schedule_exthost_properties(&mut self, cx: &mut Context<Self>) {
        if self.ext_props_scheduled {
            return;
        }
        if !cx
            .try_global::<crate::exthost::ExtHostGlobal>()
            .is_some_and(|g| g.0.read(cx).is_running())
        {
            return;
        }
        self.ext_props_scheduled = true;
        let me = cx.entity();
        cx.defer(move |cx| {
            me.update(cx, |v, cx| {
                v.ext_props_scheduled = false;
                v.flush_exthost_properties(cx);
            });
        });
    }

    fn flush_exthost_properties(&mut self, cx: &mut Context<Self>) {
        let cur_sels = self.state.selections().to_vec();
        let sels_delta = if cur_sels != self.ext_last_selections {
            self.ext_last_selections = cur_sels.clone();
            Some(cur_sels)
        } else {
            None
        };
        let cur_visible = self.visible_range();
        let vis_delta = if cur_visible != self.ext_last_visible {
            self.ext_last_visible = cur_visible;
            Some(vec![cur_visible])
        } else {
            None
        };
        let cur_opts = (self.state.options.tab_size, self.state.options.insert_spaces);
        let opts_delta = if cur_opts != self.ext_last_options {
            self.ext_last_options = cur_opts;
            Some(crate::exthost::documents::resolved_options(&self.state.options))
        } else {
            None
        };
        if sels_delta.is_some() || vis_delta.is_some() || opts_delta.is_some() {
            let ed_id = crate::exthost::documents::editor_id(&cx.entity());
            crate::exthost::documents::notify_editor_properties_changed(
                &ed_id, opts_delta, sels_delta, vis_delta, cx,
            );
        }
    }

    /// The token kind (string, comment, ...) at a position; its line is tokenized first when painting has not got to it yet.
    pub(crate) fn token_kind_at(&mut self, p: Position) -> StandardTokenType {
        self.lang.sync_edits(&mut self.state.buffer);
        self.lang.tokenize(&self.state.buffer, p.line);
        self.lang.kinds().kind_at(p)
    }

    /// The token kind and UTF-16 column range at `p`, used by `MainThreadLanguages.$tokensAtPosition`.
    pub(crate) fn token_at_position(&mut self, p: Position) -> Option<(StandardTokenType, Range)> {
        if p.line >= self.state.buffer.line_count() {
            return None;
        }
        self.lang.sync_edits(&mut self.state.buffer);
        self.lang.tokenize(&self.state.buffer, p.line);
        let line_len = self.state.buffer.line_len(p.line);
        let tokens = self.lang.tokens(p.line).unwrap_or(&[]);
        if tokens.is_empty() {
            return Some((
                StandardTokenType::Other,
                Range {
                    start: Position { line: p.line, column: 0 },
                    end: Position { line: p.line, column: line_len },
                },
            ));
        }
        let idx = tokens
            .partition_point(|t| t.start <= p.column)
            .saturating_sub(1);
        let start = tokens[idx].start;
        let end = tokens
            .get(idx + 1)
            .map_or(line_len, |next| next.start)
            .max(start);
        Some((
            tokens[idx].kind,
            Range {
                start: Position { line: p.line, column: start },
                end: Position { line: p.line, column: end },
            },
        ))
    }

    /// The top of a line, in pixels from the top of the document; lines under the problem zone sit below it.
    pub(crate) fn line_top(&self, line: u32) -> f32 {
        let top = line as f32 * self.font.line_height;
        match self.zone() {
            Some((under, height)) if line > under => top + height,
            _ => top,
        }
    }

    /// The line at a height in the document; a height inside the zone belongs to the line it sits under.
    pub(crate) fn line_at(&self, y: f32) -> u32 {
        let line_h = self.font.line_height.max(1.0);
        let mut y = y.max(0.0);
        if let Some((under, height)) = self.zone() {
            let top = (under + 1) as f32 * line_h;
            if y >= top + height {
                y -= height;
            } else if y >= top {
                return under;
            }
        }
        (y / line_h) as u32
    }

    /// The lines at least partly inside a viewport `height` tall.
    fn lines_in_view(&self, height: f32) -> std::ops::Range<u32> {
        let n = self.state.buffer.line_count();
        let first = self.line_at(self.scroll_y).min(n - 1);
        let bottom = self.scroll_y + height;
        let mut end = self.line_at(bottom);
        if self.line_top(end) < bottom {
            end += 1;
        }
        first..end.clamp(first + 1, n)
    }

    /// Where a text position is, in pixels from the top left of the editor.
    pub(crate) fn point_at(&self, window: &Window, p: Position) -> (f32, f32) {
        let text = self.state.buffer.line(p.line);
        let d = Display::new(&text, self.state.options.tab_size);
        let shaped = element::shape(window, &self.font, &d.text, gpui::transparent_black());
        let x = f32::from(shaped.x_for_index(d.to_display(col_to_byte(&text, p.column))));
        (self.gutter + x - self.scroll_x, self.line_top(p.line) - self.scroll_y)
    }

    #[cfg(test)]
    pub(crate) fn editor_bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }

    #[cfg(test)]
    pub(crate) fn editor_gutter(&self) -> f32 {
        self.gutter
    }

    #[cfg(test)]
    pub(crate) fn font_line_height(&self) -> f32 {
        self.font.line_height
    }

    #[cfg(test)]
    pub(crate) fn scroll_y(&self) -> f32 {
        self.scroll_y
    }

    #[cfg(test)]
    pub(crate) fn hover_diagnostic_messages(&self) -> Vec<String> {
        self.hover.diagnostic_messages()
    }

    #[cfg(test)]
    pub(crate) fn hover_content_texts(&self) -> Vec<String> {
        self.hover.content_texts()
    }

    #[cfg(test)]
    pub(crate) fn hover_contents(&self) -> Vec<crate::hover::HoverContent> {
        self.hover.hover_contents()
    }

    pub(crate) fn full_text(&self) -> String {
        self.state.buffer.text_in(Range { start: Position { line: 0, column: 0 }, end: Position { line: u32::MAX, column: u32::MAX } })
    }

    pub(crate) fn close_lsp(&mut self, cx: &mut Context<Self>) {
        if let (Some(doc), Some(lsp)) = (self.lsp_doc.take(), cx.try_global::<LanguageServersGlobal>()) {
            let lsp = lsp.0.clone();
            lsp.update(cx, |s, _| s.closed(doc));
        }
    }

    pub(crate) fn on_saved(&mut self, new_path: PathBuf, cx: &mut Context<Self>) {
        if self.path.as_ref() == Some(&new_path) {
            if let (Some(doc), Some(lsp)) = (self.lsp_doc, cx.try_global::<LanguageServersGlobal>()) {
                let lsp = lsp.0.clone();
                lsp.update(cx, |s, _| s.saved(doc));
            }
            crate::exthost::documents::notify_model_saved(&self.ext_doc.uri, cx);
            return;
        }
        let old_ext_uri = self.ext_doc.uri.clone();
        self.close_lsp(cx);
        self.close_marker(cx);
        self.semantic_reset();
        self.path = Some(new_path.clone());
        self.lang = ViewLanguage::new(cx.try_global::<SyntaxGlobal>().map(|s| s.0.clone()), &mut self.state, Some(&new_path));
        self.lsp_buffer_version = self.state.buffer.version();
        self.ext_doc = crate::exthost::documents::DocMirror::new(
            edoctsur_exthost::uri::file_uri(&new_path),
            self.lang.id.clone(),
        );
        let ed_id = crate::exthost::documents::editor_id(&cx.entity());
        crate::exthost::documents::notify_document_renamed(&ed_id, &old_ext_uri, self, cx);
        if let Some(lsp) = cx.try_global::<LanguageServersGlobal>() {
            let lsp = lsp.0.clone();
            let text = self.full_text();
            let lang_id = self.lang.id.clone();
            self.lsp_doc = lsp.update(cx, |s, cx| s.open(&new_path, &lang_id, text, cx));
        }
        self.semantic_maybe_schedule(cx);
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
        let selections = self.state.selections();
        let selected_chars = selections.iter().map(|s| self.state.buffer.char_count_in(s.range())).sum();
        StatusInfo {
            line: head.line,
            column: visible_col(&self.state.buffer.line(head.line), head.column, tab),
            selections: selections.len(),
            selected_chars,
            spaces: tab,
            encoding: if self.state.buffer.has_bom() { "UTF-8 with BOM" } else { "UTF-8" }.to_string(),
            eol: match self.state.buffer.eol() {
                Eol::Lf => "LF",
                Eol::CrLf => "CRLF",
            },
            language: self.lang.name.clone(),
        }
    }

    /// Lines in a page-up or page-down step.
    fn page(&self) -> u32 {
        ((f32::from(self.bounds.size.height) / self.font.line_height) as u32).max(1)
    }

    /// Applies validated server edits as one undo step and syncs syntax + LSP state.
    pub fn apply_server_edits(&mut self, edits: &[edoctsur_text::Edit], merge: bool, cx: &mut Context<Self>) {
        if edits.is_empty() {
            return;
        }
        self.state.apply_edits(edits, merge);
        self.edited(cx);
    }

    /// Runs a command; copy and cut hand their text to the clipboard.
    pub(crate) fn run(&mut self, cmd: Command, cx: &mut Context<Self>) {
        if self.read_only && !cmd.is_read_only() {
            return;
        }
        if let Effect::Clipboard { text, per_cursor, whole_line } = self.state.exec_with(cmd, &self.lang.kinds()) {
            let text = if self.state.buffer.eol() == Eol::CrLf { text.replace('\n', "\r\n") } else { text };
            let meta = serde_json::json!({ "per_cursor": per_cursor, "whole_line": whole_line });
            cx.write_to_clipboard(gpui::ClipboardItem::new_string_with_metadata(text, meta.to_string()));
        }
        self.edited(cx);
    }

    /// Something changed the text or the cursors: end any composition, show the cursor, scroll to it.
    pub(crate) fn edited(&mut self, cx: &mut Context<Self>) {
        self.lang.sync_edits(&mut self.state.buffer);
        let (text_changes, is_undoing, is_redoing) = self.state.buffer.take_text_changes();
        let version = self.state.buffer.version();
        self.marker_on_edit(&text_changes);
        if !text_changes.is_empty() {
            let reg_entity = cx
                .try_global::<crate::exthost::ExtHostGlobal>()
                .map(|g| g.0.clone());
            if let Some(eh) = reg_entity {
                let svc = eh.read(cx);
                self.decorations.apply_changes(&text_changes, Some(svc.decorations()));
            } else {
                self.decorations.apply_changes(&text_changes, None);
            }
            self.ext_doc.version += 1;
            crate::exthost::documents::notify_model_changed(
                &self.ext_doc,
                self.state.buffer.eol(),
                &text_changes,
                is_undoing,
                is_redoing,
                self.state.buffer.is_dirty(),
                cx,
            );
        }
        if version != self.lsp_buffer_version {
            self.lsp_buffer_version = version;
            if let (Some(doc), Some(lsp)) = (self.lsp_doc, cx.try_global::<LanguageServersGlobal>()) {
                let lsp = lsp.0.clone();
                let buf = &self.state.buffer;
                lsp.update(cx, |s, cx| {
                    s.changed(doc, || buf.text_in(Range { start: Position { line: 0, column: 0 }, end: Position { line: u32::MAX, column: u32::MAX } }), cx);
                });
            }
            self.semantic_on_edit(cx);
            self.find_update(false, cx);
        }
        self.hover.hide(cx);
        self.suggest_sync(cx);
        self.hints_sync(cx);
        self.code_actions_on_cursor_or_edit(cx);
        self.schedule_exthost_properties(cx);
        self.marked = None;
        self.reveal = Reveal::Minimal;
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

    pub(crate) fn language_id(&self) -> &str {
        &self.lang.id
    }

    pub(crate) fn language_name(&self) -> &str {
        &self.lang.name
    }

    /// Languages were added or removed: the file keeps its language if that still exists, else it
    /// is detected again (plain text when nothing claims it).
    fn reload_language(&mut self, syntax: std::sync::Arc<Syntax>, cx: &mut Context<Self>) {
        self.lang.set_syntax(syntax.clone(), &mut self.state.buffer);
        let id = if self.lang.id != "plaintext" && syntax.has_language(&self.lang.id) {
            self.lang.id.clone()
        } else {
            let path = self.path.clone().unwrap_or_default();
            syntax.detect_language(&path, &self.state.buffer.line(0))
        };
        self.set_language_id(&id, cx);
    }

    pub(crate) fn set_language_id(&mut self, id: &str, cx: &mut Context<Self>) {
        self.semantic_reset();
        self.lang = ViewLanguage::with_id(cx.try_global::<SyntaxGlobal>().map(|s| s.0.clone()), &mut self.state, id);
        if self.ext_doc.lang != self.lang.id {
            self.ext_doc.lang = self.lang.id.clone();
            crate::exthost::documents::notify_language_changed(&self.ext_doc.uri, &self.ext_doc.lang, cx);
        }
        self.semantic_maybe_schedule(cx);
        cx.notify();
    }

    pub(crate) fn follow_output_channel(&mut self, channel_id: crate::exthost::ChannelId, cx: &mut Context<Self>) {
        self.read_only = true;
        self.output_channel = Some(channel_id.clone());
        self.output_rev = None;
        if let Some(oc) = cx.try_global::<crate::exthost::OutputChannelsGlobal>().map(|g| g.0.clone()) {
            oc.update(cx, |c, _| {
                c.poll(&channel_id);
            });
            cx.observe(&oc, |v, _, cx| v.sync_output_channel(cx)).detach();
            self._output_poll = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                    let alive = this.update(cx, |v, cx| {
                        if let Some(oc) = cx.try_global::<crate::exthost::OutputChannelsGlobal>().map(|g| g.0.clone()) {
                            oc.update(cx, |c, cx| {
                                if c.poll(&channel_id) {
                                    cx.notify();
                                }
                            });
                        }
                        v.sync_output_channel(cx);
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            }));
        }
        self.sync_output_channel(cx);
    }

    fn sync_output_channel(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.output_channel.clone() else { return };
        let Some(oc) = cx.try_global::<crate::exthost::OutputChannelsGlobal>().map(|g| g.0.clone()) else { return };
        let (rev, text) = {
            let c = oc.read(cx);
            let rev = c.rev();
            if self.output_rev == Some(rev) {
                return;
            }
            let text: String = c.lines(&id).iter().map(|l| format!("{l}\n")).collect();
            (rev, text)
        };
        self.output_rev = Some(rev);
        let mut buf = edoctsur_text::Buffer::from_bytes(text.as_bytes()).unwrap_or_else(|_| edoctsur_text::Buffer::new());
        buf.mark_saved();
        self.state.buffer = buf;
        let clamped: Vec<Selection> = self
            .state
            .selections()
            .iter()
            .map(|s| Selection {
                anchor: self.state.buffer.clamp(s.anchor),
                head: self.state.buffer.clamp(s.head),
            })
            .collect();
        self.state.exec(Command::SetCursors(clamped));
        let lang_id = self.lang.id.clone();
        self.lang = ViewLanguage::with_id(cx.try_global::<SyntaxGlobal>().map(|s| s.0.clone()), &mut self.state, &lang_id);
        self.find_update(false, cx);
        cx.notify();
    }

    pub(crate) fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.read_only
            && matches!(
                id,
                "editor.action.clipboardPasteAction"
                    | "editor.action.formatDocument"
                    | "editor.action.formatSelection"
                    | "editor.action.triggerSuggest"
                    | "editor.action.quickFix"
                    | "editor.action.rename"
                    | "editor.action.startFindReplaceAction"
                    | "editor.action.replaceOne"
                    | "editor.action.replaceAll"
            )
        {
            return true;
        }
        if id == "editor.action.clipboardPasteAction" {
            self.paste(cx);
        } else if id == "editor.action.formatDocument" {
            crate::lsp::apply::format_document(cx.entity(), cx).detach();
        } else if id == "editor.action.formatSelection" {
            crate::lsp::apply::format_selection(cx.entity(), cx).detach();
        } else if id == "editor.action.triggerSuggest" {
            self.suggest_request(Trigger::Invoked, None, cx);
        } else if id == "editor.action.quickFix" {
            self.code_actions_open(cx);
        } else if id == "editor.action.rename" {
            self.rename_start(cx);
        } else if self.marker_command(id, cx) || self.word_highlight_command(id, cx) {
        } else if id == "editor.action.triggerParameterHints" {
            self.hints_request(SignatureHelpTriggerKind::INVOKED, None, cx);
        } else if id == "actions.find" {
            self.find_open(false, window, cx);
        } else if id == "editor.action.startFindReplaceAction" {
            self.find_open(true, window, cx);
        } else if id == "editor.action.nextMatchFindAction" {
            self.find_next(window, cx);
        } else if id == "editor.action.previousMatchFindAction" {
            self.find_prev(window, cx);
        } else if id == "toggleFindCaseSensitive" {
            return self.find_toggle_case(cx);
        } else if id == "toggleFindWholeWord" {
            return self.find_toggle_whole_word(cx);
        } else if id == "toggleFindRegex" {
            return self.find_toggle_regex(cx);
        } else if id == "toggleFindInSelection" {
            return self.find_toggle_in_selection(cx);
        } else if id == "editor.action.replaceOne" {
            return self.find_replace_one(cx);
        } else if id == "editor.action.replaceAll" {
            return self.find_replace_all(cx);
        } else if id == "editor.action.selectAllMatches" {
            return self.find_select_all_matches(window, cx);
        } else if id == "closeFindWidget" {
            return self.find_close(window, cx);
        } else if let Some(kind) = GotoKind::from_command(id) {
            let at = self.state.primary().head;
            self.go_to(kind, at, cx);
        } else if id == "removeSecondaryCursors" && self.state.selections().len() == 1 {
            if self.find.is_some() {
                self.find_close(window, cx);
                return true;
            }
            return false; // nothing to remove: Escape belongs to whoever else wants it
        } else if let Some(cmd) = editor_command(id, self.page()) {
            self.run(cmd, cx);
        } else {
            return false;
        }
        true
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename_key(&keystroke_name(&ev.keystroke), cx) {
            cx.stop_propagation();
            return;
        }
        if self.code_actions_key(&keystroke_name(&ev.keystroke), cx) {
            cx.stop_propagation();
            return;
        }
        if ev.keystroke.key == "escape" && self.hover.is_visible() {
            self.hover.hide(cx);
            cx.stop_propagation();
            return;
        }
        if self.suggest_key(&keystroke_name(&ev.keystroke), cx) || self.hints_key(&keystroke_name(&ev.keystroke), cx) {
            cx.stop_propagation();
            return;
        }
        self.hover.hide(cx);
        let key = keystroke_name(&ev.keystroke);
        if matches!(key.as_str(), "escape" | "shift-escape") && self.close_marker(cx) {
            cx.stop_propagation();
            return;
        }
        let Some(id) = command_for(cx, &key, &ContextKeys::new()).map(str::to_string) else { return };
        let started = trace_latency().then(Instant::now);
        if !self.run_command(&id, window, cx) {
            return;
        }
        // Stamped only for keys that edit or move, so a key that paints nothing can't pair with a later blink paint.
        if let Some(t) = started {
            self.input_at.get_or_insert(t);
        }
        cx.stop_propagation();
    }

    pub(crate) fn mark_input(&mut self) {
        if trace_latency() {
            self.input_at.get_or_insert_with(Instant::now);
        }
    }

    pub(crate) fn max_scroll(&self) -> f32 {
        // scrollBeyondLastLine: the last line can reach the top of the viewport
        self.line_top(self.state.buffer.line_count() - 1)
    }

    /// (track height, slider top, slider length), or None when everything fits.
    pub(crate) fn slider(&self, scale: f32) -> Option<(f32, f32, f32)> {
        let max = self.max_scroll();
        if max <= 0.0 {
            return None;
        }
        let h = f32::from(self.bounds.size.height);
        let len = (h * h / (max + h)).clamp((20.0 * scale).min(h), h);
        Some((h, self.scroll_y / max * (h - len), len))
    }

    /// Painted and hit-tested rectangle of the vertical scrollbar slider in window coordinates.
    pub(crate) fn slider_bounds(&self, scale: f32) -> Option<Bounds<Pixels>> {
        let (track, top, len) = self.slider(scale)?;
        debug_assert!(top + len <= track + 0.5);
        let w = scrollbar_width(scale);
        Some(Bounds::new(point(self.bounds.right() - px(w), self.bounds.origin.y + px(top)), size(px(w), px(len))))
    }

    pub(crate) fn scroll_by(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        self.hover.hide(cx);
        self.scroll_y = (self.scroll_y + dy).clamp(0.0, self.max_scroll());
        self.scroll_x = (self.scroll_x + dx).max(0.0);
        self.schedule_exthost_properties(cx);
        cx.notify();
    }

    /// The text position under a window point.
    pub(crate) fn position_at(&self, p: Point<Pixels>, window: &Window) -> Position {
        let last = self.state.buffer.line_count() - 1;
        let y = f32::from(p.y - self.bounds.origin.y) + self.scroll_y;
        let line = self.line_at(y).min(last);
        let x = f32::from(p.x - self.bounds.origin.x) - self.gutter + self.scroll_x;
        let text = self.state.buffer.line(line);
        let d = Display::new(&text, self.state.options.tab_size);
        let shaped = element::shape(window, &self.font, &d.text, gpui::transparent_black());
        let orig = d.to_orig(shaped.closest_index_for_x(px(x.max(0.0))));
        Position { line, column: col_len(&text[..orig]) }
    }

    pub(crate) fn select_to(&mut self, anchor: Position, head: Position, cx: &mut Context<Self>) {
        self.state.exec(Command::SetCursors(vec![Selection { anchor, head }]));
        self.code_actions_on_cursor_or_edit(cx);
        self.schedule_exthost_properties(cx);
        self.last_input = Instant::now();
        cx.notify();
    }

    pub fn select_range(&mut self, range: Range, cx: &mut Context<Self>) {
        let (anchor, head) = (self.state.buffer.clamp(range.start), self.state.buffer.clamp(range.end));
        self.state.exec(Command::SetCursors(vec![Selection { anchor, head }]));
        self.code_actions_on_cursor_or_edit(cx);
        self.schedule_exthost_properties(cx);
        self.reveal = Reveal::Minimal;
        self.last_input = Instant::now();
        cx.notify();
    }

    /// Selects `range` (anchor = start, head = end) and scrolls vertically to centre it
    /// (always when `always_center` is true, or only when outside the viewport otherwise).
    pub fn select_range_centered(&mut self, range: Range, always_center: bool, cx: &mut Context<Self>) {
        let (anchor, head) = (self.state.buffer.clamp(range.start), self.state.buffer.clamp(range.end));
        let clamped = Range { start: anchor, end: head };
        self.state.exec(Command::SetCursors(vec![Selection { anchor, head }]));
        self.code_actions_on_cursor_or_edit(cx);
        self.schedule_exthost_properties(cx);
        self.reveal = if always_center { Reveal::Center(clamped) } else { Reveal::CenterIfOutside(clamped) };
        self.last_input = Instant::now();
        cx.notify();
    }

    pub fn reveal_position(&mut self, pos: Position, cx: &mut Context<Self>) {
        let pos = self.state.buffer.clamp(pos);
        self.state.exec(Command::SetCursors(vec![Selection::caret(pos)]));
        self.code_actions_on_cursor_or_edit(cx);
        self.schedule_exthost_properties(cx);
        self.reveal = Reveal::Minimal;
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
        let was_focused = self.focused;
        self.focused = self.focus.is_focused(window);
        if self.focused && !was_focused {
            crate::exthost::documents::notify_active_editor(&cx.entity(), cx);
        }
        // The find and rename boxes are inside the editor, so they keep the highlights.
        let focus_within = self.focus.contains_focused(window, cx);
        self.word_highlight_sync(focus_within, cx);
        let me = cx.entity();
        let window_height = f32::from(window.viewport_size().height);
        let hover = self.hover.render(self.bounds, window_height, &self.font, me.clone(), cx);
        let word_start = self.suggest.word_start().map(|(line, column)| self.point_at(window, Position { line, column }));
        let suggest = self.suggest.render(word_start, self.bounds, &self.font, cx);
        let hints_at = self.hints.model.is_some().then(|| self.point_at(window, self.state.primary().head));
        let hints = self.hints.render(hints_at, self.bounds, &self.font, cx);
        let measure = |t: &str| f32::from(element::shape(window, &self.font, t, gpui::transparent_black()).width);
        let rename = self.rename.as_ref().and_then(|r| r.render(self.point_at(window, r.at), &self.font, &measure, cx));
        let code_actions_at = self
            .code_actions
            .is_menu_open()
            .then(|| self.point_at(window, self.code_actions.menu_at().unwrap_or(self.state.primary().head)));
        let code_actions = self.code_actions.render(code_actions_at, self.bounds, &self.font, me.clone(), cx);
        let find = self.render_find_widget(cx);
        let gutter_icons = self.render_gutter_icons(cx);
        let marker = self.render_marker_zone(window, cx);
        div()
            .id("editor")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .on_key_down(cx.listener(Self::on_key_down))
            .on_modifiers_changed(cx.listener(|v, ev: &gpui::ModifiersChangedEvent, _, cx| {
                if !ev.modifiers.secondary(cx) {
                    v.clear_link(cx);
                }
            }))
            .child(canvas(|_, _, _| (), move |bounds, (), window, cx| me.update(cx, |v, cx| v.paint(bounds, window, cx))).size_full())
            .children(gutter_icons)
            .children(marker)
            .children(hover)
            .children(suggest)
            .children(hints)
            .children(rename)
            .children(code_actions)
            .children(find)
    }
}

#[cfg(test)]
mod paint_tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use gpui::TestAppContext;

    #[gpui::test]
    fn painting_a_rust_file_tokenizes_the_visible_lines(cx: &mut TestAppContext) {
        let res = crate::resources::resources_dir();
        let theme = edoctsur_theme::Theme::load(&res.join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        let (exts, _) = edoctsur_extensions::scan(&[(res.join("extensions"), true)]);
        let syntax = Syntax::new(&edoctsur_extensions::contributions(&exts), &theme);
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(theme));
            cx.set_global(SyntaxGlobal(std::sync::Arc::new(syntax)));
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.rs");
        std::fs::write(&path, "fn main() {\n\tlet s = \"\u{1ebf}\u{1f600}\";\n    if (s) { 1 }\n}\n").unwrap();
        let buffer = edoctsur_text::load(&path).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(path), cx));
        // Each frame tokenizes within a 4 ms budget, which a busy test machine can overrun: repaint a few times.
        let painted_until = |vcx: &mut gpui::VisualTestContext, done: &dyn Fn(&EditorView) -> bool| {
            for _ in 0..20 {
                vcx.run_until_parked();
                if view.read_with(vcx, |v, _| done(v)) {
                    return true;
                }
                view.update(vcx, |_, cx| cx.notify());
            }
            false
        };
        let coloured = painted_until(vcx, &|v| (0..4).all(|l| v.lang.tokens(l).is_some_and(|t| !t.is_empty())));
        assert!(coloured, "the paint pass should have tokenized every line");
        view.update(vcx, |v, cx| {
            v.run(Command::SelectAll, cx);
            v.run(Command::Type("let x = (1);\n".into()), cx);
        });
        let coloured = painted_until(vcx, &|v| v.lang.tokens(0).is_some_and(|t| t.len() > 1));
        assert!(coloured, "an edit re-tokenizes the changed line");
    }
}

#[cfg(test)]
mod reload_tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::settings::{Settings, reload};
    use gpui::TestAppContext;

    fn token_colours(v: &EditorView) -> Vec<edoctsur_theme::Rgba> {
        v.lang.tokens(0).unwrap().iter().map(|t| t.style.foreground).collect()
    }

    #[gpui::test]
    fn open_editors_take_a_new_theme_and_font(cx: &mut TestAppContext) {
        let res = crate::resources::resources_dir();
        let (exts, _) = edoctsur_extensions::scan(&[(res.join("extensions"), true)]);
        let contribs = edoctsur_extensions::contributions(&exts);
        let theme = edoctsur_theme::Theme::load(&res.join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        let syntax = Syntax::new(&contribs, &theme);
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(theme));
            cx.set_global(SyntaxGlobal(std::sync::Arc::new(syntax)));
            cx.set_global(EditorFont::default());
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.rs");
        std::fs::write(&path, "fn main() { let x = \"s\"; }\n").unwrap();
        let buffer = edoctsur_text::load(&path).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(path), cx));
        // Frames tokenize within a 4 ms budget, which a busy test machine can overrun: repaint until line 0 is done.
        let painted = |vcx: &mut gpui::VisualTestContext| {
            for _ in 0..20 {
                vcx.run_until_parked();
                if view.read_with(vcx, |v, _| v.lang.tokens(0).is_some()) {
                    return;
                }
                view.update(vcx, |_, cx| cx.notify());
            }
        };
        painted(vcx);
        let before = view.read_with(vcx, |v, _| token_colours(v));
        assert!(!before.is_empty());

        let mut current = Settings::default();
        for text in [r#"{"workbench.colorTheme": "Light 2026"}"#, r#"{"workbench.colorTheme": "Light 2026", "editor.fontSize": 22}"#] {
            let r = reload(Some(text), &current);
            vcx.update(|_, cx| crate::reload::apply(cx, &contribs, &r));
            current = r.settings;
            painted(vcx);
        }
        let (after, size) = view.read_with(vcx, |v, _| (token_colours(v), v.font.size));
        assert_eq!(after.len(), before.len(), "same tokens, new colours");
        assert_ne!(after, before, "the open editor re-coloured with the new theme");
        assert_eq!(size, 22.0);
    }
}

#[cfg(test)]
mod font_tests {
    use super::*;

    #[test]
    fn font_picks_first_installed_family() {
        let s = EditorFontSettings { families: vec!["Missing".into(), "JetBrainsMono Nerd Font".into(), "monospace".into()], ligatures: true, ..Default::default() };
        let f = EditorFont::resolve(&s, &["Consolas".into(), "JetBrainsMono Nerd Font".into()], 1.0);
        assert_eq!(f.font.family.as_ref(), "JetBrainsMono Nerd Font");
        assert_eq!(f.font.fallbacks.as_ref().unwrap().0.as_slice(), ["Missing".to_string(), "Consolas".to_string()]);
        assert_eq!(f.font.features.tag_value_list(), [("liga".to_string(), 1), ("calt".to_string(), 1)]);
    }

    #[test]
    fn default_font_is_consolas_without_ligatures() {
        let f = EditorFont::default();
        assert_eq!((f.font.family.as_ref(), f.size, f.line_height), ("Consolas", 14.0, 19.0));
        assert_eq!(f.font.features.tag_value_list(), [("liga".to_string(), 0), ("calt".to_string(), 0)]);
    }

    #[test]
    fn resolve_at_scale_scales_size_and_line_height_without_re_rounding() {
        let f = EditorFont::resolve(&EditorFontSettings::default(), &[], 1.5);
        assert_eq!(f.size, 21.0);
        assert_eq!(f.line_height, 28.5);
    }

    #[test]
    fn scrollbar_thickness_and_slider_radius_follow_modern_ui() {
        assert_eq!(scrollbar_width(1.0), 14.0);
        assert_eq!(scrollbar_width(1.5), 21.0);
        assert_eq!(scrollbar_slider_radius(1.0), 4.0);
        assert_eq!(scrollbar_slider_radius(1.5), 6.0);
    }
}
