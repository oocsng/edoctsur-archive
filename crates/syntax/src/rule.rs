use std::sync::{Arc, OnceLock};

use crate::grammar::GrammarInner;
use crate::regex::CompiledRegex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RuleId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RepoId(pub(crate) u32);

pub(crate) struct LazyRegex {
    pattern: String,
    compiled: OnceLock<CompiledRegex>,
}

impl LazyRegex {
    pub(crate) fn new(pattern: String) -> Self {
        Self {
            pattern,
            compiled: OnceLock::new(),
        }
    }

    pub(crate) fn get(&self, grammar: &GrammarInner) -> &CompiledRegex {
        self.compiled.get_or_init(|| {
            CompiledRegex::compile(&self.pattern, |err| {
                grammar.warn_invalid_regex_once(&self.pattern, err);
            })
        })
    }
}

pub(crate) enum EndPattern {
    Static(LazyRegex),
    Dynamic(String),
    Never,
}

pub(crate) enum WhilePattern {
    Static(LazyRegex),
    Dynamic(String),
}

pub(crate) struct CaptureRule {
    pub(crate) name: Option<String>,
    pub(crate) patterns_rule: Option<RuleId>,
}

pub(crate) enum IncludeTarget {
    SelfRoot,
    BaseRoot,
    LocalRepo {
        name: String,
        repo_chain: Vec<RepoId>,
    },
    External {
        scope: String,
        repo: Option<String>,
    },
}

pub(crate) enum PatternItem {
    Rule(RuleId),
    Include(IncludeTarget),
}

pub(crate) struct Rule {
    pub(crate) kind: RuleKind,
}

pub(crate) enum RuleKind {
    Match {
        pattern: LazyRegex,
        name: Option<String>,
        captures: Vec<(usize, CaptureRule)>,
    },
    BeginEnd {
        begin: LazyRegex,
        end: EndPattern,
        name: Option<String>,
        content_name: Option<String>,
        begin_captures: Vec<(usize, CaptureRule)>,
        end_captures: Vec<(usize, CaptureRule)>,
        patterns: Vec<PatternItem>,
        apply_end_pattern_last: bool,
    },
    BeginWhile {
        begin: LazyRegex,
        while_pattern: WhilePattern,
        name: Option<String>,
        content_name: Option<String>,
        begin_captures: Vec<(usize, CaptureRule)>,
        while_captures: Vec<(usize, CaptureRule)>,
        patterns: Vec<PatternItem>,
    },
    IncludeOnly {
        patterns: Vec<PatternItem>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InjectionPriority {
    Left,
    Default,
    Right,
}

#[derive(Clone, Debug)]
pub(crate) struct InjectionClause {
    pub(crate) priority: InjectionPriority,
    pub(crate) expr: SelectorExpr,
}

pub(crate) struct InjectionRule {
    pub(crate) clauses: Vec<InjectionClause>,
    pub(crate) rule_id: RuleId,
}

#[derive(Clone, Debug)]
pub(crate) enum SelectorExpr {
    Path(Vec<String>),
    Not(Box<SelectorExpr>),
    And(Vec<SelectorExpr>),
    Or(Vec<SelectorExpr>),
}

impl SelectorExpr {
    pub(crate) fn matches(&self, scopes: &[Arc<str>]) -> bool {
        match self {
            SelectorExpr::Path(atoms) => path_matches_scopes(atoms, scopes),
            SelectorExpr::Not(inner) => !inner.matches(scopes),
            SelectorExpr::And(parts) => parts.iter().all(|p| p.matches(scopes)),
            SelectorExpr::Or(parts) => parts.iter().any(|p| p.matches(scopes)),
        }
    }
}

fn path_matches_scopes(atoms: &[String], scopes: &[Arc<str>]) -> bool {
    if atoms.is_empty() {
        return false;
    }
    let mut scope_idx = 0;
    for atom in atoms {
        let mut found = false;
        while scope_idx < scopes.len() {
            let matches = scope_atom_matches(atom, &scopes[scope_idx]);
            scope_idx += 1;
            if matches {
                found = true;
                break;
            }
        }
        if !found {
            return false;
        }
    }
    true
}

fn scope_atom_matches(atom: &str, scope: &str) -> bool {
    if !atom.contains('*') {
        return scope == atom
            || (scope.len() > atom.len()
                && scope.starts_with(atom)
                && scope.as_bytes()[atom.len()] == b'.');
    }
    let mut atom_segs = atom.split('.');
    let mut scope_segs = scope.split('.');
    for a in atom_segs.by_ref() {
        let Some(s) = scope_segs.next() else {
            return false;
        };
        if a != "*" && a != s {
            return false;
        }
    }
    true
}

/// Parses a TextMate injection selector string into top-level priority-tagged clauses.
/// Invalid or empty clauses are skipped without panicking.
pub(crate) fn parse_selector_clauses(raw: &str) -> Vec<InjectionClause> {
    let mut out = Vec::new();
    for part in split_top_level_commas(raw) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (priority, rest) = strip_priority_prefix(trimmed);
        let tokens = lex_selector(rest);
        let mut parser = SelectorParser { tokens: &tokens, pos: 0 };
        if let Some(expr) = parser.parse_or() {
            out.push(InjectionClause { priority, expr });
        }
    }
    out
}

fn split_top_level_commas(raw: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth: usize = 0;
    let mut start = 0;
    for (idx, ch) in raw.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&raw[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&raw[start..]);
    parts
}

fn strip_priority_prefix(s: &str) -> (InjectionPriority, &str) {
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        match bytes[0] {
            b'L' => return (InjectionPriority::Left, s[2..].trim_start()),
            b'R' => return (InjectionPriority::Right, s[2..].trim_start()),
            b'B' => return (InjectionPriority::Default, s[2..].trim_start()),
            _ => {}
        }
    }
    (InjectionPriority::Default, s)
}

