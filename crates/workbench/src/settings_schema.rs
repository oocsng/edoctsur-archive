//! Settings metadata, table of contents and commonly-used list generated from Code-OSS.

use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SettingDef {
    pub key: String,
    pub category: String,
    pub label: String,
    pub description: String,
    pub markdown: bool,
    pub default: serde_json::Value,
    pub control: Control,
    #[serde(default)]
    pub policy: Option<String>,
    pub order: usize,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Control {
    Bool,
    Number {
        integer: bool,
        min: Option<f64>,
        max: Option<f64>,
    },
    Text,
    Enum {
        values: Vec<serde_json::Value>,
        descriptions: Vec<String>,
        markdown: bool,
    },
    ColorTheme,
    IconTheme,
    DefaultProfile,
    Complex,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TocNode {
    pub id: String,
    pub label: String,
    pub children: Vec<TocNode>,
    pub settings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schema {
    pub settings: Vec<SettingDef>,
    pub toc: Vec<TocNode>,
    pub commonly_used: Vec<String>,
}

pub fn schema() -> &'static Schema {
    static SCHEMA: OnceLock<Schema> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        serde_json::from_str(include_str!("../../../assets/settings/schema.json"))
            .expect("bundled settings schema is valid JSON")
    })
}

pub fn def(key: &str) -> Option<&'static SettingDef> {
    schema().settings.iter().find(|s| s.key == key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SUPPORTED_SETTINGS;

    #[test]
    fn schema_keys_match_supported() {
        let mut from_schema: Vec<&str> = schema().settings.iter().map(|s| s.key.as_str()).collect();
        from_schema.sort_unstable();
        let mut supported: Vec<&str> = SUPPORTED_SETTINGS.to_vec();
        supported.sort_unstable();
        assert_eq!(from_schema, supported);
    }

    #[test]
    fn extension_settings() {
        use serde_json::json;
        let auto = def("extensions.autoUpdate").expect("extensions.autoUpdate in schema");
        assert_eq!((auto.label.as_str(), auto.category.as_str()), ("Auto Update", "Extensions"));
        assert_eq!(auto.default, json!("on"));
        assert_eq!(auto.description, "Controls the automatic update behavior of extensions. The updates are fetched from Open VSX.");
        assert_eq!(auto.control, Control::Enum {
            values: vec![json!("on"), json!("off")],
            descriptions: vec![
                "Download and install updates automatically only for enabled extensions.".into(),
                "Extensions are not automatically updated.".into(),
            ],
            markdown: false,
        });
        let delay = def("extensions.autoUpdateDelay").expect("extensions.autoUpdateDelay in schema");
        assert_eq!(delay.default, json!(12));
        assert_eq!(delay.control, Control::Number { integer: false, min: Some(0.0), max: None });
        assert!(delay.markdown && delay.description.starts_with("Controls the delay in hours"));
        let check = def("extensions.autoCheckUpdates").expect("extensions.autoCheckUpdates in schema");
        assert_eq!((&check.default, &check.control), (&json!(true), &Control::Bool));
        assert!(check.description.starts_with("When enabled, automatically checks extensions for updates."));
        let allowed = def("extensions.allowed").expect("extensions.allowed in schema");
        assert_eq!((allowed.label.as_str(), allowed.category.as_str()), ("Allowed", "Extensions"));
        assert_eq!(allowed.default, json!("*"));
        assert_eq!(allowed.control, Control::Complex);
        assert_eq!(allowed.policy.as_deref(), Some("AllowedExtensions"));
        assert_eq!(auto.policy.as_deref(), Some("ExtensionsAutoUpdate"));
        assert_eq!(delay.policy.as_deref(), Some("ExtensionsAutoUpdateDelay"));
        assert!(allowed.markdown && allowed.description.starts_with("Specify a list of extensions that are allowed to use."));
    }

    #[test]
    fn font_size_def() {
        let d = def("editor.fontSize").expect("editor.fontSize in schema");
        assert_eq!(d.label, "Font Size");
        assert_eq!(d.category, "Editor");
        assert_eq!(d.default, serde_json::json!(14));
        assert_eq!(
            d.control,
            Control::Number {
                integer: false,
                min: Some(6.0),
                max: Some(100.0),
            }
        );
    }

    #[test]
    fn toc_has_text_editor_font() {
        let text_editor = schema()
            .toc
            .iter()
            .find(|n| n.label == "Text Editor")
            .expect("Text Editor TOC root");
        let font = text_editor
            .children
            .iter()
            .find(|n| n.label == "Font")
            .expect("Font TOC child");
        assert_eq!(
            font.settings,
            vec!["editor.fontFamily", "editor.fontLigatures", "editor.fontSize"]
        );
    }

    #[test]
    fn hover_delay_label() {
        let d = def("editor.hover.delay").expect("editor.hover.delay in schema");
        assert_eq!(d.category, "Editor › Hover");
        assert_eq!(d.label, "Delay");
    }

    #[test]
    fn commonly_used_starts_with_font_size() {
        assert_eq!(
            schema().commonly_used.first().map(String::as_str),
            Some("editor.fontSize")
        );
    }

    #[test]
    fn terminal_profile_settings_in_schema() {
        let wsl = def("terminal.integrated.useWslProfiles").expect("useWslProfiles in schema");
        assert_eq!(wsl.default, serde_json::json!(true));
        assert_eq!(wsl.control, Control::Bool);

        let default_prof =
            def("terminal.integrated.defaultProfile.windows").expect("defaultProfile.windows in schema");
        assert_eq!(default_prof.default, serde_json::Value::Null);
        assert_eq!(default_prof.control, Control::DefaultProfile);

        let profiles =
            def("terminal.integrated.profiles.windows").expect("profiles.windows in schema");
        assert_eq!(profiles.control, Control::Complex);
    }
}
