//! User settings in VS Code's `settings.json` format. They live in the user's own config folder
//! (`%APPDATA%\edoctsur\User\settings.json`, mirroring VS Code's `%APPDATA%\Code\User`), never in the repo,
//! so a fresh install starts from VS Code's defaults.

use serde_json::Value;
use std::path::PathBuf;

/// The editor font keys of `settings.json`. `Default` is VS Code's Windows default.
#[derive(Clone, Debug, PartialEq)]
pub struct EditorFontSettings {
    /// `editor.fontFamily`, split into families, first choice first.
    pub families: Vec<String>,
    pub size: f32,
    /// In px, after VS Code's rules (see `line_height`).
    pub line_height: f32,
    pub ligatures: bool,
}

impl Default for EditorFontSettings {
    fn default() -> Self {
        // source: DEFAULT_WINDOWS_FONT_FAMILY and EDITOR_FONT_DEFAULTS in Code-OSS fontInfo.ts
        EditorFontSettings { families: split_families("Consolas, 'Courier New', monospace"), size: 14.0, line_height: line_height(0.0, 14.0), ligatures: false }
    }
}

/// Where the user's settings live: VS Code's layout under edoctsur's own name.
/// The workbench keys of `settings.json`. `Default` is VS Code's default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkbenchSettings {
    pub color_theme: String,
    /// `workbench.iconTheme`; `None` (JSON null) means no file icons.
    pub icon_theme: Option<String>,
}

impl Default for WorkbenchSettings {
    fn default() -> Self {
        WorkbenchSettings { color_theme: "Dark 2026".to_string(), icon_theme: Some("vs-seti".to_string()) }
    }
}

/// The user's workbench settings; defaults when there is no settings file, or it can't be read or parsed.
pub fn load_workbench_settings() -> WorkbenchSettings {
    load_settings(parse_workbench_settings)
}

/// Reads the workbench keys from JSONC settings text. A key with the wrong type keeps its default.
pub fn parse_workbench_settings(text: &str) -> Result<WorkbenchSettings, String> {
    let json: Value = jsonc_parser::parse_to_serde_value(text, &Default::default()).map_err(|e| e.to_string())?;
    let mut s = WorkbenchSettings::default();
    if let Some(theme) = json.get("workbench.colorTheme").and_then(Value::as_str).filter(|t| !t.is_empty()) {
        s.color_theme = theme.to_string();
    }
    match json.get("workbench.iconTheme") {
        Some(Value::String(t)) if !t.is_empty() => s.icon_theme = Some(t.clone()),
        Some(Value::Null) => s.icon_theme = None,
        _ => {}
    }
    Ok(s)
}

pub fn user_settings_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("edoctsur").join("User").join("settings.json"))
}

/// The user's editor font settings; defaults when there is no settings file, or it can't be read or parsed.
pub fn load_editor_font() -> EditorFontSettings {
    load_settings(parse_editor_font)
}

fn load_settings<T: Default>(parse: impl FnOnce(&str) -> Result<T, String>) -> T {
    let Some(path) = user_settings_path() else { return T::default() };
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text).unwrap_or_else(|e| {
            eprintln!("edoctsur: ignoring {}: {e}", path.display());
            T::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => T::default(),
        Err(e) => {
            eprintln!("edoctsur: can't read {}: {e}", path.display());
            T::default()
        }
    }
}

/// Reads the editor font keys from JSONC settings text. A key with the wrong type keeps its default.
pub fn parse_editor_font(text: &str) -> Result<EditorFontSettings, String> {
    let json: Value = jsonc_parser::parse_to_serde_value(text, &Default::default()).map_err(|e| e.to_string())?;
    let mut s = EditorFontSettings::default();
    if let Some(f) = json.get("editor.fontFamily").and_then(Value::as_str) {
        let families = split_families(f);
        if !families.is_empty() {
            s.families = families;
        }
    }
    if let Some(n) = json.get("editor.fontSize").and_then(Value::as_f64) {
        s.size = (n as f32).clamp(6.0, 100.0);
    }
    let raw_lh = json.get("editor.lineHeight").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    s.line_height = line_height(raw_lh, s.size);
    // shortcut: a feature string ("'ss01', 'calt'") only turns ligatures on; per-feature control comes with the full settings work.
    s.ligatures = match json.get("editor.fontLigatures") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(f)) => !f.trim().is_empty() && f.trim() != "false",
        _ => false,
    };
    Ok(s)
}

/// VS Code's rule (BareFontInfo._create): 0 → 1.35 × size; below 8 → a multiple of the size; rounded; at least 8.
fn line_height(raw: f32, size: f32) -> f32 {
    let lh = if raw == 0.0 { 1.35 * size } else if raw < 8.0 { raw * size } else { raw };
    lh.round().max(8.0)
}