#[derive(Debug, PartialEq, Eq)]
enum SelToken<'a> {
    LParen,
    RParen,
    Or,
    And,
    Minus,
    Scope(&'a str),
}

fn lex_selector(s: &str) -> Vec<SelToken<'_>> {
    let mut tokens = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'(' => {
                tokens.push(SelToken::LParen);
                i += 1;
            }
            b')' => {
                tokens.push(SelToken::RParen);
                i += 1;
            }
            b',' | b'|' => {
                tokens.push(SelToken::Or);
                i += 1;
            }
            b'&' => {
                tokens.push(SelToken::And);
                i += 1;
            }
            b'-' => {
                tokens.push(SelToken::Minus);
                i += 1;
            }
            _ => {
                // Ignore any nested priority prefix (`L:`, `R:`, `B:`) inside groups.
                if i + 1 < bytes.len()
                    && bytes[i + 1] == b':'
                    && matches!(b, b'L' | b'R' | b'B')
                {
                    i += 2;
                    continue;
                }
                let start = i;
                while i < bytes.len() {
                    let c = bytes[i];
                    if c.is_ascii_whitespace() || matches!(c, b'(' | b')' | b',' | b'|' | b'&') {
                        break;
                    }
                    if c == b'-'
                        && (i + 1 >= bytes.len()
                            || bytes[i + 1].is_ascii_whitespace()
                            || bytes[i + 1] == b'(')
                    {
                        break;
                    }
                    i += 1;
                }
                if i > start {
                    tokens.push(SelToken::Scope(&s[start..i]));
                }
            }
        }
    }
    tokens
}

struct SelectorParser<'a> {
    tokens: &'a [SelToken<'a>],
    pos: usize,
}

