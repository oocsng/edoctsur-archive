//! Syntax colouring glue: the registries shared by every editor, one language and token cache per view, and the text runs of a line.
use super::text::Display;
use edoctsur_editor::{EditorState, LanguageConfig, TokenKinds, col_to_byte};
use edoctsur_extensions::{Contributions, LanguageRegistry};
use edoctsur_syntax::{Grammar, Registry, StyledToken, TokenCache, TokenStyle, TokenTheme};
use edoctsur_text::{Buffer, Position, StandardTokenType};
use edoctsur_theme::Theme;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Time one frame may spend tokenizing.
const TOKENIZE_BUDGET: Duration = Duration::from_millis(4);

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
        let grammar = s.registry.scope_for_language(&id).and_then(|scope| s.registry.grammar(scope));
        let config = s.languages.configuration(&id).and_then(load_config);
        state.set_language(config.clone());
        let name = s.languages.display_name(&id).to_string();
        ViewLanguage { id, name, syntax, grammar, config, cache, rev: 0 }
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

/// Splits a display line into runs. Tokens and the column ranges (UTF-16, on the original line) of
/// brackets and composition text are mapped to display bytes, so tabs and non-ASCII text do not shift them.
/// `tokens` is None for a line not tokenized yet.
pub fn line_runs(
    text: &str,
    display: &Display,
    tokens: Option<&[StyledToken]>,
    default: TokenStyle,
    brackets: &[(Range<u32>, edoctsur_theme::Rgba)],
    marked: &[Range<u32>],
) -> Vec<Run> {
    let at = |col: u32| display.to_display(col_to_byte(text, col));
    let span = |r: &Range<u32>| at(r.start)..at(r.end);
    let starts: Vec<usize> = tokens.unwrap_or_default().iter().map(|t| at(t.start)).collect();
    let (brackets, marked): (Vec<_>, Vec<_>) = (brackets.iter().map(|(r, c)| (span(r), *c)).collect(), marked.iter().map(span).collect());
    let mut cuts = vec![0, display.text.len()];
    cuts.extend(&starts);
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
            if let Some((_, c)) = brackets.iter().find(|(r, _)| r.contains(&w[0])) {
                style.foreground = *c;
            }
            Run { len: w[1] - w[0], style, marked: marked.iter().any(|r| r.contains(&w[0])) }
        })
        .collect()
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
        let runs = line_runs(line, &d, Some(&[token(0, 1), token(4, 2), token(6, 1)]), style(9), &[], &[]);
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
        let runs = line_runs(line, &d, None, style(9), &[(1..2, red), (3..4, red)], &[2..3]);
        let got: Vec<(usize, u8, bool)> = runs.iter().map(|r| (r.len, r.style.foreground.r, r.marked)).collect();
        assert_eq!(got, [(1, 9, false), (1, 200, false), (3, 9, true), (1, 200, false)]);
    }
}
