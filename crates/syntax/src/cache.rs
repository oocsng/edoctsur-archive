//! Incremental per-line token cache with time-sliced tokenization.

use std::sync::Arc;
use std::time::{Duration, Instant};

use edoctsur_text::StandardTokenType;

use crate::grammar::{Grammar, Registry};
use crate::state::StateStack;
use crate::theme::{TokenStyle, TokenTheme};
use crate::tokenizer::Token;

/// Lines longer than this many UTF-16 code units are not tokenized (VS Code default).
pub const MAX_TOKENIZATION_LINE_LENGTH: u32 = 20_000;

/// A styled token on a single line, indexed by UTF-16 column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StyledToken {
    pub start: u32,
    pub style: TokenStyle,
    pub kind: StandardTokenType,
}

#[derive(Clone, Default)]
struct LineEntry {
    tokens: Option<Arc<[StyledToken]>>,
    start_state: Option<StateStack>,
}

/// Per-line incremental syntax token cache.
pub struct TokenCache {
    entries: Vec<LineEntry>,
    doc_end_state: Option<StateStack>,
    first_invalid: usize,
    must_reach: usize,
    tokenized_last_call: u32,
}

impl TokenCache {
    pub fn new(line_count: u32) -> Self {
        let len = line_count as usize;
        Self {
            entries: vec![LineEntry::default(); len],
            doc_end_state: None,
            first_invalid: 0,
            must_reach: len,
            tokenized_last_call: 0,
        }
    }

    pub fn on_edit(&mut self, first_line: u32, removed_lines: u32, inserted_lines: u32) {
        let old_len = self.entries.len();
        let first = (first_line as usize).min(old_len);
        let removed = (removed_lines as usize).min(old_len - first);
        let inserted = inserted_lines as usize;

        let preserved_start = if first < old_len {
            self.entries[first].start_state.clone()
        } else {
            self.doc_end_state.clone()
        };

        if first + removed == old_len {
            self.doc_end_state = None;
        }

        self.entries.splice(
            first..first + removed,
            std::iter::repeat_with(LineEntry::default).take(inserted),
        );

        let dirty_end = if removed == 0 || inserted == 0 {
            // In-place line edit (0, 0), line split (0, k), or line join (k, 0) also modifies the
            // line immediately at `first + inserted`.
            let tail = first + inserted;
            if let Some(entry) = self.entries.get_mut(tail) {
                entry.tokens = None;
                entry.start_state = None;
            }
            (tail + 1).min(self.entries.len())
        } else {
            first + inserted
        };

        if let Some(entry) = self.entries.get_mut(first) {
            entry.start_state = preserved_start;
        }

        self.first_invalid = self.first_invalid.min(first).min(self.entries.len());
        let shifted_must_reach = if self.must_reach <= first {
            self.must_reach
        } else if self.must_reach <= first + removed {
            first + inserted
        } else {
            self.must_reach - removed + inserted
        };
        self.must_reach = shifted_must_reach.max(dirty_end).min(self.entries.len());
    }

