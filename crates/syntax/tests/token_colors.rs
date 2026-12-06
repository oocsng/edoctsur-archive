mod common;

use std::collections::HashMap;
use std::ffi::OsStr;
use std::sync::{Arc, OnceLock};

use common::{ALL_FIXTURES, FlatToken, env, tokenize_fixture};
use edoctsur_syntax::{FontStyle, TokenCache, TokenTheme};
use edoctsur_theme::{Rgba, Theme};
use serde_json::Value;

struct TokenizedFixture {
    name: &'static str,
    tokens: Vec<FlatToken>,
    expected: Vec<Value>,
}

fn all_tokenized() -> &'static [TokenizedFixture] {
    static ALL: OnceLock<Vec<TokenizedFixture>> = OnceLock::new();
    ALL.get_or_init(|| {
        ALL_FIXTURES
            .iter()
            .map(|&name| {
                let (_lang, _scope, tokens, expected) = tokenize_fixture(name);
                assert_eq!(
                    tokens.len(),
                    expected.len(),
                    "{name}: token count mismatch vs colorize result"
                );
                TokenizedFixture {
                    name,
                    tokens,
                    expected,
                }
            })
            .collect()
    })
}

fn load_bundled_theme(theme_key: &str) -> TokenTheme {
    let e = env();
    let contrib = e
        .themes
        .iter()
        .find(|t| {
            t.path.file_stem() == Some(OsStr::new(theme_key))
                && t.path
                    .components()
                    .any(|c| c.as_os_str() == OsStr::new("theme-defaults"))
        })
        .unwrap_or_else(|| panic!("theme-defaults contribution for {theme_key:?} not found"));
    let theme = Theme::load(&contrib.path, &contrib.ui_theme)
        .unwrap_or_else(|err| panic!("failed to load theme {theme_key:?}: {err}"));
    TokenTheme::new(&theme)
}

fn parse_expected_color(entry: &Value, theme_key: &str, fixture: &str, idx: usize) -> Rgba {
    let raw = entry["r"][theme_key]
        .as_str()
        .unwrap_or_else(|| panic!("{fixture} token #{idx}: missing r[{theme_key:?}]"));
    let color_str = raw
        .rsplit_once(": ")
        .map(|(_, color)| color)
        .unwrap_or(raw);
    Rgba::parse(color_str).unwrap_or_else(|| {
        panic!("{fixture} token #{idx} ({theme_key}): invalid colour {raw:?}")
    })
}

fn check_theme_golden(theme_key: &str) {
    let token_theme = load_bundled_theme(theme_key);
    for fixture in all_tokenized() {
        for (i, (tok, exp)) in fixture.tokens.iter().zip(&fixture.expected).enumerate() {
            let expected_fg = parse_expected_color(exp, theme_key, fixture.name, i);
            let actual = token_theme.style(&tok.scopes);
            assert_eq!(
                actual.foreground,
                expected_fg,
                "theme={theme_key} fixture={} token #{i} (line {}, text={:?})\n  scopes: {}\n  expected rule: {:?}",
                fixture.name,
                tok.line,
                tok.text,
                tok.scopes_joined,
                exp["r"][theme_key].as_str().unwrap_or(""),
            );
        }
    }
}

macro_rules! theme_golden_tests {
    ($( ($fn_name:ident, $key:literal), )*) => {
        $(
            #[test]
            fn $fn_name() {
                check_theme_golden($key);
            }
        )*
    };
}

theme_golden_tests! {
    (golden_dark_plus, "dark_plus"),
    (golden_light_plus, "light_plus"),
    (golden_dark_vs, "dark_vs"),
    (golden_light_vs, "light_vs"),
    (golden_hc_black, "hc_black"),
    (golden_dark_modern, "dark_modern"),
    (golden_hc_light, "hc_light"),
    (golden_light_modern, "light_modern"),
    (golden_2026_dark, "2026-dark"),
    (golden_2026_light, "2026-light"),
}

