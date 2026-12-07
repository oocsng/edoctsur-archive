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
}
