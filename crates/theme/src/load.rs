use crate::color::{Rgba, ThemeKind};
use crate::registry::ColorRegistry;
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::path::Path;

const MAX_INCLUDE_DEPTH: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenColorRule {
    pub scopes: Vec<String>,
    pub foreground: Option<Rgba>,
    pub background: Option<Rgba>,
    pub font_style: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SemanticTokenStyle {
    pub foreground: Option<Rgba>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strikethrough: Option<bool>,
}

pub struct Theme {
    pub name: String,
    pub kind: ThemeKind,
    colors: HashMap<String, Rgba>,
    token_colors: Vec<TokenColorRule>,
    semantic_highlighting: bool,
    semantic_token_colors: Vec<(String, SemanticTokenStyle)>,
}

struct Loaded {
    name: Option<String>,
    colors: HashMap<String, Rgba>,
    token_colors: Vec<TokenColorRule>,
    semantic_highlighting: Option<bool>,
    semantic_token_colors: Vec<(String, SemanticTokenStyle)>,
}

fn load_file(path: &Path, depth: usize) -> Result<Loaded> {
    if depth > MAX_INCLUDE_DEPTH {
        bail!("theme include chain too deep (cycle?) at {}", path.display());
    }
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let json: serde_json::Value = jsonc_parser::parse_to_serde_value(&text, &Default::default()).with_context(|| format!("parsing {}", path.display()))?;
    let mut out = match json.get("include").and_then(|v| v.as_str()) {
        Some(inc) => load_file(&path.parent().unwrap_or(Path::new("")).join(inc), depth + 1)?,
        None => Loaded {
            name: None,
            colors: HashMap::new(),
            token_colors: Vec::new(),
            semantic_highlighting: None,
            semantic_token_colors: Vec::new(),
        },
    };
    if let Some(name) = json.get("name").and_then(|v| v.as_str()) {
        out.name = Some(name.to_string());
    }
    if let Some(colors) = json.get("colors").and_then(|v| v.as_object()) {
        for (k, v) in colors {
            if let Some(c) = v.as_str().and_then(Rgba::parse) {
                out.colors.insert(k.clone(), c);
            }
        }
    }
    if let Some(rules) = json.get("tokenColors").and_then(|v| v.as_array()) {
        for rule in rules {
            let Some(obj) = rule.as_object() else { continue };
            let Some(settings) = obj.get("settings").and_then(|v| v.as_object()) else { continue };
            let scopes = parse_scopes(obj.get("scope"));
            let foreground = settings.get("foreground").and_then(|v| v.as_str()).and_then(Rgba::parse);
            let background = settings.get("background").and_then(|v| v.as_str()).and_then(Rgba::parse);
            let font_style = settings.get("fontStyle").and_then(|v| v.as_str()).map(str::to_owned);
            out.token_colors.push(TokenColorRule { scopes, foreground, background, font_style });
        }
    }
    if let Some(enabled) = json.get("semanticHighlighting").and_then(|v| v.as_bool()) {
        out.semantic_highlighting = Some(enabled);
    }
    if let Some(sem) = json.get("semanticTokenColors").and_then(|v| v.as_object()) {
        for (selector, val) in sem {
            if let Some(style) = parse_semantic_token_style(val) {
                if let Some(idx) = out.semantic_token_colors.iter().position(|(k, _)| k == selector) {
                    out.semantic_token_colors.remove(idx);
                }
                out.semantic_token_colors.push((selector.clone(), style));
            }
        }
    }
    Ok(out)
}

fn parse_semantic_token_style(val: &serde_json::Value) -> Option<SemanticTokenStyle> {
    match val {
        serde_json::Value::String(s) => Rgba::parse(s).map(|fg| SemanticTokenStyle {
            foreground: Some(fg),
            ..Default::default()
        }),
        serde_json::Value::Object(obj) => {
            let mut style = SemanticTokenStyle {
                foreground: obj.get("foreground").and_then(|v| v.as_str()).and_then(Rgba::parse),
                ..Default::default()
            };
            if let Some(fs) = obj.get("fontStyle").and_then(|v| v.as_str()) {
                let mut bold = false;
                let mut italic = false;
                let mut underline = false;
                let mut strikethrough = false;
                for part in fs.split_ascii_whitespace() {
                    match part {
                        "bold" => bold = true,
                        "italic" => italic = true,
                        "underline" => underline = true,
                        "strikethrough" => strikethrough = true,
                        _ => {}
                    }
                }
                style.bold = Some(bold);
                style.italic = Some(italic);
                style.underline = Some(underline);
                style.strikethrough = Some(strikethrough);
            }
            if let Some(b) = obj.get("bold").and_then(|v| v.as_bool()) {
                style.bold = Some(b);
            }
            if let Some(b) = obj.get("italic").and_then(|v| v.as_bool()) {
                style.italic = Some(b);
            }
            if let Some(b) = obj.get("underline").and_then(|v| v.as_bool()) {
                style.underline = Some(b);
            }
            if let Some(b) = obj.get("strikethrough").and_then(|v| v.as_bool()) {
                style.strikethrough = Some(b);
            }
            Some(style)
        }
        _ => None,
    }
}

fn parse_scopes(val: Option<&serde_json::Value>) -> Vec<String> {
    let mut out = Vec::new();
    match val {
        Some(serde_json::Value::String(s)) => {
            out.extend(s.split(',').map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned));
        }
        Some(serde_json::Value::Array(arr)) => {
            for item in arr {
                if let Some(s) = item.as_str() {
                    out.extend(s.split(',').map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned));
                }
            }
        }
        _ => {}
    }
    out
}

