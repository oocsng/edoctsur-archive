use edoctsur_theme::{Rgba, Theme};
use std::collections::HashMap;
use std::path::Path;

fn assert_matches_golden(theme_rel: &str, ui_theme: &str, golden_json: &str) {
    let t = Theme::load(Path::new(theme_rel), ui_theme).unwrap();
    let golden: HashMap<String, Option<String>> = serde_json::from_str(golden_json).unwrap();
    assert!(!golden.is_empty());
    let mut mismatches = Vec::new();
    for (k, expected_hex) in &golden {
        let expected = expected_hex.as_deref().and_then(Rgba::parse);
        let actual = t.color(k);
        if actual != expected {
            mismatches.push(format!("{k}: got {actual:?}, expected {expected:?} ({expected_hex:?})"));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} mismatch(es) for {theme_rel} ({ui_theme}):\n{}",
        mismatches.len(),
        mismatches.iter().take(20).cloned().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn matches_code_oss_for_2026_dark() {
    assert_matches_golden(
        "../../assets/extensions/theme-defaults/themes/2026-dark.json",
        "vs-dark",
        include_str!("golden/registry-2026-dark.json"),
    );
}

#[test]
fn matches_code_oss_for_dark_modern() {
    assert_matches_golden(
        "../../assets/extensions/theme-defaults/themes/dark_modern.json",
        "vs-dark",
        include_str!("golden/registry-dark_modern.json"),
    );
}

#[test]
fn matches_code_oss_for_2026_light() {
    assert_matches_golden(
        "../../assets/extensions/theme-defaults/themes/2026-light.json",
        "vs",
        include_str!("golden/registry-2026-light.json"),
    );
}

#[test]
fn matches_code_oss_for_hc_black() {
    assert_matches_golden(
        "../../assets/extensions/theme-defaults/themes/hc_black.json",
        "hc-black",
        include_str!("golden/registry-hc_black.json"),
    );
}

#[test]
fn matches_code_oss_for_monokai() {
    assert_matches_golden(
        "../../assets/extensions/theme-monokai/themes/monokai-color-theme.json",
        "vs-dark",
        include_str!("golden/registry-monokai.json"),
    );
}

#[test]
fn token_colors_merge_include_chain_parent_first() {
    let t = Theme::load(
        Path::new("../../assets/extensions/theme-defaults/themes/2026-dark.json"),
        "vs-dark",
    )
    .unwrap();
    let rules = t.token_colors();
    assert!(!rules.is_empty());
    // dark_vs.json is the root ancestor and defines "meta.embedded" first.
    assert!(rules[0].scopes.iter().any(|s| s == "meta.embedded"));
    // 2026-dark.json is the child and overrides comment foreground to #8b949e after dark_vs's rule.
    let last_comment = rules.iter().rfind(|r| r.scopes.iter().any(|s| s == "comment")).unwrap();
    assert_eq!(last_comment.foreground, Rgba::parse("#8b949e"));
}
