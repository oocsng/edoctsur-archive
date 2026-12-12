//! Syntax colouring glue: the registries shared by every editor, one language and token cache per view, and the text runs of a line.
use super::EditorView;
use super::text::Display;
use crate::colors::ThemeGlobal;
use crate::lsp::{DocId, LanguageServersGlobal};
use crate::references::Stamp;
use crate::settings::SemanticHighlightingSettings;
use edoctsur_editor::{EditorState, LanguageConfig, TokenKinds, col_to_byte};
use edoctsur_extensions::{Contributions, LanguageRegistry};
use edoctsur_lsp::client::{Pending, RpcError};
use edoctsur_lsp::uri::path_to_uri;
use edoctsur_syntax::{Grammar, Registry, StyledToken, TokenCache, TokenStyle, TokenTheme, semantic};
use edoctsur_text::{Buffer, Position, StandardTokenType};
use edoctsur_theme::Theme;
use gpui::{App, Context, Task};
use lsp_types::request::SemanticTokensFullRequest;
use lsp_types::{
    SemanticTokensFullOptions, SemanticTokensLegend, SemanticTokensParams, SemanticTokensResult,
    SemanticTokensServerCapabilities, ServerCapabilities, TextDocumentIdentifier,
};
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Time one frame may spend tokenizing.
const TOKENIZE_BUDGET: Duration = Duration::from_millis(4);
const SEMANTIC_DEBOUNCE_MS: u64 = 300;

/// Grammars, languages and token colours, built once at startup.
pub struct Syntax {
    registry: Arc<Registry>,
    languages: Arc<LanguageRegistry>,
    theme: TokenTheme,
}

impl Syntax {
    pub fn new(contributions: &Contributions, theme: &Theme) -> Syntax {
        Syntax {
            registry: Arc::new(Registry::new(&contributions.grammars)),
            languages: Arc::new(LanguageRegistry::new(&contributions.languages)),
            theme: TokenTheme::new(theme),
        }
    }

    /// The same grammars and languages with the colours of another theme.
    pub fn with_theme(&self, theme: &Theme) -> Syntax {
        Syntax { registry: self.registry.clone(), languages: self.languages.clone(), theme: TokenTheme::new(theme) }
    }

    pub(crate) fn token_theme(&self) -> &TokenTheme {
        &self.theme
    }

    pub fn detect_language(&self, path: &Path, first_line: &str) -> String {
        self.languages.detect(&path.to_string_lossy(), first_line).to_owned()
    }

    /// Tokenizes a fenced code snippet using the grammar for `lang` (language id or file extension).
    /// Returns per-line `(byte_len, TokenStyle)` runs, or `None` when no grammar matches `lang`.
    pub fn tokenize_code(&self, lang: &str, code: &str) -> Option<Vec<Vec<(usize, TokenStyle)>>> {
        let token = lang
            .split(|c: char| c.is_whitespace() || c == ',')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if token.is_empty() {
            return None;
        }
        let scope = self.registry.scope_for_language(&token).or_else(|| {
            let detected = self.languages.detect(&format!("x.{token}"), "");
            self.registry.scope_for_language(detected)
        })?;
        let grammar = self.registry.grammar(scope)?;
        let default_style = self.theme.style(&[]);
        let mut state = grammar.initial_state();
        let mut out = Vec::new();
        for raw in code.split('\n') {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            if line.is_empty() {
                out.push(Vec::new());
                continue;
            }
            if line.len() > edoctsur_syntax::MAX_TOKENIZATION_LINE_LENGTH as usize {
                out.push(vec![(line.len(), default_style)]);
                continue;
            }
            let lt = grammar.tokenize_line(&self.registry, line, &state);
            state = lt.end_state;
            let mut runs: Vec<(usize, TokenStyle)> = Vec::with_capacity(lt.tokens.len().max(1));
            let mut prev = 0usize;
            for (idx, tok) in lt.tokens.iter().enumerate() {
                let start = tok.start.min(line.len()).max(prev);
                let end = lt.tokens.get(idx + 1).map_or(line.len(), |n| n.start.min(line.len()));
                if start > prev {
                    runs.push((start - prev, default_style));
                }
                if end > start {
                    let style = self.theme.style(&tok.scopes);
                    if let Some(last) = runs.last_mut()
                        && last.1 == style
                    {
                        last.0 += end - start;
                    } else {
                        runs.push((end - start, style));
                    }
                    prev = end;
                }
            }
            if prev < line.len() {
                runs.push((line.len() - prev, default_style));
            }
            out.push(runs);
        }
        Some(out)
    }
}

