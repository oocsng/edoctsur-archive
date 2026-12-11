//! VS Code TextMate token colour and font-style matching.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use edoctsur_theme::{Rgba, Theme};

/// Bitmask of TextMate font styles (`ITALIC = 1`, `BOLD = 2`, `UNDERLINE = 4`, `STRIKETHROUGH = 8`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct FontStyle(u8);

impl FontStyle {
    pub const NONE: Self = Self(0);
    pub const ITALIC: Self = Self(1);
    pub const BOLD: Self = Self(2);
    pub const UNDERLINE: Self = Self(4);
    pub const STRIKETHROUGH: Self = Self(8);

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & 0x0f)
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Resolved foreground colour and font style for a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenStyle {
    pub foreground: Rgba,
    pub font_style: FontStyle,
}

#[derive(Debug)]
struct CompiledRule {
    /// Ancestor selectors in reverse order (closest parent to leaf first).
    parents_rev: Vec<Box<str>>,
    foreground: Option<Rgba>,
    font_style: Option<FontStyle>,
    order: usize,
}

#[derive(Default, Debug)]
struct TrieNode {
    children: HashMap<Box<str>, TrieNode>,
    /// Rules whose leaf selector terminates at this node, sorted highest priority first.
    rules: Vec<CompiledRule>,
}

/// Compiled TextMate token theme for resolving scope stacks into [`TokenStyle`].
pub struct TokenTheme {
    default_foreground: Rgba,
    default_font_style: FontStyle,
    root: TrieNode,
}

impl TokenTheme {
    /// Compiles the token colour rules from `theme`, using `editor.foreground` as the default foreground.
    pub fn new(theme: &Theme) -> Self {
        Self::with_extra_rules(theme, &[])
    }

    /// Compiles `theme.token_colors()` followed by `extra` customization rules (later rules win on ties).
    pub fn with_extra_rules(theme: &Theme, extra: &[edoctsur_theme::TokenColorRule]) -> Self {
        let mut default_foreground = theme
            .color("editor.foreground")
            .unwrap_or(Rgba { r: 0, g: 0, b: 0, a: 255 });
        let mut default_font_style = FontStyle::NONE;
        let mut root = TrieNode::default();
        let mut next_order = 0usize;

        for rule in theme.token_colors().iter().chain(extra.iter()) {
            let foreground = rule.foreground;
            let font_style = rule.font_style.as_deref().map(parse_font_style);
            if foreground.is_none() && font_style.is_none() {
                continue;
            }

            if rule.scopes.is_empty() {
                if let Some(fg) = foreground {
                    default_foreground = fg;
                }
                if let Some(fs) = font_style {
                    default_font_style = fs;
                }
                continue;
            }

            for raw_scope in &rule.scopes {
                for selector in raw_scope.split(',') {
                    let parts: Vec<&str> = selector.split_ascii_whitespace().collect();
                    let Some((&leaf, parents)) = parts.split_last() else {
                        continue;
                    };
                    if leaf.is_empty() || leaf.split('.').any(str::is_empty) {
                        continue;
                    }
                    if parents.iter().any(|p| p.split('.').any(str::is_empty)) {
                        continue;
                    }

                    let mut node = &mut root;
                    for seg in leaf.split('.') {
                        node = node.children.entry(seg.into()).or_default();
                    }
                    let parents_rev = parents.iter().rev().map(|&p| Box::<str>::from(p)).collect();
                    node.rules.push(CompiledRule {
                        parents_rev,
                        foreground,
                        font_style,
                        order: next_order,
                    });
                    next_order += 1;
                }
            }
        }

        sort_trie(&mut root);
        Self {
            default_foreground,
            default_font_style,
            root,
        }
    }

    /// Resolves `scopes` (outermost to innermost) to its [`TokenStyle`].
    pub fn style(&self, scopes: &[Arc<str>]) -> TokenStyle {
        let (foreground, font_style) = self.match_scopes(scopes);
        TokenStyle {
            foreground: foreground.unwrap_or(self.default_foreground),
            font_style: font_style.unwrap_or(self.default_font_style),
        }
    }