impl Theme {
    pub fn load(path: &Path, ui_theme: &str) -> Result<Theme> {
        let l = load_file(path, 0)?;
        let kind = match ui_theme {
            "vs" => ThemeKind::Light,
            "vs-dark" => ThemeKind::Dark,
            "hc-black" => ThemeKind::HcDark,
            "hc-light" => ThemeKind::HcLight,
            _ => ThemeKind::Dark,
        };
        Ok(Theme {
            name: l.name.unwrap_or_default(),
            kind,
            colors: l.colors,
            token_colors: l.token_colors,
            semantic_highlighting: l.semantic_highlighting.unwrap_or(false),
            semantic_token_colors: l.semantic_token_colors,
        })
    }

    pub fn color(&self, key: &str) -> Option<Rgba> {
        if let Some(c) = self.colors.get(key) {
            return Some(*c);
        }
        ColorRegistry::builtin().resolve(key, self.kind, &self.colors)
    }

    pub fn token_colors(&self) -> &[TokenColorRule] {
        &self.token_colors
    }

    pub fn semantic_highlighting(&self) -> bool {
        self.semantic_highlighting
    }

    pub fn semantic_token_colors(&self) -> &[(String, SemanticTokenStyle)] {
        &self.semantic_token_colors
    }
}

const TOKEN_GROUP_SCOPES: &[(&str, &[&str])] = &[
    ("comments", &["comment", "punctuation.definition.comment"]),
    ("strings", &["string", "meta.embedded.assembly"]),
    ("keywords", &["keyword.control", "storage", "storage.type"]),
    ("numbers", &["constant.numeric"]),
    ("types", &["entity.name.type", "entity.name.class", "support.type", "support.class"]),
    ("functions", &["entity.name.function", "support.function"]),
    ("variables", &["variable", "entity.name.variable"]),
];

fn parse_token_color_rule(obj: &serde_json::Map<String, serde_json::Value>) -> Option<TokenColorRule> {
    let settings = obj.get("settings")?.as_object()?;
    let scopes = parse_scopes(obj.get("scope"));
    if scopes.is_empty() {
        return None;
    }
    let foreground = settings.get("foreground").and_then(|v| v.as_str()).and_then(Rgba::parse);
    let background = settings.get("background").and_then(|v| v.as_str()).and_then(Rgba::parse);
    let font_style = settings.get("fontStyle").and_then(|v| v.as_str()).map(str::to_owned);
    if foreground.is_none() && background.is_none() && font_style.is_none() {
        return None;
    }
    Some(TokenColorRule { scopes, foreground, background, font_style })
}