    pub fn tokenize(
        &mut self,
        grammar: &Grammar,
        reg: &Registry,
        theme: &TokenTheme,
        line: &dyn Fn(u32) -> String,
        until_line: u32,
        budget: Duration,
    ) -> bool {
        self.tokenized_last_call = 0;
        let n = self.entries.len();
        let target_end = (until_line as usize).saturating_add(1).min(n);
        if self.first_invalid >= target_end {
            return true;
        }

        let mut i = self.first_invalid;
        while i > 0 && self.entries[i].start_state.is_none() {
            i -= 1;
        }
        self.first_invalid = i;

        let started = Instant::now();
        let default_style = theme.style(&[]);

        while i < target_end {
            let start_state = if i == 0 {
                let init = grammar.initial_state();
                if self.entries[0].start_state.is_none() {
                    self.entries[0].start_state = Some(init.clone());
                }
                init
            } else {
                self.entries[i]
                    .start_state
                    .clone()
                    .unwrap_or_else(|| grammar.initial_state())
            };

            let text = line(i as u32);
            let (styled, end_state) = if exceeds_max_utf16_len(&text, MAX_TOKENIZATION_LINE_LENGTH)
            {
                let fallback: Arc<[StyledToken]> = Arc::from([StyledToken {
                    start: 0,
                    style: default_style,
                    kind: StandardTokenType::Other,
                }]);
                (fallback, start_state)
            } else {
                let line_tokens = grammar.tokenize_line(reg, &text, &start_state);
                let styled = build_styled_tokens(&text, &line_tokens.tokens, theme, default_style);
                (styled, line_tokens.end_state)
            };

            self.entries[i].tokens = Some(styled);
            self.tokenized_last_call += 1;
            i += 1;
            self.first_invalid = i;

            if i < n {
                let converged = self.entries[i].tokens.is_some()
                    && self.entries[i].start_state.as_ref() == Some(&end_state);
                if converged {
                    while i < self.must_reach && self.entries[i].tokens.is_some() {
                        i += 1;
                    }
                    if i >= self.must_reach {
                        self.first_invalid = n;
                        self.must_reach = 0;
                        break;
                    }
                    self.first_invalid = i;
                } else {
                    self.entries[i].start_state = Some(end_state);
                    // Keep `tokens` consistent with `start_state` so convergence cannot match stale tokens.
                    self.entries[i].tokens = None;
                    self.must_reach = self.must_reach.max(i + 1);
                }
            } else {
                self.doc_end_state = Some(end_state);
                self.must_reach = 0;
                break;
            }

            if i < target_end && started.elapsed() >= budget {
                break;
            }
        }

        self.first_invalid >= target_end
    }

    pub fn line(&self, n: u32) -> Option<&[StyledToken]> {
        self.entries
            .get(n as usize)
            .and_then(|entry| entry.tokens.as_deref())
    }

    pub fn kind_at(&self, line: u32, column: u32) -> StandardTokenType {
        let Some(tokens) = self.line(line) else {
            return StandardTokenType::Other;
        };
        let idx = tokens.partition_point(|tok| tok.start <= column);
        if idx == 0 {
            StandardTokenType::Other
        } else {
            tokens[idx - 1].kind
        }
    }

    pub fn tokenized_lines_last_call(&self) -> u32 {
        self.tokenized_last_call
    }
}

fn build_styled_tokens(
    text: &str,
    tokens: &[Token],
    theme: &TokenTheme,
    default_style: TokenStyle,
) -> Arc<[StyledToken]> {
    let mut out: Vec<StyledToken> = Vec::with_capacity(tokens.len().max(1));
    let mut prev_byte = 0usize;
    let mut utf16_col = 0u32;

    for tok in tokens {
        let byte_start = tok.start.min(text.len());
        if byte_start > prev_byte {
            utf16_col += utf16_len(&text[prev_byte..byte_start]);
            prev_byte = byte_start;
        }
        let style = theme.style(&tok.scopes);
        let kind = standard_token_type(&tok.scopes);
        if let Some(last) = out.last_mut() {
            if last.start == utf16_col {
                last.style = style;
                last.kind = kind;
                continue;
            }
            if last.style == style && last.kind == kind {
                continue;
            }
        }
        out.push(StyledToken {
            start: utf16_col,
            style,
            kind,
        });
    }

    if out.is_empty() {
        out.push(StyledToken {
            start: 0,
            style: default_style,
            kind: StandardTokenType::Other,
        });
    }

    Arc::from(out)
}

fn utf16_len(s: &str) -> u32 {
    if s.is_ascii() {
        s.len() as u32
    } else {
        s.chars().map(|c| c.len_utf16() as u32).sum()
    }
}