    /// Matches `scopes` against `tokenColors` without falling back to the theme defaults.
    pub(crate) fn match_scopes(&self, scopes: &[Arc<str>]) -> (Option<Rgba>, Option<FontStyle>) {
        let mut foreground: Option<Rgba> = None;
        let mut font_style: Option<FontStyle> = None;

        for depth in (0..scopes.len()).rev() {
            let scope = scopes[depth].as_ref();
            let ancestors = &scopes[..depth];
            match_scope(&self.root, scope.split('.'), ancestors, &mut foreground, &mut font_style);
            if foreground.is_some() && font_style.is_some() {
                break;
            }
        }

        (foreground, font_style)
    }

    pub(crate) fn default_style(&self) -> TokenStyle {
        TokenStyle {
            foreground: self.default_foreground,
            font_style: self.default_font_style,
        }
    }
}

fn match_scope(
    node: &TrieNode,
    mut segments: std::str::Split<'_, char>,
    ancestors: &[Arc<str>],
    foreground: &mut Option<Rgba>,
    font_style: &mut Option<FontStyle>,
) {
    if let Some(seg) = segments.next()
        && let Some(child) = node.children.get(seg)
    {
        match_scope(child, segments, ancestors, foreground, font_style);
        if foreground.is_some() && font_style.is_some() {
            return;
        }
    }

    for rule in &node.rules {
        let needs_fg = foreground.is_none() && rule.foreground.is_some();
        let needs_fs = font_style.is_none() && rule.font_style.is_some();
        if (needs_fg || needs_fs) && parents_match(&rule.parents_rev, ancestors) {
            if foreground.is_none() {
                *foreground = rule.foreground;
            }
            if font_style.is_none() {
                *font_style = rule.font_style;
            }
            if foreground.is_some() && font_style.is_some() {
                return;
            }
        }
    }
}

fn parents_match(parents_rev: &[Box<str>], ancestors: &[Arc<str>]) -> bool {
    if parents_rev.is_empty() {
        return true;
    }
    let mut p_idx = 0;
    for ancestor in ancestors.iter().rev() {
        if scope_matches(ancestor, &parents_rev[p_idx]) {
            p_idx += 1;
            if p_idx == parents_rev.len() {
                return true;
            }
        }
    }
    false
}

fn scope_matches(scope: &str, selector: &str) -> bool {
    scope == selector
        || (scope.len() > selector.len()
            && scope.as_bytes()[selector.len()] == b'.'
            && scope.starts_with(selector))
}

fn sort_trie(node: &mut TrieNode) {
    node.rules.sort_by(compare_rules_best_first);
    for child in node.children.values_mut() {
        sort_trie(child);
    }
}

/// Orders rules sharing the same leaf selector from highest priority to lowest.
fn compare_rules_best_first(a: &CompiledRule, b: &CompiledRule) -> Ordering {
    for (pa, pb) in a.parents_rev.iter().zip(&b.parents_rev) {
        let by_len = pb.len().cmp(&pa.len());
        if by_len != Ordering::Equal {
            return by_len;
        }
        let by_lex = pa.cmp(pb);
        if by_lex != Ordering::Equal {
            return by_lex;
        }
    }
    // More ancestor constraints wins over fewer when the shared suffix is identical.
    let by_count = b.parents_rev.len().cmp(&a.parents_rev.len());
    if by_count != Ordering::Equal {
        return by_count;
    }
    // Later rule in the theme wins on a tie.
    b.order.cmp(&a.order)
}

fn parse_font_style(raw: &str) -> FontStyle {
    let mut style = FontStyle::NONE;
    for part in raw.split_ascii_whitespace() {
        match part {
            "italic" => style = style.union(FontStyle::ITALIC),
            "bold" => style = style.union(FontStyle::BOLD),
            "underline" => style = style.union(FontStyle::UNDERLINE),
            "strikethrough" => style = style.union(FontStyle::STRIKETHROUGH),
            _ => {}
        }
    }
    style
}