impl<'a> SelectorParser<'a> {
    fn peek(&self) -> Option<&SelToken<'a>> {
        self.tokens.get(self.pos)
    }

    fn parse_or(&mut self) -> Option<SelectorExpr> {
        let first = self.parse_diff()?;
        let mut parts = vec![first];
        while matches!(self.peek(), Some(SelToken::Or)) {
            self.pos += 1;
            if let Some(next) = self.parse_diff() {
                parts.push(next);
            }
        }
        Some(if parts.len() == 1 {
            parts.pop().unwrap()
        } else {
            SelectorExpr::Or(parts)
        })
    }

    fn parse_diff(&mut self) -> Option<SelectorExpr> {
        let first = self.parse_and()?;
        let mut parts = vec![first];
        while matches!(self.peek(), Some(SelToken::Minus)) {
            self.pos += 1;
            let rhs = self.parse_and()?;
            parts.push(SelectorExpr::Not(Box::new(rhs)));
        }
        Some(if parts.len() == 1 {
            parts.pop().unwrap()
        } else {
            SelectorExpr::And(parts)
        })
    }

    fn parse_and(&mut self) -> Option<SelectorExpr> {
        let first = self.parse_unary()?;
        let mut parts = vec![first];
        while matches!(self.peek(), Some(SelToken::And)) {
            self.pos += 1;
            let rhs = self.parse_unary()?;
            parts.push(rhs);
        }
        Some(if parts.len() == 1 {
            parts.pop().unwrap()
        } else {
            SelectorExpr::And(parts)
        })
    }

    fn parse_unary(&mut self) -> Option<SelectorExpr> {
        match self.peek()? {
            SelToken::Minus => {
                self.pos += 1;
                let inner = self.parse_unary()?;
                Some(SelectorExpr::Not(Box::new(inner)))
            }
            SelToken::LParen => {
                self.pos += 1;
                let inner = self.parse_or()?;
                if matches!(self.peek(), Some(SelToken::RParen)) {
                    self.pos += 1;
                }
                Some(inner)
            }
            SelToken::Scope(_) => {
                let mut atoms = Vec::new();
                while let Some(SelToken::Scope(s)) = self.peek() {
                    atoms.push((*s).to_owned());
                    self.pos += 1;
                }
                Some(SelectorExpr::Path(atoms))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scopes(list: &[&str]) -> Vec<Arc<str>> {
        list.iter().map(|s| Arc::from(*s)).collect()
    }

    #[test]
    fn selector_matches_paths_exclusions_alternatives_parens_and_priorities() {
        let raw = "text.html.php - (meta.embedded | meta.tag), \
                   L:((text.html.php meta.tag) - (meta.embedded.block.php | meta.embedded.line.php)), \
                   R:text.html - (comment.block, meta.tag.*.*.html)";
        let clauses = parse_selector_clauses(raw);
        assert_eq!(clauses.len(), 3);
        assert_eq!(clauses[0].priority, InjectionPriority::Default);
        assert_eq!(clauses[1].priority, InjectionPriority::Left);
        assert_eq!(clauses[2].priority, InjectionPriority::Right);

        let plain_php = scopes(&["text.html.php"]);
        assert!(clauses[0].expr.matches(&plain_php));
        assert!(!clauses[1].expr.matches(&plain_php));
        assert!(clauses[2].expr.matches(&plain_php));

        let in_tag = scopes(&["text.html.php", "meta.tag.inline.a.html"]);
        assert!(!clauses[0].expr.matches(&in_tag));
        assert!(clauses[1].expr.matches(&in_tag));
        assert!(!clauses[2].expr.matches(&in_tag));

        let in_tag_php = scopes(&[
            "text.html.php",
            "meta.tag.inline.a.html",
            "meta.embedded.block.php",
        ]);
        assert!(!clauses[1].expr.matches(&in_tag_php));
    }

    #[test]
    fn selector_handles_hyphenated_scopes_and_malformed_input() {
        let clauses = parse_selector_clauses("L:comment.line.double-slash - meta.non-matching");
        assert_eq!(clauses.len(), 1);
        assert!(clauses[0].expr.matches(&scopes(&["comment.line.double-slash.cs"])));
        assert!(!clauses[0].expr.matches(&scopes(&[
            "comment.line.double-slash.cs",
            "meta.non-matching.foo",
        ])));
        assert!(!clauses[0].expr.matches(&scopes(&["comment.line.double-slashx"])));

        // Malformed selectors never panic.
        assert!(parse_selector_clauses("").is_empty());
        assert!(parse_selector_clauses("(((").is_empty());
        assert!(parse_selector_clauses("L: - )").is_empty());
    }
}