fn split_families(s: &str) -> Vec<String> {
    s.split(',').map(|f| f.trim().trim_matches(|c| c == '\'' || c == '"').trim().to_string()).filter(|f| !f.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_settings_give_vs_code_defaults() {
        let s = parse_editor_font("{}").unwrap();
        assert_eq!(s, EditorFontSettings::default());
        assert_eq!((s.families[0].as_str(), s.size, s.line_height, s.ligatures), ("Consolas", 14.0, 19.0, false));
    }

    #[test]
    fn reads_font_keys_with_comments_and_quotes() {
        let s = parse_editor_font(
            r#"{
                // Editor
                "editor.fontFamily": "'JetBrainsMono Nerd Font', monospace",
                "editor.fontSize": 13,
                "editor.lineHeight": 22,
                "editor.fontLigatures": true,
            }"#,
        )
        .unwrap();
        assert_eq!(s.families, vec!["JetBrainsMono Nerd Font".to_string(), "monospace".to_string()]);
        assert_eq!((s.size, s.line_height, s.ligatures), (13.0, 22.0, true));
    }

    #[test]
    fn line_height_follows_vs_code_rules() {
        // 0 → 1.35 × size, below 8 → a multiple of the size, then rounded, never below 8.
        let lh = |v: &str| parse_editor_font(&format!(r#"{{"editor.fontSize": 14, "editor.lineHeight": {v}}}"#)).unwrap().line_height;
        assert_eq!(lh("0"), 19.0);
        assert_eq!(lh("1.5"), 21.0);
        assert_eq!(lh("22"), 22.0);
        assert_eq!(lh("8.4"), 8.0);
    }

    #[test]
    fn font_size_is_clamped_like_vs_code() {
        assert_eq!(parse_editor_font(r#"{"editor.fontSize": 2}"#).unwrap().size, 6.0);
        assert_eq!(parse_editor_font(r#"{"editor.fontSize": 500}"#).unwrap().size, 100.0);
    }

    #[test]
    fn ligature_feature_string_counts_as_on() {
        assert!(parse_editor_font(r#"{"editor.fontLigatures": "'ss01'"}"#).unwrap().ligatures);
    }

    #[test]
    fn wrong_types_fall_back_per_key() {
        let s = parse_editor_font(r#"{"editor.fontSize": "big", "editor.fontFamily": 3, "editor.fontLigatures": true}"#).unwrap();
        assert_eq!((s.size, s.families[0].as_str(), s.ligatures), (14.0, "Consolas", true));
    }

    #[test]
    fn broken_json_is_an_error() {
        assert!(parse_editor_font("{ \"editor.fontSize\": ").is_err());
    }

    #[test]
    fn empty_workbench_settings_default_to_dark_2026() {
        let s = parse_workbench_settings("{}").unwrap();
        assert_eq!(s, WorkbenchSettings::default());
        assert_eq!(s.color_theme, "Dark 2026");
    }

    #[test]
    fn reads_color_theme_with_comments() {
        let s = parse_workbench_settings(
            r#"{
                // Theme
                "workbench.colorTheme": "Monokai",
            }"#,
        )
        .unwrap();
        assert_eq!(s.color_theme, "Monokai");
    }

    #[test]
    fn wrong_type_color_theme_falls_back_to_default() {
        let s = parse_workbench_settings(r#"{"workbench.colorTheme": 42}"#).unwrap();
        assert_eq!(s.color_theme, "Dark 2026");
    }

    #[test]
    fn icon_theme_defaults_to_vs_seti() {
        assert_eq!(parse_workbench_settings("{}").unwrap().icon_theme.as_deref(), Some("vs-seti"));
    }

    #[test]
    fn reads_icon_theme_and_null_means_none() {
        let s = parse_workbench_settings(r#"{"workbench.iconTheme": "material-icon-theme"}"#).unwrap();
        assert_eq!(s.icon_theme.as_deref(), Some("material-icon-theme"));
        assert_eq!(parse_workbench_settings(r#"{"workbench.iconTheme": null}"#).unwrap().icon_theme, None);
    }

    #[test]
    fn wrong_type_icon_theme_falls_back_to_default() {
        let s = parse_workbench_settings(r#"{"workbench.iconTheme": 42}"#).unwrap();
        assert_eq!(s.icon_theme.as_deref(), Some("vs-seti"));
    }

    #[test]
    fn broken_json_for_workbench_settings_is_an_error() {
        assert!(parse_workbench_settings("{ \"workbench.colorTheme\": ").is_err());
    }
}