#[derive(Clone)]
pub struct SyntaxGlobal(pub Arc<Syntax>);

impl gpui::Global for SyntaxGlobal {}

/// What one editor knows about its language: grammar, language configuration and the incremental token cache.
pub struct ViewLanguage {
    syntax: Option<Arc<Syntax>>,
    pub id: String,
    pub name: String,
    grammar: Option<Arc<Grammar>>,
    pub config: Option<Arc<LanguageConfig>>,
    cache: TokenCache,
    /// Changes whenever the cache does, so bracket depth checkpoints stay valid.
    rev: u64,
}

fn load_config(path: &Path) -> Option<Arc<LanguageConfig>> {
    let text = std::fs::read_to_string(path).inspect_err(|e| eprintln!("edoctsur: can't read {}: {e}", path.display())).ok()?;
    LanguageConfig::parse(&text).inspect_err(|e| eprintln!("edoctsur: bad language configuration {}: {e}", path.display())).ok().map(Arc::new)
}

impl ViewLanguage {
    /// Detects the language from the file name and first line, loads its grammar and configuration, and gives the configuration to `state`.
    pub fn new(syntax: Option<Arc<Syntax>>, state: &mut EditorState, path: Option<&Path>) -> ViewLanguage {
        let cache = TokenCache::new(state.buffer.line_count());
        let Some(s) = syntax.clone() else {
            return ViewLanguage { syntax, id: "plaintext".into(), name: "Plain Text".into(), grammar: None, config: None, cache, rev: 0 };
        };
        let file = path.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let id = s.languages.detect(&file, &state.buffer.line(0)).to_string();
        Self::with_id(syntax, state, &id)
    }

    /// Loads grammar and configuration for an explicit language id.
    pub fn with_id(syntax: Option<Arc<Syntax>>, state: &mut EditorState, id: &str) -> ViewLanguage {
        let cache = TokenCache::new(state.buffer.line_count());
        let Some(s) = syntax.clone() else {
            let name = if id == "markdown" { "Markdown" } else { id };
            return ViewLanguage { syntax, id: id.into(), name: name.into(), grammar: None, config: None, cache, rev: 0 };
        };
        let grammar = s.registry.scope_for_language(id).and_then(|scope| s.registry.grammar(scope));
        let config = s.languages.configuration(id).and_then(load_config);
        state.set_language(config.clone());
        let name = s.languages.display_name(id).to_string();
        ViewLanguage { id: id.into(), name, syntax, grammar, config, cache, rev: 0 }
    }

    /// Switches to another `Syntax` with the same grammars: the cache holds resolved colours, so it starts over.
    pub fn set_syntax(&mut self, syntax: Arc<Syntax>, buffer: &mut Buffer) {
        buffer.take_line_edits();
        self.cache = TokenCache::new(buffer.line_count());
        self.syntax = Some(syntax);
        self.rev += 1;
    }

    /// Feeds the buffer's changes since the last call to the token cache.
    pub fn sync_edits(&mut self, buffer: &mut Buffer) {
        for (first, removed, inserted) in buffer.take_line_edits() {
            self.cache.on_edit(first, removed, inserted);
            self.rev += 1;
        }
    }

    /// Tokenizes up to `until_line` within the frame budget; false when more is left.
    pub fn tokenize(&mut self, buffer: &Buffer, until_line: u32) -> bool {
        let (Some(s), Some(g)) = (&self.syntax, &self.grammar) else { return true };
        let done = self.cache.tokenize(g, &s.registry, &s.theme, &|l| buffer.line(l), until_line, TOKENIZE_BUDGET);
        if self.cache.tokenized_lines_last_call() > 0 {
            self.rev += 1;
        }
        done
    }

    pub fn tokens(&self, line: u32) -> Option<&[StyledToken]> {
        self.cache.line(line)
    }

    pub fn kinds(&self) -> Kinds<'_> {
        Kinds { cache: &self.cache, rev: self.rev }
    }
}

/// Token kinds (string, comment, regex) for auto-closing and bracket matching.
pub struct Kinds<'a> {
    cache: &'a TokenCache,
    rev: u64,
}

impl TokenKinds for Kinds<'_> {
    fn kind_at(&self, p: Position) -> StandardTokenType {
        self.cache.kind_at(p.line, p.column)
    }

    fn revision(&self) -> Option<u64> {
        Some(self.rev)
    }
}