#[test]
fn golden_font_styles_2026_dark() {
    let token_theme = load_bundled_theme("2026-dark");
    let golden_path = env().golden_dir.join("font-styles-2026-dark.json");
    let raw = std::fs::read_to_string(&golden_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", golden_path.display()));
    let golden: Value = serde_json::from_str(&raw).expect("valid font-styles golden JSON");

    let styled_map = golden["styled"]
        .as_object()
        .expect("styled object in golden");
    assert_eq!(
        golden["fixtureCount"].as_u64(),
        Some(ALL_FIXTURES.len() as u64)
    );

    let mut checked_tokens = 0usize;
    let mut checked_styled = 0usize;

    for fixture in all_tokenized() {
        let mut expected_by_index: HashMap<usize, (usize, &str, FontStyle)> = HashMap::new();
        if let Some(entries) = styled_map.get(fixture.name).and_then(Value::as_array) {
            for entry in entries {
                let idx = entry["index"].as_u64().expect("index") as usize;
                let line = entry["line"].as_u64().expect("line") as usize;
                let text = entry["text"].as_str().expect("text");
                let bits = entry["style"].as_u64().expect("style") as u8;
                expected_by_index.insert(idx, (line, text, FontStyle::from_bits(bits)));
            }
        }

        for (i, tok) in fixture.tokens.iter().enumerate() {
            checked_tokens += 1;
            let expected_style = match expected_by_index.get(&i) {
                Some(&(line, text, style)) => {
                    assert_eq!(tok.line, line, "{} token #{i}: line mismatch", fixture.name);
                    assert_eq!(tok.text, text, "{} token #{i}: text mismatch", fixture.name);
                    checked_styled += 1;
                    style
                }
                None => FontStyle::NONE,
            };
            let actual = token_theme.style(&tok.scopes);
            assert_eq!(
                actual.font_style,
                expected_style,
                "fontStyle mismatch in {} token #{i} (line {}, text={:?})\n  scopes: {}",
                fixture.name,
                tok.line,
                tok.text,
                tok.scopes_joined,
            );
        }
    }

    assert_eq!(
        checked_tokens as u64,
        golden["totalTokens"].as_u64().expect("totalTokens")
    );
    assert_eq!(
        checked_styled as u64,
        golden["styledTokens"].as_u64().expect("styledTokens")
    );
}

fn synthetic_theme(json: &str) -> TokenTheme {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("theme.json");
    std::fs::write(&path, json).unwrap();
    let theme = Theme::load(&path, "vs-dark").unwrap();
    TokenTheme::new(&theme)
}

fn scopes(list: &[&str]) -> Vec<Arc<str>> {
    list.iter().map(|&s| Arc::<str>::from(s)).collect()
}

fn rgb(r: u8, g: u8, b: u8) -> Rgba {
    Rgba { r, g, b, a: 255 }
}

#[test]
fn scope_prefix_matches_on_dot_boundaries_only() {
    let theme = synthetic_theme(
        r##"{
            "colors": { "editor.foreground": "#111111" },
            "tokenColors": [
                { "scope": "keyword", "settings": { "foreground": "#222222" } }
            ]
        }"##,
    );
    assert_eq!(theme.style(&scopes(&["keyword"])).foreground, rgb(0x22, 0x22, 0x22));
    assert_eq!(theme.style(&scopes(&["keyword.control"])).foreground, rgb(0x22, 0x22, 0x22));
    assert_eq!(theme.style(&scopes(&["keywords"])).foreground, rgb(0x11, 0x11, 0x11));
    assert_eq!(theme.style(&scopes(&[])).foreground, rgb(0x11, 0x11, 0x11));
}

#[test]
fn parent_scope_selectors_specificity_and_later_rule_wins() {
    let theme = synthetic_theme(
        r##"{
            "colors": { "editor.foreground": "#101010" },
            "tokenColors": [
                { "scope": "variable", "settings": { "foreground": "#202020" } },
                { "scope": "string variable", "settings": { "foreground": "#303030" } },
                { "scope": "string.quoted variable", "settings": { "foreground": "#404040" } },
                { "scope": "variable.other", "settings": { "foreground": "#505050" } },
                { "scope": "variable.other", "settings": { "foreground": "#606060" } }
            ]
        }"##,
    );
    // More specific leaf ("variable.other") beats parent-qualified less specific leaf ("string.quoted variable").
    assert_eq!(
        theme
            .style(&scopes(&["source.js", "string.quoted.double", "variable.other.readwrite"]))
            .foreground,
        rgb(0x60, 0x60, 0x60)
    );
    // Parent scope matches in order only, and more specific parent beats less specific parent.
    assert_eq!(
        theme
            .style(&scopes(&["source.js", "string.quoted.double", "variable"]))
            .foreground,
        rgb(0x40, 0x40, 0x40)
    );
    assert_eq!(
        theme
            .style(&scopes(&["source.js", "string.template", "variable"]))
            .foreground,
        rgb(0x30, 0x30, 0x30)
    );
    // Wrong ancestor order must not match parent selector.
    assert_eq!(
        theme
            .style(&scopes(&["variable", "string.quoted"]))
            .foreground,
        rgb(0x20, 0x20, 0x20)
    );
}

