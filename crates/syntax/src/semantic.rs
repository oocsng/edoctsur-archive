//! LSP semantic token decoding and theme style resolution.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use crate::theme::{FontStyle, TokenStyle, TokenTheme};
use edoctsur_theme::{Rgba, SemanticTokenStyle, Theme};
use serde_json::Value;

/// Decodes LSP relative-encoded semantic token integers into `(line, start, len, type, modifiers)`.
pub fn decode(
    data: &[u32],
    legend: &lsp_types::SemanticTokensLegend,
) -> Vec<(u32, u32, u32, String, Vec<String>)> {
    let mut out = Vec::with_capacity(data.len() / 5);
    let mut line = 0u32;
    let mut start = 0u32;

    for &[delta_line, delta_start, len, ty_idx, mod_bits] in data.as_chunks::<5>().0 {
        line = line.saturating_add(delta_line);
        start = if delta_line > 0 {
            delta_start
        } else {
            start.saturating_add(delta_start)
        };
        if len == 0 {
            continue;
        }
        let Some(ty) = legend.token_types.get(ty_idx as usize) else {
            continue;
        };
        let mut modifiers = Vec::new();
        if mod_bits != 0 {
            for (bit, m) in legend.token_modifiers.iter().enumerate() {
                if bit >= 32 {
                    break;
                }
                if (mod_bits & (1u32 << bit)) != 0 {
                    modifiers.push(m.as_str().to_string());
                }
            }
        }
        out.push((line, start, len, ty.as_str().to_string(), modifiers));
    }

    out
}

#[derive(Debug)]
struct Selector {
    ty: String,
    modifiers: Vec<String>,
    language: Option<String>,
}

impl Selector {
    fn parse(raw: &str) -> Option<Self> {
        let (head, language) = match raw.split_once(':') {
            Some((h, l)) => {
                if l.is_empty() || l.contains(':') {
                    return None;
                }
                (h, Some(l.to_string()))
            }
            None => (raw, None),
        };
        let mut parts = head.split('.');
        let ty = parts.next()?;
        if ty.is_empty() {
            return None;
        }
        let mut modifiers = Vec::new();
        for m in parts {
            if m.is_empty() {
                return None;
            }
            modifiers.push(m.to_string());
        }
        Some(Self { ty: ty.to_string(), modifiers, language })
    }

    /// VS Code specificity score: exact type = 100, super-type = 100 - depth, `*` = 0,
    /// +100 per matched modifier, +10 for language match.
    fn match_score(
        &self,
        ty: &str,
        modifiers: &[String],
        language: &str,
        super_types: &HashMap<String, String>,
    ) -> Option<i32> {
        if let Some(lang) = &self.language
            && lang != language
        {
            return None;
        }
        let type_score = if self.ty == "*" {
            0
        } else {
            let mut cur = ty;
            let mut depth = 0i32;
            loop {
                if cur == self.ty {
                    break 100 - depth;
                }
                if depth >= 16 {
                    return None;
                }
                let next = super_types.get(cur)?;
                cur = next.as_str();
                depth += 1;
            }
        };
        if !self.modifiers.iter().all(|m| modifiers.iter().any(|got| got == m)) {
            return None;
        }
        let mod_score = self.modifiers.len() as i32 * 100;
        let lang_score = if self.language.is_some() { 10 } else { 0 };
        Some(type_score + mod_score + lang_score)
    }
}

struct DefaultScopeRule {
    selector: Selector,
    scopes: Vec<Vec<Arc<str>>>,
}

/// Extension-contributed `semanticTokenScopes` compiled into fallback scope rules.
#[derive(Default)]
pub struct ExtraSemanticScopes {
    rules: Vec<DefaultScopeRule>,
}

