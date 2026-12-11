use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value};

use crate::Extension;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanguageContribution {
    pub id: String,
    pub extensions: Vec<String>,
    pub filenames: Vec<String>,
    pub filename_patterns: Vec<String>,
    pub first_line: Option<String>,
    pub aliases: Vec<String>,
    pub configuration: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrammarContribution {
    pub language: Option<String>,
    pub scope_name: String,
    pub path: PathBuf,
    pub embedded_languages: BTreeMap<String, String>,
    pub injection_to: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeContribution {
    pub id: String,
    pub label: String,
    pub ui_theme: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconThemeContribution {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigurationContribution {
    pub ext_id: String,
    pub title: String,
    pub properties: Vec<(String, Value)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorContribution {
    pub id: String,
    pub description: String,
    pub light: String,
    pub dark: String,
    pub high_contrast: Option<String>,
    pub high_contrast_light: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contributions {
    pub languages: Vec<LanguageContribution>,
    pub grammars: Vec<GrammarContribution>,
    pub themes: Vec<ThemeContribution>,
    pub icon_themes: Vec<IconThemeContribution>,
    pub configuration: Vec<ConfigurationContribution>,
    pub configuration_defaults: Vec<(String, Value)>,
    pub colors: Vec<ColorContribution>,
}

/// Extracts declarative contributions from scanned extensions.
/// Relative paths in `package.json` are resolved against each extension's directory.
/// Multiple language contributions with the same id are merged in scan order.
pub fn contributions(exts: &[Extension]) -> Contributions {
    let mut out = Contributions::default();
    let mut lang_index: HashMap<String, usize> = HashMap::new();

    for ext in exts {
        let Some(contributes) = ext.manifest.get("contributes").and_then(Value::as_object) else {
            continue;
        };
        collect_languages(contributes, &ext.dir, &mut out.languages, &mut lang_index);
        collect_grammars(contributes, &ext.dir, &mut out.grammars);
        collect_themes(contributes, &ext.dir, &mut out.themes);
        collect_icon_themes(contributes, &ext.dir, &mut out.icon_themes);
        collect_configuration(contributes, ext, &mut out.configuration);
        collect_configuration_defaults(contributes, &mut out.configuration_defaults);
        collect_colors(contributes, &mut out.colors);
    }

    out
}

fn collect_languages(
    contributes: &Map<String, Value>,
    ext_dir: &Path,
    out: &mut Vec<LanguageContribution>,
    index: &mut HashMap<String, usize>,
) {
    let Some(items) = contributes.get("languages").and_then(Value::as_array) else {
        return;
    };
    for item in items.iter().filter_map(Value::as_object) {
        let Some(id) = non_empty_str(item, "id") else {
            continue;
        };
        let extensions = string_vec(item, "extensions");
        let filenames = string_vec(item, "filenames");
        let filename_patterns = string_vec(item, "filenamePatterns");
        let first_line = non_empty_str(item, "firstLine").map(str::to_owned);
        let aliases = string_vec(item, "aliases");
        let configuration = non_empty_str(item, "configuration").map(|p| resolve_path(ext_dir, p));

        if let Some(&idx) = index.get(id) {
            let existing = &mut out[idx];
            extend_unique(&mut existing.extensions, extensions);
            extend_unique(&mut existing.filenames, filenames);
            extend_unique(&mut existing.filename_patterns, filename_patterns);
            extend_unique(&mut existing.aliases, aliases);
            if first_line.is_some() {
                existing.first_line = first_line;
            }
            if configuration.is_some() {
                existing.configuration = configuration;
            }
        } else {
            let mut lang = LanguageContribution {
                id: id.to_owned(),
                extensions: Vec::new(),
                filenames: Vec::new(),
                filename_patterns: Vec::new(),
                first_line,
                aliases: Vec::new(),
                configuration,
            };
            extend_unique(&mut lang.extensions, extensions);
            extend_unique(&mut lang.filenames, filenames);
            extend_unique(&mut lang.filename_patterns, filename_patterns);
            extend_unique(&mut lang.aliases, aliases);
            index.insert(lang.id.clone(), out.len());
            out.push(lang);
        }
    }
}

fn collect_grammars(
    contributes: &Map<String, Value>,
    ext_dir: &Path,
    out: &mut Vec<GrammarContribution>,
) {
    let Some(items) = contributes.get("grammars").and_then(Value::as_array) else {
        return;
    };
    for item in items.iter().filter_map(Value::as_object) {
        let Some(scope_name) = non_empty_str(item, "scopeName") else {
            continue;
        };
        let Some(rel_path) = non_empty_str(item, "path") else {
            continue;
        };
        let language = non_empty_str(item, "language").map(str::to_owned);
        let embedded_languages = item
            .get("embeddedLanguages")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        let injection_to = string_vec(item, "injectTo");

        out.push(GrammarContribution {
            language,
            scope_name: scope_name.to_owned(),
            path: resolve_path(ext_dir, rel_path),
            embedded_languages,
            injection_to,
        });
    }
}

fn collect_themes(
    contributes: &Map<String, Value>,
    ext_dir: &Path,
    out: &mut Vec<ThemeContribution>,
) {
    let Some(items) = contributes.get("themes").and_then(Value::as_array) else {
        return;
    };
    for item in items.iter().filter_map(Value::as_object) {
        let Some(rel_path) = non_empty_str(item, "path") else {
            continue;
        };
        let id_opt = non_empty_str(item, "id");
        let label_opt = non_empty_str(item, "label");
        let Some(label) = label_opt.or(id_opt) else {
            continue;
        };
        let id = id_opt.unwrap_or(label);
        let ui_theme = non_empty_str(item, "uiTheme").unwrap_or("vs-dark");

        out.push(ThemeContribution {
            id: id.to_owned(),
            label: label.to_owned(),
            ui_theme: ui_theme.to_owned(),
            path: resolve_path(ext_dir, rel_path),
        });
    }
}

fn collect_icon_themes(
    contributes: &Map<String, Value>,
    ext_dir: &Path,
    out: &mut Vec<IconThemeContribution>,
) {
    let Some(items) = contributes.get("iconThemes").and_then(Value::as_array) else {
        return;
    };
    for item in items.iter().filter_map(Value::as_object) {
        let Some(id) = non_empty_str(item, "id") else {
            continue;
        };
        let Some(rel_path) = non_empty_str(item, "path") else {
            continue;
        };
        let label = non_empty_str(item, "label").unwrap_or(id);

        out.push(IconThemeContribution {
            id: id.to_owned(),
            label: label.to_owned(),
            path: resolve_path(ext_dir, rel_path),
        });
    }
}

fn collect_configuration(
    contributes: &Map<String, Value>,
    ext: &Extension,
    out: &mut Vec<ConfigurationContribution>,
) {
    let Some(cfg) = contributes.get("configuration") else {
        return;
    };
    let fallback_title = ext
        .manifest
        .get("displayName")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            ext.manifest
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or(&ext.id);

    let mut push_one = |obj: &Map<String, Value>| {
        let Some(props) = obj.get("properties").and_then(Value::as_object) else {
            return;
        };
        if props.is_empty() {
            return;
        }
        let title = non_empty_str(obj, "title").unwrap_or(fallback_title).to_owned();
        let properties = props
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        out.push(ConfigurationContribution {
            ext_id: ext.id.clone(),
            title,
            properties,
        });
    };

    match cfg {
        Value::Object(obj) => push_one(obj),
        Value::Array(arr) => {
            for item in arr.iter().filter_map(Value::as_object) {
                push_one(item);
            }
        }
        _ => {}
    }
}

fn collect_configuration_defaults(
    contributes: &Map<String, Value>,
    out: &mut Vec<(String, Value)>,
) {
    let Some(defaults) = contributes
        .get("configurationDefaults")
        .and_then(Value::as_object)
    else {
        return;
    };
    for (k, v) in defaults {
        out.push((k.clone(), v.clone()));
    }
}

fn collect_colors(contributes: &Map<String, Value>, out: &mut Vec<ColorContribution>) {
    let Some(items) = contributes.get("colors").and_then(Value::as_array) else {
        return;
    };
    for item in items.iter().filter_map(Value::as_object) {
        let Some(id) = non_empty_str(item, "id") else {
            continue;
        };
        let Some(defaults) = item.get("defaults").and_then(Value::as_object) else {
            continue;
        };
        let Some(light) = defaults.get("light").and_then(Value::as_str) else {
            continue;
        };
        let Some(dark) = defaults.get("dark").and_then(Value::as_str) else {
            continue;
        };
        let description = item
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let high_contrast = defaults
            .get("highContrast")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let high_contrast_light = defaults
            .get("highContrastLight")
            .and_then(Value::as_str)
            .map(str::to_owned);
        out.push(ColorContribution {
            id: id.to_owned(),
            description,
            light: light.to_owned(),
            dark: dark.to_owned(),
            high_contrast,
            high_contrast_light,
        });
    }
}

fn non_empty_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn string_vec(obj: &Map<String, Value>, key: &str) -> Vec<String> {
    obj.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn extend_unique(dst: &mut Vec<String>, src: Vec<String>) {
    for item in src {
        if !dst.contains(&item) {
            dst.push(item);
        }
    }
}

fn resolve_path(ext_dir: &Path, rel: &str) -> PathBuf {
    let mut out = ext_dir.to_path_buf();
    for comp in Path::new(rel).components() {
        if comp != Component::CurDir {
            out.push(comp);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn skips_malformed_contribution_entries_without_panicking() {
        let ext = Extension {
            id: "test.weird".into(),
            dir: PathBuf::from("ext-dir"),
            builtin: false,
            manifest: json!({
                "contributes": {
                    "languages": [null, {}, {"id": ""}, {"id": "ok", "extensions": [".ok", 42]}],
                    "grammars": [{"scopeName": "no.path"}, {"path": "./a.json"}, {"scopeName": "source.ok", "path": "./ok.json", "embeddedLanguages": {"a": "b", "bad": 1}}],
                    "themes": [{"path": "./no-label.json"}, {"label": "No Path"}, {"label": "Good", "path": "./t.json"}],
                    "iconThemes": [{"id": "no-path"}, {"id": "ok-icons", "path": "./i.json"}]
                }
            }),
        };
        let c = contributions(&[ext]);
        assert_eq!(c.languages.len(), 1);
        assert_eq!(c.languages[0].extensions, vec![".ok"]);
        assert_eq!(c.grammars.len(), 1);
        assert_eq!(c.grammars[0].embedded_languages.get("a").map(String::as_str), Some("b"));
        assert_eq!(c.themes.len(), 1);
        assert_eq!(c.themes[0].id, "Good");
        assert_eq!(c.themes[0].ui_theme, "vs-dark");
        assert_eq!(c.icon_themes.len(), 1);
        assert_eq!(c.icon_themes[0].label, "ok-icons");
    }

    #[test]
    fn array_and_object_configuration_both_read() {
        let ext_obj = Extension {
            id: "acme.lens".into(),
            dir: PathBuf::from("C:/fixture/ext/lens"),
            builtin: false,
            manifest: json!({
                "displayName": "Lens",
                "contributes": {
                    "configuration": {
                        "title": "Error Lens",
                        "properties": {
                            "errorLens.enabled": { "type": "boolean", "default": true },
                            "errorLens.delay": { "type": "number", "default": 0 }
                        }
                    },
                    "configurationDefaults": {
                        "[csv]": { "editor.wordWrap": "off" }
                    }
                }
            }),
        };
        let ext_arr = Extension {
            id: "acme.multi".into(),
            dir: PathBuf::from("C:/fixture/ext/multi"),
            builtin: false,
            manifest: json!({
                "displayName": "Multi",
                "contributes": {
                    "configuration": [
                        {
                            "title": "Section A",
                            "properties": {
                                "multi.alpha": { "type": "string", "default": "a" }
                            }
                        },
                        {
                            "properties": {
                                "multi.beta": { "type": "boolean", "default": false }
                            }
                        }
                    ]
                }
            }),
        };

        let c = contributions(&[ext_obj, ext_arr]);
        assert_eq!(c.configuration.len(), 3);
        assert_eq!(c.configuration[0].ext_id, "acme.lens");
        assert_eq!(c.configuration[0].title, "Error Lens");
        let keys0: Vec<&str> = c.configuration[0]
            .properties
            .iter()
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(keys0, vec!["errorLens.enabled", "errorLens.delay"]);

        assert_eq!(c.configuration[1].ext_id, "acme.multi");
        assert_eq!(c.configuration[1].title, "Section A");
        assert_eq!(c.configuration[2].ext_id, "acme.multi");
        assert_eq!(c.configuration[2].title, "Multi");
        assert_eq!(c.configuration[2].properties[0].0, "multi.beta");

        assert_eq!(c.configuration_defaults.len(), 1);
        assert_eq!(c.configuration_defaults[0].0, "[csv]");
    }

    #[test]
    fn colors_contribution_reads_defaults_and_skips_incomplete() {
        let ext = Extension {
            id: "acme.rainbow".into(),
            dir: PathBuf::from("C:/fixture/ext/rainbow"),
            builtin: false,
            manifest: json!({
                "contributes": {
                    "colors": [
                        {
                            "id": "rainbowtrack2",
                            "description": "Column 2",
                            "defaults": {
                                "light": "#112233",
                                "dark": "#445566",
                                "highContrast": "#778899"
                            }
                        },
                        { "id": "missing.defaults" },
                        { "id": "missing.dark", "defaults": { "light": "#000000" } }
                    ]
                }
            }),
        };
        let c = contributions(&[ext]);
        assert_eq!(c.colors.len(), 1);
        assert_eq!(c.colors[0].id, "rainbowtrack2");
        assert_eq!(c.colors[0].light, "#112233");
        assert_eq!(c.colors[0].dark, "#445566");
        assert_eq!(c.colors[0].high_contrast.as_deref(), Some("#778899"));
        assert_eq!(c.colors[0].high_contrast_light, None);
    }
}