#[test]
fn font_style_empty_string_resets_and_channels_resolve_independently() {
    let theme = synthetic_theme(
        r##"{
            "colors": { "editor.foreground": "#101010" },
            "tokenColors": [
                { "scope": "comment", "settings": { "foreground": "#222222", "fontStyle": "italic bold" } },
                { "scope": "comment.line", "settings": { "fontStyle": "" } },
                { "scope": "comment.line.doc", "settings": { "fontStyle": "underline strikethrough" } },
                { "scope": "comment.block, string.doc", "settings": { "foreground": "#333333" } }
            ]
        }"##,
    );
    let base = theme.style(&scopes(&["comment"]));
    assert_eq!(base.foreground, rgb(0x22, 0x22, 0x22));
    assert_eq!(base.font_style, FontStyle::ITALIC.union(FontStyle::BOLD));

    // Empty string resets fontStyle while foreground stays inherited from "comment".
    let reset = theme.style(&scopes(&["comment.line"]));
    assert_eq!(reset.foreground, rgb(0x22, 0x22, 0x22));
    assert_eq!(reset.font_style, FontStyle::NONE);

    // Deeper scope sets underline+strikethrough, still inherits foreground.
    let doc = theme.style(&scopes(&["comment.line.doc"]));
    assert_eq!(doc.foreground, rgb(0x22, 0x22, 0x22));
    assert_eq!(doc.font_style, FontStyle::UNDERLINE.union(FontStyle::STRIKETHROUGH));

    // Comma-separated rule updates foreground while inheriting fontStyle from "comment".
    let block = theme.style(&scopes(&["comment.block"]));
    assert_eq!(block.foreground, rgb(0x33, 0x33, 0x33));
    assert_eq!(block.font_style, FontStyle::ITALIC.union(FontStyle::BOLD));
}

#[test]
fn empty_scope_rule_acts_as_default_and_unknown_font_style_does_not_panic() {
    let theme = synthetic_theme(
        r##"{
            "colors": { "editor.foreground": "#101010" },
            "tokenColors": [
                { "settings": { "foreground": "#abcdef", "fontStyle": "italic" } },
                { "scope": "keyword", "settings": { "fontStyle": "bogus none bold" } },
                { "scope": "keyword.reset", "settings": { "fontStyle": "none" } }
            ]
        }"##,
    );
    let def = theme.style(&scopes(&["source.plain"]));
    assert_eq!(def.foreground, rgb(0xab, 0xcd, 0xef));
    assert_eq!(def.font_style, FontStyle::ITALIC);

    let kw = theme.style(&scopes(&["source.plain", "keyword.other"]));
    assert_eq!(kw.foreground, rgb(0xab, 0xcd, 0xef));
    assert_eq!(kw.font_style, FontStyle::BOLD);

    let kw_reset = theme.style(&scopes(&["source.plain", "keyword.reset"]));
    assert_eq!(kw_reset.foreground, rgb(0xab, 0xcd, 0xef));
    assert_eq!(kw_reset.font_style, FontStyle::NONE);
}

/// Release-only timing: `cargo test --release -p edoctsur-syntax --test token_colors -- --ignored --nocapture`.
/// Colours a 100k-line Rust file the way the editor does: 4 ms slices, one per frame.
#[test]
#[ignore]
fn bench_colour_100k_rust_lines() {
    let e = env();
    let theme = load_bundled_theme("2026-dark");
    let grammar = e.registry.grammar(e.registry.scope_for_language("rust").unwrap()).unwrap();
    let fixture = std::fs::read_to_string(e.fixtures_dir.join("test.rs")).unwrap();
    let lines: Vec<String> = common::split_lines(&fixture).into_iter().cycle().take(100_000).map(str::to_owned).collect();
    let last = (lines.len() - 1) as u32;
    let mut cache = TokenCache::new(lines.len() as u32);
    let started = std::time::Instant::now();
    let mut frames = 1u32;
    while !cache.tokenize(&grammar, &e.registry, &theme, &|i| lines[i as usize].clone(), last, std::time::Duration::from_millis(4)) {
        frames += 1;
    }
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    eprintln!("bench_colour_100k_rust_lines: {} lines in {ms:.0} ms CPU, {frames} frames of 4 ms", lines.len());
    assert!(cache.line(last).is_some());
}