impl ExtraSemanticScopes {
    pub fn from_contributions(contribs: &[edoctsur_extensions::SemanticTokenScopeContribution]) -> Self {
        let mut rules = Vec::new();
        for c in contribs {
            for (raw_sel, tm_scopes) in &c.scopes {
                let Some(mut selector) = Selector::parse(raw_sel) else {
                    continue;
                };
                if selector.language.is_none()
                    && let Some(lang) = &c.language
                {
                    selector.language = Some(lang.clone());
                }
                let scopes: Vec<Vec<Arc<str>>> = tm_scopes
                    .iter()
                    .map(|s| {
                        s.split_ascii_whitespace()
                            .map(Arc::<str>::from)
                            .collect::<Vec<_>>()
                    })
                    .filter(|stack| !stack.is_empty())
                    .collect();
                if !scopes.is_empty() {
                    rules.push(DefaultScopeRule { selector, scopes });
                }
            }
        }
        Self { rules }
    }
}

struct SemanticScopeMap {
    super_types: HashMap<String, String>,
    rules: Vec<DefaultScopeRule>,
}

impl SemanticScopeMap {
    fn builtin() -> &'static Self {
        static MAP: OnceLock<SemanticScopeMap> = OnceLock::new();
        MAP.get_or_init(|| Self::from_json(include_str!("../../../assets/semantic-token-scopes.json")))
    }

    fn from_json(json: &str) -> Self {
        let root: Value = serde_json::from_str(json).expect("semantic-token-scopes.json is valid");
        let mut super_types = HashMap::new();
        if let Some(obj) = root.get("superTypes").and_then(Value::as_object) {
            for (k, v) in obj {
                if let Some(s) = v.as_str() {
                    super_types.insert(k.clone(), s.to_string());
                }
            }
        }
        let mut rules = Vec::new();
        if let Some(arr) = root.get("rules").and_then(Value::as_array) {
            for item in arr {
                let Some(sel_str) = item.get("selector").and_then(Value::as_str) else {
                    continue;
                };
                let Some(selector) = Selector::parse(sel_str) else {
                    continue;
                };
                let scopes: Vec<Vec<Arc<str>>> = item
                    .get("scopes")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .filter_map(|stack| {
                                let arr = stack.as_array()?;
                                let s: Vec<Arc<str>> = arr
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .map(Arc::<str>::from)
                                    .collect();
                                (!s.is_empty()).then_some(s)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if !scopes.is_empty() {
                    rules.push(DefaultScopeRule { selector, scopes });
                }
            }
        }
        Self { super_types, rules }
    }
}

/// Resolves a semantic token's colour and font style against `theme.semanticTokenColors` first,
/// falling back to the default TextMate scope map matched against `token_theme`.
/// Returns `None` when neither matches so the TextMate colour stays.
pub fn style(
    theme: &Theme,
    token_theme: &TokenTheme,
    ty: &str,
    modifiers: &[String],
    language: &str,
) -> Option<TokenStyle> {
    static EMPTY: OnceLock<ExtraSemanticScopes> = OnceLock::new();
    style_with_scopes(theme, token_theme, ty, modifiers, language, EMPTY.get_or_init(ExtraSemanticScopes::default))
}

/// Like [`style`], also probing extension-contributed `semanticTokenScopes` after built-in defaults.
pub fn style_with_scopes(
    theme: &Theme,
    token_theme: &TokenTheme,
    ty: &str,
    modifiers: &[String],
    language: &str,
    extra: &ExtraSemanticScopes,
) -> Option<TokenStyle> {
    let map = SemanticScopeMap::builtin();
    let mut foreground: Option<Rgba> = None;
    let mut bold: Option<bool> = None;
    let mut italic: Option<bool> = None;
    let mut underline: Option<bool> = None;
    let mut strikethrough: Option<bool> = None;
    let mut matched = false;

    let mut theme_matches: Vec<(i32, usize, SemanticTokenStyle)> = theme
        .semantic_token_colors()
        .iter()
        .enumerate()
        .filter_map(|(idx, (sel_str, rule))| {
            let score = Selector::parse(sel_str)?.match_score(ty, modifiers, language, &map.super_types)?;
            Some((score, idx, *rule))
        })
        .collect();
    theme_matches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    for (_, _, rule) in theme_matches {
        matched = true;
        if foreground.is_none() {
            foreground = rule.foreground;
        }
        if bold.is_none() {
            bold = rule.bold;
        }
        if italic.is_none() {
            italic = rule.italic;
        }
        if underline.is_none() {
            underline = rule.underline;
        }
        if strikethrough.is_none() {
            strikethrough = rule.strikethrough;
        }
    }

    let complete = |fg: Option<Rgba>, b: Option<bool>, i: Option<bool>, u: Option<bool>, s: Option<bool>| {
        fg.is_some() && b.is_some() && i.is_some() && u.is_some() && s.is_some()
    };

    if !complete(foreground, bold, italic, underline, strikethrough) {
        let mut default_matches: Vec<(i32, usize, &DefaultScopeRule)> = map
            .rules
            .iter()
            .chain(extra.rules.iter())
            .enumerate()
            .filter_map(|(idx, rule)| {
                let score = rule.selector.match_score(ty, modifiers, language, &map.super_types)?;
                Some((score, idx, rule))
            })
            .collect();
        default_matches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

        for (_, _, rule) in default_matches {
            for probe in &rule.scopes {
                let (probe_fg, probe_fs) = token_theme.match_scopes(probe);
                if probe_fg.is_some() || probe_fs.is_some() {
                    matched = true;
                    if foreground.is_none() {
                        foreground = probe_fg;
                    }
                    if let Some(fs) = probe_fs {
                        bold.get_or_insert(fs.contains(FontStyle::BOLD));
                        italic.get_or_insert(fs.contains(FontStyle::ITALIC));
                        underline.get_or_insert(fs.contains(FontStyle::UNDERLINE));
                        strikethrough.get_or_insert(fs.contains(FontStyle::STRIKETHROUGH));
                    }
                    break;
                }
            }
            if complete(foreground, bold, italic, underline, strikethrough) {
                break;
            }
        }
    }

    if !matched {
        return None;
    }

    let defaults = token_theme.default_style();
    let mut font_style = FontStyle::NONE;
    if bold.unwrap_or(defaults.font_style.contains(FontStyle::BOLD)) {
        font_style = font_style.union(FontStyle::BOLD);
    }
    if italic.unwrap_or(defaults.font_style.contains(FontStyle::ITALIC)) {
        font_style = font_style.union(FontStyle::ITALIC);
    }
    if underline.unwrap_or(defaults.font_style.contains(FontStyle::UNDERLINE)) {
        font_style = font_style.union(FontStyle::UNDERLINE);
    }
    if strikethrough.unwrap_or(defaults.font_style.contains(FontStyle::STRIKETHROUGH)) {
        font_style = font_style.union(FontStyle::STRIKETHROUGH);
    }

    Some(TokenStyle {
        foreground: foreground.unwrap_or(defaults.foreground),
        font_style,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::FontStyle;
    use edoctsur_theme::Rgba;
    use lsp_types::{SemanticTokenModifier, SemanticTokenType, SemanticTokensLegend};
    use std::fs;

    fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r, g, b, a: 255 }
    }

    fn load_theme(json: &str) -> (Theme, TokenTheme) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("theme.json");
        fs::write(&path, json).unwrap();
        let theme = Theme::load(&path, "vs-dark").unwrap();
        let token_theme = TokenTheme::new(&theme);
        (theme, token_theme)
    }

    #[test]
    fn decode_relative_positions_and_modifier_bits() {
        let legend = SemanticTokensLegend {
            token_types: vec![
                SemanticTokenType::FUNCTION,
                SemanticTokenType::VARIABLE,
                SemanticTokenType::MACRO,
            ],
            token_modifiers: vec![
                SemanticTokenModifier::DECLARATION,
                SemanticTokenModifier::READONLY,
                SemanticTokenModifier::STATIC,
            ],
        };
        // Token 1: line 2, col 5, len 4, function, declaration | static (bits 0 and 2 => 5)
        // Token 2: same line (delta 0), delta_start 6 -> col 11, len 3, variable, readonly (bit 1 => 2)
        // Token 3: next line (delta 3 -> line 5), start 2 (resets col), len 7, macro, no mods
        let data = [
            2, 5, 4, 0, 0b101,
            0, 6, 3, 1, 0b010,
            3, 2, 7, 2, 0,
        ];
        let decoded = decode(&data, &legend);
        assert_eq!(
            decoded,
            vec![
                (2, 5, 4, "function".into(), vec!["declaration".into(), "static".into()]),
                (2, 11, 3, "variable".into(), vec!["readonly".into()]),
                (5, 2, 7, "macro".into(), vec![]),
            ]
        );
    }

    #[test]
    fn theme_semantic_token_colors_beat_the_scope_fallback() {
        let (theme, token_theme) = load_theme(
            r##"{
                "semanticHighlighting": true,
                "tokenColors": [
                    { "scope": "entity.name.function.preprocessor", "settings": { "foreground": "#112233" } },
                    { "scope": "entity.name.function", "settings": { "foreground": "#445566" } }
                ],
                "semanticTokenColors": {
                    "macro": "#aabbcc"
                }
            }"##,
        );
        // `macro` is overridden by semanticTokenColors -> #aabbcc beats #112233 fallback.
        assert_eq!(
            style(&theme, &token_theme, "macro", &[], "rust"),
            Some(TokenStyle { foreground: rgb(0xaa, 0xbb, 0xcc), font_style: FontStyle::NONE })
        );
        // `function` has no semanticTokenColors entry -> falls back to entity.name.function -> #445566.
        assert_eq!(
            style(&theme, &token_theme, "function", &[], "rust"),
            Some(TokenStyle { foreground: rgb(0x44, 0x55, 0x66), font_style: FontStyle::NONE })
        );
    }

    #[test]
    fn selector_with_modifier_and_language_is_more_specific() {
        let (theme, token_theme) = load_theme(
            r##"{
                "semanticHighlighting": true,
                "semanticTokenColors": {
                    "variable": "#111111",
                    "variable:rust": "#222222",
                    "variable.readonly": { "foreground": "#333333", "italic": true },
                    "variable.readonly:rust": { "foreground": "#444444", "bold": true }
                }
            }"##,
        );
        let ro = vec!["readonly".to_string()];
        // Exact type + modifier + language beats type + modifier, type + language, and bare type.
        assert_eq!(
            style(&theme, &token_theme, "variable", &ro, "rust"),
            Some(TokenStyle { foreground: rgb(0x44, 0x44, 0x44), font_style: FontStyle::BOLD.union(FontStyle::ITALIC) })
        );
        // Another language matches variable.readonly (score 200) over bare variable (100).
        assert_eq!(
            style(&theme, &token_theme, "variable", &ro, "python"),
            Some(TokenStyle { foreground: rgb(0x33, 0x33, 0x33), font_style: FontStyle::ITALIC })
        );
        // Without readonly, variable:rust (110) beats variable (100).
        assert_eq!(
            style(&theme, &token_theme, "variable", &[], "rust"),
            Some(TokenStyle { foreground: rgb(0x22, 0x22, 0x22), font_style: FontStyle::NONE })
        );
        // Bare variable in another language matches variable (100).
        assert_eq!(
            style(&theme, &token_theme, "variable", &[], "python"),
            Some(TokenStyle { foreground: rgb(0x11, 0x11, 0x11), font_style: FontStyle::NONE })
        );
    }

    #[test]
    fn unknown_type_keeps_the_textmate_colour() {
        let (theme, token_theme) = load_theme(
            r##"{
                "semanticHighlighting": true,
                "tokenColors": [
                    { "scope": "entity.name.function", "settings": { "foreground": "#dcdcaa" } }
                ],
                "semanticTokenColors": {
                    "macro": "#569cd6"
                }
            }"##,
        );
        assert_eq!(style(&theme, &token_theme, "completelyUnknownType", &[], "rust"), None);
        // Known type with no matching tokenColors rule in this minimal theme also returns None.
        assert_eq!(style(&theme, &token_theme, "comment", &[], "rust"), None);
    }
}