/// One stretch of a display line: its length in bytes, its style, and whether it is IME composition text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub len: usize,
    pub style: TokenStyle,
    pub marked: bool,
}

/// Splits a display line into runs. Tokens, semantic overlays and the column ranges (UTF-16, on the original line) of
/// brackets and composition text are mapped to display bytes, so tabs and non-ASCII text do not shift them.
/// `tokens` is None for a line not tokenized yet.
pub fn line_runs(
    text: &str,
    display: &Display,
    tokens: Option<&[StyledToken]>,
    semantic: &[(Range<u32>, TokenStyle)],
    default: TokenStyle,
    brackets: &[(Range<u32>, edoctsur_theme::Rgba)],
    marked: &[Range<u32>],
) -> Vec<Run> {
    let at = |col: u32| display.to_display(col_to_byte(text, col));
    let span = |r: &Range<u32>| at(r.start)..at(r.end);
    let starts: Vec<usize> = tokens.unwrap_or_default().iter().map(|t| at(t.start)).collect();
    let semantic_spans: Vec<(Range<usize>, TokenStyle)> = semantic.iter().map(|(r, s)| (span(r), *s)).collect();
    let (brackets, marked): (Vec<_>, Vec<_>) = (brackets.iter().map(|(r, c)| (span(r), *c)).collect(), marked.iter().map(span).collect());
    let mut cuts = vec![0, display.text.len()];
    cuts.extend(&starts);
    cuts.extend(semantic_spans.iter().flat_map(|(r, _)| [r.start, r.end]));
    cuts.extend(brackets.iter().flat_map(|(r, _)| [r.start, r.end]));
    cuts.extend(marked.iter().flat_map(|r| [r.start, r.end]));
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .map(|w| {
            let mut style = match (tokens, starts.partition_point(|s| *s <= w[0])) {
                (Some(t), i) if i > 0 => t[i - 1].style,
                _ => default,
            };
            if let Some((_, s)) = semantic_spans.iter().find(|(r, _)| r.contains(&w[0])) {
                style = *s;
            }
            if let Some((_, c)) = brackets.iter().find(|(r, _)| r.contains(&w[0])) {
                style.foreground = *c;
            }
            Run { len: w[1] - w[0], style, marked: marked.iter().any(|r| r.contains(&w[0])) }
        })
        .collect()
}

type DecodedSemanticToken = (u32, u32, u32, String, Vec<String>);

/// Per-editor semantic highlighting cache and debounced full-token request.
#[derive(Default)]
pub(crate) struct SemanticState {
    raw: Vec<DecodedSemanticToken>,
    by_line: HashMap<u32, Vec<(Range<u32>, TokenStyle)>>,
    requested_version: Option<(DocId, i32)>,
    request: Option<Task<()>>,
}

impl SemanticState {
    pub(crate) fn tokens_for_line(&self, line: u32) -> &[(Range<u32>, TokenStyle)] {
        self.by_line.get(&line).map(Vec::as_slice).unwrap_or(&[])
    }

    pub(crate) fn clear(&mut self) {
        self.raw.clear();
        self.by_line.clear();
        self.requested_version = None;
        self.request = None;
    }
}

fn semantic_tokens_legend(caps: &ServerCapabilities) -> Option<SemanticTokensLegend> {
    let opts = match caps.semantic_tokens_provider.as_ref()? {
        SemanticTokensServerCapabilities::SemanticTokensOptions(o) => o,
        SemanticTokensServerCapabilities::SemanticTokensRegistrationOptions(r) => &r.semantic_tokens_options,
    };
    let full = matches!(
        opts.full,
        Some(SemanticTokensFullOptions::Bool(true) | SemanticTokensFullOptions::Delta { .. })
    );
    full.then(|| opts.legend.clone())
}

fn semantic_highlighting_enabled(cx: &App) -> bool {
    let Some(theme) = cx.try_global::<ThemeGlobal>().map(|g| &g.0) else {
        return false;
    };
    cx.try_global::<SemanticHighlightingSettings>()
        .copied()
        .unwrap_or_default()
        .is_enabled(theme)
}

