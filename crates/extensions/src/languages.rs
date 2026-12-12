use std::collections::HashMap;
use std::path::{Path, PathBuf};

use regex::Regex;

use crate::LanguageContribution;

const PLAINTEXT_ID: &str = "plaintext";
const PLAINTEXT_NAME: &str = "Plain Text";

struct LanguageInfo {
    id: String,
    display_name: Option<String>,
    configuration: Option<PathBuf>,
}

struct PatternRule {
    tokens: Vec<GlobTok>,
    pattern_len: usize,
    has_slash: bool,
    order: usize,
    lang_id: String,
}

struct ExtensionRule {
    ext: String,
    order: usize,
    lang_id: String,
}

struct FirstLineRule {
    regex: Regex,
    lang_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GlobTok {
    Literal(char),
    AnyNonSlash,
    Star,
    GlobStar,
    GlobStarSlash,
}

/// Maps file names, paths, and first lines to VS Code language ids, display names,
/// and language configuration files.
pub struct LanguageRegistry {
    languages: HashMap<String, LanguageInfo>,
    filenames: HashMap<String, String>,
    patterns: Vec<PatternRule>,
    extensions: Vec<ExtensionRule>,
    first_lines: Vec<FirstLineRule>,
}

impl LanguageRegistry {
    pub fn contains(&self, id: &str) -> bool {
        self.languages.contains_key(id)
    }

    pub fn new(langs: &[LanguageContribution]) -> Self {
        let mut languages = HashMap::new();
        let mut filenames = HashMap::new();
        let mut patterns = Vec::new();
        let mut extensions = Vec::new();
        let mut first_lines = Vec::new();
        let mut order = 0usize;

        // Code-OSS registers plaintext (.txt) before extensions so .txt beats firstLine
        // while any extension registering .txt can still override it.
        languages.insert(
            PLAINTEXT_ID.to_owned(),
            LanguageInfo {
                id: PLAINTEXT_ID.to_owned(),
                display_name: Some(PLAINTEXT_NAME.to_owned()),
                configuration: None,
            },
        );
        extensions.push(ExtensionRule {
            ext: ".txt".to_owned(),
            order,
            lang_id: PLAINTEXT_ID.to_owned(),
        });
        order += 1;

        for lang in langs {
            if lang.id.is_empty() {
                continue;
            }
            let first_alias = lang.aliases.iter().find(|a| !a.is_empty()).cloned();
            let entry = languages
                .entry(lang.id.clone())
                .or_insert_with(|| LanguageInfo {
                    id: lang.id.clone(),
                    display_name: None,
                    configuration: None,
                });
            if first_alias.is_some() {
                entry.display_name = first_alias;
            }
            if lang.configuration.is_some() {
                entry.configuration = lang.configuration.clone();
            }

            for name in &lang.filenames {
                if !name.is_empty() {
                    filenames.insert(name.to_lowercase(), lang.id.clone());
                }
            }

            for pat in &lang.filename_patterns {
                if pat.is_empty() {
                    continue;
                }
                let lower = pat.to_lowercase();
                let has_slash = lower.contains('/');
                let trimmed = if has_slash {
                    lower.strip_prefix('/').unwrap_or(&lower)
                } else {
                    &lower
                };
                patterns.push(PatternRule {
                    tokens: parse_glob(trimmed),
                    pattern_len: pat.len(),
                    has_slash,
                    order,
                    lang_id: lang.id.clone(),
                });
                order += 1;
            }

            for ext in &lang.extensions {
                if ext.is_empty() {
                    continue;
                }
                extensions.push(ExtensionRule {
                    ext: ext.to_lowercase(),
                    order,
                    lang_id: lang.id.clone(),
                });
                order += 1;
            }

            if let Some(raw_re) = lang.first_line.as_deref().filter(|s| !s.is_empty()) {
                let anchored = prepare_first_line_regex(raw_re);
                match Regex::new(&anchored) {
                    Ok(regex) => first_lines.push(FirstLineRule {
                        regex,
                        lang_id: lang.id.clone(),
                    }),
                    Err(e) => {
                        eprintln!(
                            "edoctsur: ignoring invalid firstLine regex for {}: {e}",
                            lang.id
                        );
                    }
                }
            }
        }

        // Longest pattern/extension wins; later registration breaks ties.
        patterns.sort_by(|a, b| {
            b.pattern_len
                .cmp(&a.pattern_len)
                .then_with(|| b.order.cmp(&a.order))
        });
        extensions.sort_by(|a, b| {
            b.ext
                .len()
                .cmp(&a.ext.len())
                .then_with(|| b.order.cmp(&a.order))
        });
        first_lines.reverse();

        Self {
            languages,
            filenames,
            patterns,
            extensions,
            first_lines,
        }
    }

    /// Detects the language id for a file name (or path) and its first line.
    /// Returns `"plaintext"` if nothing matches.
    pub fn detect(&self, file_name: &str, first_line: &str) -> &str {
        let norm_path = file_name.replace('\\', "/");
        let basename = norm_path.rsplit('/').next().unwrap_or("");
        let base_lower = basename.to_lowercase();

        if !base_lower.is_empty()
            && let Some(id) = self.filenames.get(&base_lower)
        {
            return id;
        }

        let path_lower = norm_path
            .strip_prefix('/')
            .unwrap_or(&norm_path)
            .to_lowercase();
        let base_chars: Vec<char> = base_lower.chars().collect();
        let path_chars: Vec<char> = path_lower.chars().collect();

        for rule in &self.patterns {
            let haystack = if rule.has_slash {
                &path_chars
            } else {
                &base_chars
            };
            if !haystack.is_empty() && glob_matches(&rule.tokens, haystack) {
                return &rule.lang_id;
            }
        }

        if !base_lower.is_empty() {
            for rule in &self.extensions {
                if base_lower.ends_with(&rule.ext) {
                    return &rule.lang_id;
                }
            }
        }

        let line = first_line.split(['\r', '\n']).next().unwrap_or("");
        if !line.is_empty() {
            for rule in &self.first_lines {
                if rule.regex.is_match(line) {
                    return &rule.lang_id;
                }
            }
        }

        PLAINTEXT_ID
    }