fn exceeds_max_utf16_len(s: &str, max_utf16: u32) -> bool {
    let max = max_utf16 as usize;
    if s.len() <= max {
        return false;
    }
    if s.len() > max.saturating_mul(3) {
        return true;
    }
    let mut count = 0usize;
    for ch in s.chars() {
        count += ch.len_utf16();
        if count > max {
            return true;
        }
    }
    false
}

/// Derives `StandardTokenType` from a TextMate scope stack the way `vscode-textmate` does:
/// the innermost scope matching `\b(comment|string|regex|meta\.embedded)\b` wins,
/// with `meta.embedded` resetting to `Other`.
pub(crate) fn standard_token_type(scopes: &[Arc<str>]) -> StandardTokenType {
    for scope in scopes.iter().rev() {
        if let Some(kind) = scope_token_type(scope) {
            return kind;
        }
    }
    StandardTokenType::Other
}

fn scope_token_type(scope: &str) -> Option<StandardTokenType> {
    let bytes = scope.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if i == 0 || !is_word_byte(bytes[i - 1]) {
            let rest = &bytes[i..];
            let matched = match bytes[i] {
                b'c' if starts_with_word(rest, b"comment") => Some(StandardTokenType::Comment),
                b's' if starts_with_word(rest, b"string") => Some(StandardTokenType::String),
                b'r' if starts_with_word(rest, b"regex") => Some(StandardTokenType::RegEx),
                b'm' if starts_with_word(rest, b"meta.embedded") => Some(StandardTokenType::Other),
                _ => None,
            };
            if matched.is_some() {
                return matched;
            }
        }
        i += 1;
    }
    None
}