fn resolve_semantic_lines(
    raw: &[DecodedSemanticToken],
    language: &str,
    theme: &Theme,
    token_theme: &TokenTheme,
) -> HashMap<u32, Vec<(Range<u32>, TokenStyle)>> {
    let mut by_line: HashMap<u32, Vec<(Range<u32>, TokenStyle)>> = HashMap::new();
    for (line, start, len, ty, modifiers) in raw {
        if let Some(style) = semantic::style(theme, token_theme, ty, modifiers, language) {
            by_line
                .entry(*line)
                .or_default()
                .push((*start..start.saturating_add(*len), style));
        }
    }
    by_line
}

struct BegunSemantic {
    stamp: Stamp,
    legend: SemanticTokensLegend,
    reply: Pending<Option<SemanticTokensResult>>,
}

impl EditorView {
    /// Schedules a debounced semantic tokens request when the server is ready, supports full semantic tokens,
    /// semantic highlighting is enabled, and we haven't already requested this document version.
    pub(crate) fn semantic_maybe_schedule(&mut self, cx: &mut Context<Self>) {
        if !semantic_highlighting_enabled(cx) {
            return;
        }
        let (Some(doc), Some(lsp)) = (self.lsp_doc(), cx.try_global::<LanguageServersGlobal>()) else {
            return;
        };
        let Some((_, caps, lsp_version)) = lsp.0.read(cx).server_for(doc) else {
            return;
        };
        if semantic_tokens_legend(&caps).is_none() {
            return;
        }
        if self.semantic.requested_version == Some((doc, lsp_version)) {
            return;
        }
        self.semantic.requested_version = Some((doc, lsp_version));
        self.semantic_schedule(cx);
    }

    /// Drops stale overlays on text edit and debounces a fresh full semantic tokens request (300 ms).
    pub(crate) fn semantic_on_edit(&mut self, cx: &mut Context<Self>) {
        self.semantic.raw.clear();
        self.semantic.by_line.clear();
        self.semantic.requested_version = None;
        if !semantic_highlighting_enabled(cx) {
            self.semantic.request = None;
            return;
        }
        let Some(doc) = self.lsp_doc() else {
            self.semantic.request = None;
            return;
        };
        let has_provider = cx
            .try_global::<LanguageServersGlobal>()
            .and_then(|g| g.0.read(cx).server_for(doc))
            .is_some_and(|(_, caps, _)| semantic_tokens_legend(&caps).is_some());
        if has_provider {
            self.semantic_schedule(cx);
        } else {
            self.semantic.request = None;
        }
    }

    pub(crate) fn semantic_reset(&mut self) {
        self.semantic.clear();
    }

    /// Re-resolves cached semantic tokens after a theme change, or fetches them if semantic highlighting turned on.
    pub(crate) fn semantic_restyle(&mut self, cx: &mut Context<Self>) {
        if !semantic_highlighting_enabled(cx) {
            self.semantic.by_line.clear();
            self.semantic.request = None;
            cx.notify();
            return;
        }
        if !self.semantic.raw.is_empty() {
            if let (Some(theme), Some(syntax)) = (cx.try_global::<ThemeGlobal>(), cx.try_global::<SyntaxGlobal>()) {
                self.semantic.by_line = resolve_semantic_lines(&self.semantic.raw, &self.lang.id, &theme.0, syntax.0.token_theme());
            }
            cx.notify();
        } else {
            self.semantic_maybe_schedule(cx);
        }
    }