    /// Returns the first alias for `id`, else `id`; `"Plain Text"` for `"plaintext"`.
    pub fn display_name<'a>(&'a self, id: &'a str) -> &'a str {
        if let Some(info) = self.languages.get(id) {
            if let Some(name) = info.display_name.as_deref() {
                return name;
            }
            return &info.id;
        }
        if id == PLAINTEXT_ID {
            PLAINTEXT_NAME
        } else {
            id
        }
    }

    /// Returns the registered `language-configuration.json` path for `id`, if any.
    pub fn configuration(&self, id: &str) -> Option<&Path> {
        self.languages
            .get(id)
            .and_then(|info| info.configuration.as_deref())
    }
}

fn parse_glob(pattern: &str) -> Vec<GlobTok> {
    let raw: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == '*' && i + 1 < raw.len() && raw[i + 1] == '*' {
            while i < raw.len() && raw[i] == '*' {
                i += 1;
            }
            if i < raw.len() && raw[i] == '/' {
                tokens.push(GlobTok::GlobStarSlash);
                i += 1;
            } else {
                tokens.push(GlobTok::GlobStar);
            }
        } else if raw[i] == '*' {
            tokens.push(GlobTok::Star);
            i += 1;
        } else if raw[i] == '?' {
            tokens.push(GlobTok::AnyNonSlash);
            i += 1;
        } else {
            tokens.push(GlobTok::Literal(raw[i]));
            i += 1;
        }
    }
    tokens
}

fn glob_matches(tokens: &[GlobTok], text: &[char]) -> bool {
    let n = text.len();
    let mut dp = vec![false; n + 1];
    let mut next = vec![false; n + 1];
    dp[0] = true;

    for &tok in tokens {
        next.fill(false);
        match tok {
            GlobTok::Literal(ch) => {
                for j in 0..n {
                    if dp[j] && text[j] == ch {
                        next[j + 1] = true;
                    }
                }
            }
            GlobTok::AnyNonSlash => {
                for j in 0..n {
                    if dp[j] && text[j] != '/' {
                        next[j + 1] = true;
                    }
                }
            }
            GlobTok::Star => {
                next[0] = dp[0];
                for j in 0..n {
                    next[j + 1] = dp[j + 1] || (next[j] && text[j] != '/');
                }
            }
            GlobTok::GlobStar => {
                next[0] = dp[0];
                for j in 0..n {
                    next[j + 1] = dp[j + 1] || next[j];
                }
            }
            GlobTok::GlobStarSlash => {
                let mut seen = false;
                for j in 0..=n {
                    if dp[j] {
                        seen = true;
                        next[j] = true;
                    }
                    if j > 0 && seen && text[j - 1] == '/' {
                        next[j] = true;
                    }
                }
            }
        }
        std::mem::swap(&mut dp, &mut next);
    }

    dp[n]
}

// Rust's `regex` treats `\<`/`\>` as GNU word boundaries; JS RegExp treats them as literals.
fn prepare_first_line_regex(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 1);
    if !raw.starts_with('^') {
        out.push('^');
    }
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('<') => out.push('<'),
                Some('>') => out.push('>'),
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(pat: &str, text: &str) -> bool {
        let tokens = parse_glob(pat);
        let chars: Vec<char> = text.chars().collect();
        glob_matches(&tokens, &chars)
    }

    #[test]
    fn glob_handles_bundled_subset_and_boundaries() {
        assert!(matches("**/.git/config", ".git/config"));
        assert!(matches("**/.git/config", "work/.git/config"));
        assert!(!matches("**/.git/config", "work/not.git/config"));
        assert!(matches("**/.claude/rules/**/*.md", "work/.claude/rules/a.md"));
        assert!(matches(
            "**/.claude/rules/**/*.md",
            "work/.claude/rules/x/y/a.md"
        ));
        assert!(!matches(
            "**/.claude/rules/**/*.md",
            "work/.claude/rules-extra/a.md"
        ));
        assert!(matches(
            "**/user/profiles/*/snippets/*.json",
            "work/user/profiles/p1/snippets/rust.json"
        ));
        assert!(!matches(
            "**/user/profiles/*/snippets/*.json",
            "work/user/profiles/a/b/snippets/rust.json"
        ));
        assert!(matches("*docker*compose*.yml", "docker-compose.yml"));
        assert!(matches("dockerfile.*", "dockerfile.prod"));
        assert!(matches("a?c", "abc"));
        assert!(!matches("a?c", "a/c"));
    }

    #[test]
    fn first_line_regex_normalizes_js_angle_escapes_and_anchors() {
        assert_eq!(prepare_first_line_regex(r"(\<\?xml)"), r"^(<\?xml)");
        assert_eq!(prepare_first_line_regex(r"^a\>b"), r"^a>b");
        assert_eq!(prepare_first_line_regex(r"^\\<tag\>"), r"^\\<tag>");
    }
}