fn starts_with_word(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.starts_with(needle)
        && (haystack.len() == needle.len() || !is_word_byte(haystack[needle.len()]))
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, OnceLock};
    use std::time::{Duration, Instant};

    use edoctsur_extensions::{contributions, scan};
    use edoctsur_text::StandardTokenType;
    use edoctsur_theme::Theme;

    use super::{MAX_TOKENIZATION_LINE_LENGTH, TokenCache, standard_token_type};
    use crate::{Grammar, Registry, TokenTheme};

    struct RustFixtureEnv {
        reg: Registry,
        rust_grammar: Arc<Grammar>,
        theme: TokenTheme,
    }

    fn rust_env() -> &'static RustFixtureEnv {
        static ENV: OnceLock<RustFixtureEnv> = OnceLock::new();
        ENV.get_or_init(|| {
            let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let repo_root = manifest_dir
                .parent()
                .and_then(Path::parent)
                .expect("crates/syntax lives two levels below repo root");
            let ext_dir = repo_root.join("assets").join("extensions");
            let (exts, warnings) = scan(&[(ext_dir, true)]);
            assert!(warnings.is_empty(), "unexpected scan warnings: {warnings:?}");
            let contribs = contributions(&exts);
            let reg = Registry::new(&contribs.grammars);
            let rust_grammar = reg
                .grammar("source.rust")
                .expect("bundled source.rust grammar");
            let theme_contrib = contribs
                .themes
                .iter()
                .find(|t| t.path.file_stem() == Some(OsStr::new("2026-dark")))
                .expect("bundled 2026-dark theme");
            let loaded = Theme::load(&theme_contrib.path, &theme_contrib.ui_theme)
                .expect("load 2026-dark theme");
            let theme = TokenTheme::new(&loaded);
            RustFixtureEnv {
                reg,
                rust_grammar,
                theme,
            }
        })
    }

    fn generate_rust_lines(line_count: usize) -> Vec<String> {
        const SNIPPET: [&str; 5] = [
            "fn compute(value: usize) -> usize {",
            "    let doubled = value * 2;",
            "    // keep result bounded",
            "    doubled + 1",
            "}",
        ];
        (0..line_count)
            .map(|i| SNIPPET[i % SNIPPET.len()].to_owned())
            .collect()
    }

    fn scopes(list: &[&str]) -> Vec<Arc<str>> {
        list.iter().map(|&s| Arc::<str>::from(s)).collect()
    }

    #[test]
    fn standard_token_type_matches_vscode_textmate() {
        let env = rust_env();
        let rust_comment_tokens = env.rust_grammar.tokenize_line(
            &env.reg,
            "// rust comment",
            &env.rust_grammar.initial_state(),
        );
        assert_eq!(
            standard_token_type(&rust_comment_tokens.tokens[0].scopes),
            StandardTokenType::Comment
        );

        // Real scopes from colorize goldens: JS block comment (test_js.json).
        assert_eq!(
            standard_token_type(&scopes(&[
                "source.js",
                "comment.block.js",
                "punctuation.definition.comment.js",
            ])),
            StandardTokenType::Comment
        );

        // Real scopes from colorize goldens: JS string (test_js.json).
        assert_eq!(
            standard_token_type(&scopes(&[
                "source.js",
                "meta.var.expr.js",
                "string.quoted.single.js",
            ])),
            StandardTokenType::String
        );

        // Real scopes from colorize goldens: JS/TS regex literal (test_regexp.ts.json).
        // vscode-textmate's /\b(comment|string|regex|meta\.embedded)\b/ matches `string`
        // on `string.regexp.*` and `RegEx` on word-bounded `regex`.
        assert_eq!(
            standard_token_type(&scopes(&[
                "source.ts",
                "meta.var.expr.ts",
                "string.regexp.ts",
                "constant.character.escape.backslash.regexp",
            ])),
            StandardTokenType::String
        );
        assert_eq!(
            standard_token_type(&scopes(&["source.js", "meta.regex.js"])),
            StandardTokenType::RegEx
        );

        // Real scopes from colorize goldens: HTML-embedded script (test-embedding_html.json).
        assert_eq!(
            standard_token_type(&scopes(&[
                "text.html.derivative",
                "meta.embedded.block.html",
                "source.js",
                "meta.function-call.js",
                "variable.other.object.js",
            ])),
            StandardTokenType::Other
        );
        // String inside HTML-embedded script still resolves to String.
        assert_eq!(
            standard_token_type(&scopes(&[
                "text.html.derivative",
                "meta.embedded.block.html",
                "source.js",
                "string.quoted.single.js",
            ])),
            StandardTokenType::String
        );

        // Real scopes from colorize goldens: JS/TS template expression resets outer string (test-strings_ts.json).
        assert_eq!(
            standard_token_type(&scopes(&[
                "source.ts",
                "meta.var.expr.ts",
                "string.template.ts",
                "meta.template.expression.ts",
                "meta.embedded.line.ts",
                "variable.other.readwrite.ts",
            ])),
            StandardTokenType::Other
        );
    }

    #[test]
    fn edit_retokenizes_only_until_state_converges() {
        let env = rust_env();
        let mut lines = generate_rust_lines(100_000);
        let mut cache = TokenCache::new(lines.len() as u32);

        let done = cache.tokenize(
            &env.rust_grammar,
            &env.reg,
            &env.theme,
            &|i| lines[i as usize].clone(),
            (lines.len() - 1) as u32,
            Duration::from_secs(60),
        );
        assert!(done, "initial full tokenization should finish");
        assert_eq!(cache.tokenized_lines_last_call(), 100_000);

        // Rename an identifier on line 50 without changing multiline state.
        lines[50] = "fn renamed_compute(value: usize) -> usize {".to_owned();
        cache.on_edit(50, 0, 0);

        let done = cache.tokenize(
            &env.rust_grammar,
            &env.reg,
            &env.theme,
            &|i| lines[i as usize].clone(),
            (lines.len() - 1) as u32,
            Duration::from_secs(60),
        );
        assert!(done);
        assert!(
            cache.tokenized_lines_last_call() <= 3,
            "expected <= 3 retokenized lines, got {}",
            cache.tokenized_lines_last_call()
        );
    }

    #[test]
    fn opening_a_block_comment_invalidates_following_lines() {
        let env = rust_env();
        let mut lines = generate_rust_lines(200);
        let mut cache = TokenCache::new(lines.len() as u32);

        let done = cache.tokenize(
            &env.rust_grammar,
            &env.reg,
            &env.theme,
            &|i| lines[i as usize].clone(),
            (lines.len() - 1) as u32,
            Duration::from_secs(10),
        );
        assert!(done);
        assert_eq!(cache.kind_at(60, 0), StandardTokenType::Other);

        // Open an unclosed block comment on line 50.
        lines[50] = "/* fn compute(value: usize) -> usize {".to_owned();
        cache.on_edit(50, 0, 0);

        let done = cache.tokenize(
            &env.rust_grammar,
            &env.reg,
            &env.theme,
            &|i| lines[i as usize].clone(),
            (lines.len() - 1) as u32,
            Duration::from_secs(10),
        );
        assert!(done);
        assert_eq!(cache.kind_at(60, 0), StandardTokenType::Comment);
    }

    #[test]
    fn budget_is_respected() {
        let env = rust_env();
        let lines = generate_rust_lines(100_000);
        let mut cache = TokenCache::new(lines.len() as u32);
        let last = (lines.len() - 1) as u32;

        let first_done = cache.tokenize(
            &env.rust_grammar,
            &env.reg,
            &env.theme,
            &|i| lines[i as usize].clone(),
            last,
            Duration::from_millis(1),
        );
        assert!(!first_done, "1 ms budget on 100k lines must return false");
        let first_batch = cache.tokenized_lines_last_call();
        assert!(first_batch > 0);
        assert!(first_batch < 100_000);

        let second_done = cache.tokenize(
            &env.rust_grammar,
            &env.reg,
            &env.theme,
            &|i| lines[i as usize].clone(),
            last,
            Duration::from_millis(1),
        );
        assert!(cache.tokenized_lines_last_call() > 0);

        if !second_done {
            let final_done = cache.tokenize(
                &env.rust_grammar,
                &env.reg,
                &env.theme,
                &|i| lines[i as usize].clone(),
                last,
                Duration::from_secs(120),
            );
            assert!(final_done, "subsequent call with generous budget must finish");
        }
        assert!(cache.line(last).is_some());
    }

    #[test]
    fn max_line_length_counts_utf16_units() {
        use super::exceeds_max_utf16_len;

        let limit = MAX_TOKENIZATION_LINE_LENGTH;
        let limit_usize = limit as usize;
        assert!(!exceeds_max_utf16_len(&"a".repeat(limit_usize), limit));
        assert!(exceeds_max_utf16_len(&"a".repeat(limit_usize + 1), limit));
        // 2-byte UTF-8, 1 UTF-16 unit each.
        assert!(!exceeds_max_utf16_len(&"é".repeat(limit_usize), limit));
        assert!(exceeds_max_utf16_len(&"é".repeat(limit_usize + 1), limit));
        // 3-byte UTF-8, 1 UTF-16 unit each (hits the exact 3x byte bound).
        assert!(!exceeds_max_utf16_len(&"ế".repeat(limit_usize), limit));
        assert!(exceeds_max_utf16_len(&"ế".repeat(limit_usize + 1), limit));
        // 4-byte UTF-8, 2 UTF-16 units (surrogate pair) each.
        assert!(!exceeds_max_utf16_len(&"🦀".repeat(limit_usize / 2), limit));
        assert!(exceeds_max_utf16_len(
            &"🦀".repeat(limit_usize / 2 + 1),
            limit
        ));
    }

    #[test]
    fn huge_line_is_not_tokenized() {
        let env = rust_env();
        let huge = "a".repeat(1_024 * 1_024);
        assert!(huge.len() as u32 > MAX_TOKENIZATION_LINE_LENGTH);
        let lines = ["/* open comment".to_owned(), huge, "still comment */".to_owned()];
        let mut cache = TokenCache::new(lines.len() as u32);

        let start = Instant::now();
        let done = cache.tokenize(
            &env.rust_grammar,
            &env.reg,
            &env.theme,
            &|i| lines[i as usize].clone(),
            2,
            Duration::from_secs(5),
        );
        let elapsed = start.elapsed();

        assert!(done);
        assert!(
            elapsed < Duration::from_millis(200),
            "huge line took too long: {elapsed:?}"
        );
        let huge_tokens = cache.line(1).expect("huge line should have fallback token");
        assert_eq!(huge_tokens.len(), 1);
        assert_eq!(huge_tokens[0].start, 0);
        assert_eq!(huge_tokens[0].kind, StandardTokenType::Other);
        assert_eq!(huge_tokens[0].style, env.theme.style(&[]));
        // State must carry through unchanged from line 0 to line 2.
        assert_eq!(cache.kind_at(2, 0), StandardTokenType::Comment);
    }

    #[test]
    fn columns_are_utf16() {
        let env = rust_env();
        let lines = ["let tiếng = \"🦀\";".to_owned()];
        let mut cache = TokenCache::new(1);

        let done = cache.tokenize(
            &env.rust_grammar,
            &env.reg,
            &env.theme,
            &|i| lines[i as usize].clone(),
            0,
            Duration::from_secs(5),
        );
        assert!(done);

        let tokens = cache.line(0).expect("line 0 tokenized");
        let string_tok = tokens
            .iter()
            .find(|t| t.kind == StandardTokenType::String)
            .expect("expected a String token");
        assert_eq!(string_tok.start, 12);
        assert_eq!(cache.kind_at(0, 11), StandardTokenType::Other);
        assert_eq!(cache.kind_at(0, 12), StandardTokenType::String);
        // "🦀" takes 2 UTF-16 code units (cols 13..15), closing quote is col 15, `;` is col 16.
        assert_eq!(cache.kind_at(0, 15), StandardTokenType::String);
        assert_eq!(cache.kind_at(0, 16), StandardTokenType::Other);
    }

    #[test]
    fn splice_and_multiple_edits_stay_accurate() {
        let env = rust_env();
        let mut lines = generate_rust_lines(30);
        let mut cache = TokenCache::new(lines.len() as u32);
        assert!(cache.tokenize(
            &env.rust_grammar,
            &env.reg,
            &env.theme,
            &|i| lines[i as usize].clone(),
            (lines.len() - 1) as u32,
            Duration::from_secs(5),
        ));

        // Insert a new line at index 5 (splitting line 5) and edit line 20 before retokenizing.
        lines.insert(5, "/* inserted block".to_owned());
        cache.on_edit(5, 0, 1);
        lines[20] = "*/ let after = \"ok\";".to_owned();
        cache.on_edit(20, 0, 0);

        assert!(cache.tokenize(
            &env.rust_grammar,
            &env.reg,
            &env.theme,
            &|i| lines[i as usize].clone(),
            (lines.len() - 1) as u32,
            Duration::from_secs(5),
        ));
        assert_eq!(cache.kind_at(10, 0), StandardTokenType::Comment);
        assert_eq!(cache.kind_at(21, 0), StandardTokenType::Other);

        // Now delete the block comment opener line 5.
        lines.remove(5);
        cache.on_edit(5, 1, 0);
        // Also remove the stray `*/` on what is now line 19.
        lines[19] = "let after = \"ok\";".to_owned();
        cache.on_edit(19, 0, 0);

        assert!(cache.tokenize(
            &env.rust_grammar,
            &env.reg,
            &env.theme,
            &|i| lines[i as usize].clone(),
            (lines.len() - 1) as u32,
            Duration::from_secs(5),
        ));
        assert_eq!(cache.kind_at(10, 0), StandardTokenType::Other);
        assert_eq!(cache.kind_at(19, 12), StandardTokenType::String);
    }
}