    fn semantic_schedule(&mut self, cx: &mut Context<Self>) {
        self.semantic.request = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SEMANTIC_DEBOUNCE_MS))
                .await;
            let Ok(Some(BegunSemantic { stamp, legend, reply })) =
                this.update(cx, |v, cx| v.begin_semantic_tokens(cx))
            else {
                return;
            };
            let reply = reply.await;
            let _ = this.update(cx, |v, cx| v.finish_semantic_tokens(stamp, &legend, reply, cx));
        }));
    }

    fn begin_semantic_tokens(&mut self, cx: &mut Context<Self>) -> Option<BegunSemantic> {
        if !semantic_highlighting_enabled(cx) {
            return None;
        }
        let (doc, path, lsp) = (
            self.lsp_doc()?,
            self.path.as_deref()?,
            cx.try_global::<LanguageServersGlobal>()?.0.clone(),
        );
        lsp.update(cx, |s, _| s.flush(doc));
        let (client, caps, lsp_version) = lsp.read(cx).server_for(doc)?;
        let legend = semantic_tokens_legend(&caps)?;
        self.semantic.requested_version = Some((doc, lsp_version));
        let reply = client.request::<SemanticTokensFullRequest>(SemanticTokensParams {
            text_document: TextDocumentIdentifier { uri: path_to_uri(path) },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        });
        Some(BegunSemantic {
            stamp: Stamp { doc: Some(doc), lsp_version: Some(lsp_version), buf_version: self.state.buffer.version() },
            legend,
            reply,
        })
    }

    fn finish_semantic_tokens(
        &mut self,
        stamp: Stamp,
        legend: &SemanticTokensLegend,
        reply: Result<Option<SemanticTokensResult>, RpcError>,
        cx: &mut Context<Self>,
    ) {
        if !self.is_current(stamp, cx) || !semantic_highlighting_enabled(cx) {
            return;
        }
        let tokens = match reply {
            Ok(Some(SemanticTokensResult::Tokens(t))) => t.data,
            Ok(Some(SemanticTokensResult::Partial(p))) => p.data,
            Ok(None) => Vec::new(),
            Err(_) => return,
        };
        let mut flat = Vec::with_capacity(tokens.len() * 5);
        for t in tokens {
            flat.extend_from_slice(&[
                t.delta_line,
                t.delta_start,
                t.length,
                t.token_type,
                t.token_modifiers_bitset,
            ]);
        }
        self.semantic.raw = semantic::decode(&flat, legend);
        if let (Some(theme), Some(syntax)) = (cx.try_global::<ThemeGlobal>(), cx.try_global::<SyntaxGlobal>()) {
            self.semantic.by_line = resolve_semantic_lines(&self.semantic.raw, &self.lang.id, &theme.0, syntax.0.token_theme());
        } else {
            self.semantic.by_line.clear();
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use edoctsur_syntax::FontStyle;
    use edoctsur_theme::Rgba;

    fn style(r: u8) -> TokenStyle {
        TokenStyle { foreground: Rgba { r, g: 0, b: 0, a: 255 }, font_style: FontStyle::NONE }
    }
    fn token(start: u32, r: u8) -> StyledToken {
        StyledToken { start, style: style(r), kind: StandardTokenType::Other }
    }

    #[test]
    fn token_colours_stay_on_their_text_after_non_ascii_and_tabs() {
        // columns: ế = 1, the emoji = 2 (a surrogate pair), tab = 1 (one space wide here), then "fn x"
        let line = "\u{1ebf}\u{1f600}\tfn x";
        let d = Display::new(line, 4);
        assert_eq!(d.text, "\u{1ebf}\u{1f600} fn x");
        let runs = line_runs(line, &d, Some(&[token(0, 1), token(4, 2), token(6, 1)]), &[], style(9), &[], &[]);
        let got: Vec<(usize, u8)> = runs.iter().map(|r| (r.len, r.style.foreground.r)).collect();
        assert_eq!(got, [(8, 1), (2, 2), (2, 1)]);
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), d.text.len());
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)] // one composition range is the point of the case
    fn untokenized_lines_use_the_default_and_overrides_split_runs() {
        let line = "a(\u{1ebf})";
        let d = Display::new(line, 4);
        let red = Rgba { r: 200, g: 0, b: 0, a: 255 };
        let runs = line_runs(line, &d, None, &[], style(9), &[(1..2, red), (3..4, red)], &[2..3]);
        let got: Vec<(usize, u8, bool)> = runs.iter().map(|r| (r.len, r.style.foreground.r, r.marked)).collect();
        assert_eq!(got, [(1, 9, false), (1, 200, false), (3, 9, true), (1, 200, false)]);
    }

    #[test]
    fn capabilities_advertise_semantic_tokens_full_and_standard_legend() {
        let caps = edoctsur_lsp::client::capabilities();
        let st = caps
            .text_document
            .unwrap()
            .semantic_tokens
            .expect("semantic_tokens capability");
        assert_eq!(st.requests.full, Some(lsp_types::SemanticTokensFullOptions::Bool(true)));
        assert!(st.token_types.contains(&lsp_types::SemanticTokenType::MACRO));
        assert!(st.token_types.contains(&lsp_types::SemanticTokenType::DECORATOR));
        assert!(st.token_modifiers.contains(&lsp_types::SemanticTokenModifier::READONLY));
        assert!(st.token_modifiers.contains(&lsp_types::SemanticTokenModifier::DEFAULT_LIBRARY));
    }

    #[gpui::test]
    fn semantic_overlay_recolours_a_rust_macro_and_drops_stale_results(cx: &mut gpui::TestAppContext) {
        use crate::colors::{ThemeGlobal, hsla};
        use crate::editor_view::EditorView;
        use crate::lsp::test_support::{count_method, wait_until_vcx, with_syntax, write_script};
        use crate::lsp::{LanguageServers, LanguageServersGlobal};
        use edoctsur_editor::{Command, EditorState};
        use gpui::AppContext;
        use serde_json::json;

        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        std::fs::write(&file, "fn main() { println!(\"hi\"); }\n").unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "semantic.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {
                    "semanticTokensProvider": {
                        "legend": {
                            "tokenTypes": ["macro", "string"],
                            "tokenModifiers": []
                        },
                        "full": true
                    }
                }}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                // 1st request (v1): colour `println` (col 12, len 7) as `macro` (idx 0)
                {"expect": "textDocument/semanticTokens/full"},
                {"reply": {"data": [0, 12, 7, 0, 0]}},
                // 2nd request (v2): wait for another edit (`didChange` -> v3) BEFORE replying with stale `string` (idx 1)
                {"expect": "textDocument/semanticTokens/full"},
                {"expect": "textDocument/didChange"},
                {"reply": {"data": [0, 12, 7, 1, 0]}},
                // 3rd request (v3): reply with fresh `macro` (idx 0)
                {"expect": "textDocument/semanticTokens/full"},
                {"reply": {"data": [0, 12, 7, 0, 0]}},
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
                && count_method(&log, "textDocument/didOpen") >= 1
        });

        let color_at = |vcx: &mut gpui::VisualTestContext, byte_off: usize| -> gpui::Hsla {
            view.read_with(vcx, |v, cx| {
                let runs = v.line_text_runs(0, cx);
                let mut pos = 0;
                for r in runs {
                    if byte_off >= pos && byte_off < pos + r.len {
                        return r.color;
                    }
                    pos += r.len;
                }
                panic!("no run at byte {byte_off}");
            })
        };

        let expected_macro = view.read_with(vcx, |_, cx| {
            let theme = &cx.global::<ThemeGlobal>().0;
            let syntax = &cx.global::<SyntaxGlobal>().0;
            hsla(edoctsur_syntax::semantic::style(theme, syntax.token_theme(), "macro", &[], "rust").unwrap().foreground)
        });
        let expected_string = view.read_with(vcx, |_, cx| {
            let theme = &cx.global::<ThemeGlobal>().0;
            let syntax = &cx.global::<SyntaxGlobal>().0;
            hsla(edoctsur_syntax::semantic::style(theme, syntax.token_theme(), "string", &[], "rust").unwrap().foreground)
        });
        assert_ne!(expected_macro, expected_string);

        // TextMate before semantic tokens arrive: `println` does not yet have semantic `macro` colour.
        let before = color_at(vcx, 12);
        assert_ne!(before, expected_macro);

        // Must debounce 300 ms before requesting semantic tokens.
        vcx.background_executor.advance_clock(Duration::from_millis(299));
        vcx.run_until_parked();
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(count_method(&log, "textDocument/semanticTokens/full"), 0);

        vcx.background_executor.advance_clock(Duration::from_millis(1));
        wait_until_vcx(vcx, |vcx| color_at(vcx, 12) == expected_macro);

        // Edit at end of line (v2), wait 300 ms so 2nd semanticTokens/full is sent and held by fake-lsp.
        view.update(vcx, |v, cx| {
            v.reveal_position(Position { line: 0, column: 29 }, cx);
            v.run(Command::Type(" ".into()), cx);
        });
        vcx.run_until_parked();
        vcx.background_executor.advance_clock(Duration::from_millis(300));
        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/semanticTokens/full") == 2);

        // Edit again (v3) while 2nd request is in flight: fake-lsp gets didChange and replies with stale `string`.
        view.update(vcx, |v, cx| v.run(Command::Type(" ".into()), cx));
        vcx.run_until_parked();
        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/didChange") >= 2);
        std::thread::sleep(Duration::from_millis(40));
        vcx.run_until_parked();
        // Stale `string` reply for v2 must be dropped, never colouring `println` as a string.
        assert_ne!(color_at(vcx, 12), expected_string);

        // Advance 300 ms for v3 -> fresh `macro` reply arrives and recolours `println`.
        vcx.background_executor.advance_clock(Duration::from_millis(300));
        wait_until_vcx(vcx, |vcx| color_at(vcx, 12) == expected_macro);

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }
}