fn add_token_color_customizations(obj: &serde_json::Map<String, serde_json::Value>, out: &mut Vec<TokenColorRule>) {
    for &(group, scopes) in TOKEN_GROUP_SCOPES {
        let Some(val) = obj.get(group) else { continue };
        let (foreground, font_style) = match val {
            serde_json::Value::String(s) => (Rgba::parse(s), None),
            serde_json::Value::Object(m) => (
                m.get("foreground").and_then(|v| v.as_str()).and_then(Rgba::parse),
                m.get("fontStyle").and_then(|v| v.as_str()).map(str::to_owned),
            ),
            _ => continue,
        };
        if foreground.is_some() || font_style.is_some() {
            out.push(TokenColorRule {
                scopes: scopes.iter().map(|&s| s.to_owned()).collect(),
                foreground,
                background: None,
                font_style,
            });
        }
    }
    if let Some(rules) = obj.get("textMateRules").and_then(|v| v.as_array()) {
        for rule in rules.iter().filter_map(|v| v.as_object()) {
            if let Some(parsed) = parse_token_color_rule(rule) {
                out.push(parsed);
            }
        }
    }
}

fn theme_scope_matches(pattern: &str, theme_name: &str) -> bool {
    let starts = pattern.starts_with('*');
    let ends = pattern.ends_with('*');
    if pattern == theme_name {
        true
    } else if starts && ends && pattern.len() >= 2 {
        theme_name.contains(&pattern[1..pattern.len() - 1])
    } else if ends {
        theme_name.starts_with(&pattern[..pattern.len() - 1])
    } else if starts {
        theme_name.ends_with(&pattern[1..])
    } else {
        false
    }
}

fn key_matches_theme(key: &str, theme_name: &str) -> bool {
    if !key.starts_with('[') || !key.ends_with(']') {
        return false;
    }
    let mut rest = key;
    while let Some(after) = rest.strip_prefix('[') {
        let Some(close) = after.find(']') else {
            return false;
        };
        let pat = &after[..close];
        if theme_scope_matches(pat, theme_name) {
            return true;
        }
        rest = &after[close + 1..];
    }
    false
}

