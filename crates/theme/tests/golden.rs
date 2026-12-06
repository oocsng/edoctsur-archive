use edoctsur_theme::{Rgba, SHELL_COLOR_KEYS, Theme};
use std::collections::HashMap;
use std::path::Path;

#[test]
fn matches_code_oss_for_2026_dark() {
    let t = Theme::load(Path::new("../../assets/extensions/theme-defaults/themes/2026-dark.json")).unwrap();
    let golden: HashMap<String, Option<String>> = serde_json::from_str(include_str!("golden/2026-dark.json")).unwrap();
    for k in SHELL_COLOR_KEYS {
        assert_eq!(t.color(k), golden[*k].as_deref().and_then(Rgba::parse), "{k}");
    }
    assert_eq!(t.name, "2026 Dark");
}

#[test]
fn golden_covers_every_shell_key() {
    let golden: HashMap<String, Option<String>> = serde_json::from_str(include_str!("golden/2026-dark.json")).unwrap();
    assert_eq!(golden.len(), SHELL_COLOR_KEYS.len());
}
