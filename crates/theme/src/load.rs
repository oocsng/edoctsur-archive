use crate::color::{Rgba, ThemeKind};
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

const MAX_INCLUDE_DEPTH: usize = 16;

pub struct Theme {
    pub name: String,
    pub kind: ThemeKind,
    colors: HashMap<String, Rgba>,
}

struct Loaded {
    name: Option<String>,
    kind: Option<ThemeKind>,
    colors: HashMap<String, Rgba>,
}

fn load_file(path: &Path, depth: usize) -> Result<Loaded> {
    if depth > MAX_INCLUDE_DEPTH {
        bail!("theme include chain too deep (cycle?) at {}", path.display());
    }
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let json: serde_json::Value = jsonc_parser::parse_to_serde_value(&text, &Default::default()).with_context(|| format!("parsing {}", path.display()))?;
    let mut out = match json.get("include").and_then(|v| v.as_str()) {
        Some(inc) => load_file(&path.parent().unwrap_or(Path::new("")).join(inc), depth + 1)?,
        None => Loaded { name: None, kind: None, colors: HashMap::new() },
    };
    if let Some(name) = json.get("name").and_then(|v| v.as_str()) {
        out.name = Some(name.to_string());
    }
    if let Some(kind) = json.get("type").and_then(|v| v.as_str()).and_then(parse_kind) {
        out.kind = Some(kind);
    }
    if let Some(colors) = json.get("colors").and_then(|v| v.as_object()) {
        for (k, v) in colors {
            if let Some(c) = v.as_str().and_then(Rgba::parse) {
                out.colors.insert(k.clone(), c);
            }
        }
    }
    Ok(out)
}

fn parse_kind(s: &str) -> Option<ThemeKind> {
    match s {
        "dark" => Some(ThemeKind::Dark),
        "light" => Some(ThemeKind::Light),
        "hc" | "hcDark" | "hc-black" => Some(ThemeKind::HcDark),
        "hcLight" | "hc-light" => Some(ThemeKind::HcLight),
        _ => None,
    }
}

/// Dark-base defaults from Code-OSS's colour registry (see tools/golden/theme-colors.mjs): a colour,
/// `@other.key` (the default is that key's value in the theme) or null.
fn dark_defaults() -> &'static HashMap<String, Option<String>> {
    static D: OnceLock<HashMap<String, Option<String>>> = OnceLock::new();
    D.get_or_init(|| serde_json::from_str(include_str!("../../../assets/themes/defaults-dark.json")).expect("defaults-dark.json is valid"))
}

/// Guard against reference cycles in the defaults file.
const MAX_REF_DEPTH: u8 = 8;

impl Theme {
    /// JSONC (comments, trailing commas). Follows `include` relative to the file; child keys override parent.
    /// A theme with no `type` anywhere in its chain is dark.
    pub fn load(path: &Path) -> Result<Theme> {
        let l = load_file(path, 0)?;
        Ok(Theme { name: l.name.unwrap_or_default(), kind: l.kind.unwrap_or(ThemeKind::Dark), colors: l.colors })
    }

    /// The theme's value, else the dark default for dark kinds. Shortcut: a default that is another key's
    /// name follows the theme, but a computed default (darken, transparent...) is baked for the dark base,
    /// so a theme that omits such a key gets the dark base value. The Look plan implements the registry's expressions.
    pub fn color(&self, key: &str) -> Option<Rgba> {
        self.lookup(key, MAX_REF_DEPTH)
    }

    fn lookup(&self, key: &str, depth: u8) -> Option<Rgba> {
        if let Some(c) = self.colors.get(key) {
            return Some(*c);
        }
        if !matches!(self.kind, ThemeKind::Dark | ThemeKind::HcDark) {
            return None;
        }
        let raw = dark_defaults().get(key)?.as_deref()?;
        match raw.strip_prefix('@') {
            Some(other) => self.lookup(other, depth.checked_sub(1)?),
            None => Rgba::parse(raw),
        }
    }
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
        let t = Theme::load(&d.path().join("child.json")).unwrap();
        assert_eq!(t.name, "C");
        assert_eq!(t.color("a"), Some(rgb(255, 255, 255)));
        assert_eq!(t.color("b"), Some(rgb(0x11, 0x11, 0x11)));
    }

    #[test]
    fn jsonc_comments_and_trailing_commas() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("t.json"), "// c\n{ /* x */ \"colors\": { \"a\": \"#fff\", }, }").unwrap();
        assert_eq!(Theme::load(&d.path().join("t.json")).unwrap().color("a"), Some(rgb(255, 255, 255)));
    }

    #[test]
    fn kind_comes_from_type_and_defaults_only_for_dark() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("dark.json"), r#"{ "type": "dark", "colors": {} }"#).unwrap();
        fs::write(d.path().join("light.json"), r#"{ "type": "light", "colors": {} }"#).unwrap();
        let dark = Theme::load(&d.path().join("dark.json")).unwrap();
        let light = Theme::load(&d.path().join("light.json")).unwrap();
        assert_eq!((dark.kind, light.kind), (ThemeKind::Dark, ThemeKind::Light));
        // from assets/themes/defaults-dark.json
        assert!(dark.color("editor.background").is_some());
        assert!(light.color("editor.background").is_none());
        assert!(dark.color("not.a.key").is_none());
    }

    #[test]
    fn default_that_names_another_key_follows_the_theme() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("t.json"), r##"{ "type": "dark", "colors": { "focusBorder": "#123456" } }"##).unwrap();
        let t = Theme::load(&d.path().join("t.json")).unwrap();
        assert_eq!(t.color("sash.hoverBorder"), Some(rgb(0x12, 0x34, 0x56)));
        assert_eq!(t.color("list.focusOutline"), t.color("focusBorder"));
    }

    #[test]
    fn include_cycle_and_missing_file_are_errors() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a.json"), r#"{ "include": "./b.json" }"#).unwrap();
        fs::write(d.path().join("b.json"), r#"{ "include": "./a.json" }"#).unwrap();
        assert!(Theme::load(&d.path().join("a.json")).is_err());
        assert!(Theme::load(&d.path().join("nope.json")).is_err());
    }
}