/// Parses an `editor.tokenColorCustomizations` JSON object into TextMate rules,
/// applying general rules first and matching `[ThemeName]` blocks after so theme-specific rules win.
pub fn parse_token_color_customizations(val: &serde_json::Value, theme_name: &str) -> Vec<TokenColorRule> {
    let Some(obj) = val.as_object() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    add_token_color_customizations(obj, &mut out);
    for (k, v) in obj {
        if key_matches_theme(k, theme_name)
            && let Some(scoped) = v.as_object()
        {
            add_token_color_customizations(scoped, &mut out);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r, g, b, a: 255 }
    }

    #[test]
    fn include_chain_child_overrides() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("parent.json"), r##"{ "name": "P", "colors": { "a": "#000000", "b": "#111111" } }"##).unwrap();
        fs::write(d.path().join("child.json"), r##"{ "name": "C", "include": "./parent.json", "colors": { "a": "#ffffff" } }"##).unwrap();
        let t = Theme::load(&d.path().join("child.json"), "vs-dark").unwrap();
        assert_eq!(t.name, "C");
        assert_eq!(t.color("a"), Some(rgb(255, 255, 255)));
        assert_eq!(t.color("b"), Some(rgb(0x11, 0x11, 0x11)));
    }

    #[test]
    fn jsonc_comments_and_trailing_commas() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("t.json"), "// c\n{ /* x */ \"colors\": { \"a\": \"#fff\", }, }").unwrap();
        assert_eq!(Theme::load(&d.path().join("t.json"), "vs-dark").unwrap().color("a"), Some(rgb(255, 255, 255)));
    }

    #[test]
    fn kind_comes_from_ui_theme_and_all_kinds_get_defaults() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("t.json"), r#"{ "colors": {} }"#).unwrap();
        let p = d.path().join("t.json");
        let dark = Theme::load(&p, "vs-dark").unwrap();
        let light = Theme::load(&p, "vs").unwrap();
        let hc_dark = Theme::load(&p, "hc-black").unwrap();
        let hc_light = Theme::load(&p, "hc-light").unwrap();
        assert_eq!(
            (dark.kind, light.kind, hc_dark.kind, hc_light.kind),
            (ThemeKind::Dark, ThemeKind::Light, ThemeKind::HcDark, ThemeKind::HcLight)
        );
        assert!(dark.color("editor.background").is_some());
        assert!(light.color("editor.background").is_some());
        assert!(hc_dark.color("editor.background").is_some());
        assert!(hc_light.color("editor.background").is_some());
        assert!(dark.color("not.a.key").is_none());
    }

    #[test]
    fn default_that_names_another_key_follows_the_theme() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("t.json"), r##"{ "colors": { "focusBorder": "#123456" } }"##).unwrap();
        let t = Theme::load(&d.path().join("t.json"), "vs-dark").unwrap();
        assert_eq!(t.color("sash.hoverBorder"), Some(rgb(0x12, 0x34, 0x56)));
        assert_eq!(t.color("list.focusOutline"), t.color("focusBorder"));
    }

    #[test]
    fn token_colors_parse_and_merge_parent_first() {
        let d = tempfile::tempdir().unwrap();
        fs::write(
            d.path().join("parent.json"),
            r##"{ "tokenColors": [
                { "settings": { "foreground": "#111111" } },
                { "scope": "comment, string.comment", "settings": { "foreground": "#222222", "fontStyle": "italic" } }
            ] }"##,
        )
        .unwrap();
        fs::write(
            d.path().join("child.json"),
            r##"{ "include": "./parent.json", "tokenColors": [
                { "scope": ["keyword", "storage"], "settings": { "foreground": "#333333", "background": "#444444", "fontStyle": "" } }
            ] }"##,
        )
        .unwrap();
        let t = Theme::load(&d.path().join("child.json"), "vs-dark").unwrap();
        assert_eq!(t.token_colors().len(), 3);
        assert_eq!(t.token_colors()[0].scopes, Vec::<String>::new());
        assert_eq!(t.token_colors()[0].foreground, Some(rgb(0x11, 0x11, 0x11)));
        assert_eq!(t.token_colors()[1].scopes, vec!["comment", "string.comment"]);
        assert_eq!(t.token_colors()[1].font_style.as_deref(), Some("italic"));
        assert_eq!(t.token_colors()[2].scopes, vec!["keyword", "storage"]);
        assert_eq!(t.token_colors()[2].background, Some(rgb(0x44, 0x44, 0x44)));
        assert_eq!(t.token_colors()[2].font_style.as_deref(), Some(""));
    }

    #[test]
    fn include_cycle_and_missing_file_are_errors() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a.json"), r#"{ "include": "./b.json" }"#).unwrap();
        fs::write(d.path().join("b.json"), r#"{ "include": "./a.json" }"#).unwrap();
        assert!(Theme::load(&d.path().join("a.json"), "vs-dark").is_err());
        assert!(Theme::load(&d.path().join("nope.json"), "vs-dark").is_err());
    }

    #[test]
    fn semantic_highlighting_and_token_colors_merge_through_include() {
        let d = tempfile::tempdir().unwrap();
        fs::write(
            d.path().join("parent.json"),
            r##"{
                "semanticHighlighting": true,
                "semanticTokenColors": {
                    "newOperator": "#111111",
                    "variable.readonly": { "foreground": "#222222", "italic": true }
                }
            }"##,
        )
        .unwrap();
        fs::write(
            d.path().join("child.json"),
            r##"{
                "include": "./parent.json",
                "semanticTokenColors": {
                    "newOperator": "#333333",
                    "macro": { "foreground": "#444444", "fontStyle": "bold underline" }
                }
            }"##,
        )
        .unwrap();
        let t = Theme::load(&d.path().join("child.json"), "vs-dark").unwrap();
        assert!(t.semantic_highlighting());
        let find = |k: &str| t.semantic_token_colors().iter().find(|(s, _)| s == k).map(|(_, v)| *v);
        assert_eq!(find("newOperator"), Some(SemanticTokenStyle { foreground: Some(rgb(0x33, 0x33, 0x33)), ..Default::default() }));
        assert_eq!(
            find("variable.readonly"),
            Some(SemanticTokenStyle { foreground: Some(rgb(0x22, 0x22, 0x22)), italic: Some(true), ..Default::default() })
        );
        assert_eq!(
            find("macro"),
            Some(SemanticTokenStyle {
                foreground: Some(rgb(0x44, 0x44, 0x44)),
                bold: Some(true),
                italic: Some(false),
                underline: Some(true),
                strikethrough: Some(false),
            })
        );
    }
}
