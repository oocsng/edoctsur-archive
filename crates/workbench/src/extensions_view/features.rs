//! The Features tab (`extensionFeaturesTab.ts`) and each contribution point's renderer.

use super::editor::part;
use crate::app::{Sash, Workbench};
use crate::colors::color;
use crate::editor_view::EditorFont;
use crate::exthost::ExtHostGlobal;
use crate::markdown;
use crate::scale::ui_scale;
use edoctsur_extensions::{Extension, contributions};
use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, rgba,
};
use serde_json::Value;
use std::path::PathBuf;

/// The list's width and least width, and the least width beside it.
pub(super) const LIST_WIDTH: f32 = 200.;
pub(crate) const LIST_MIN: f32 = 100.;
const VIEW_MIN: f32 = 500.;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Feature {
    pub(crate) label: &'static str,
    pub(crate) headers: Vec<&'static str>,
    pub(crate) rows: Vec<Vec<String>>,
    pub(crate) markdown: String,
    /// Columns drawn as a `<code>` chip.
    pub(crate) code: &'static [usize],
    /// Columns drawn as one chip per word.
    pub(crate) chips: &'static [usize],
}

/// `JSON.stringify(default ?? getDefaultValue(type), null, 2)`.
fn default_of(schema: &Value) -> String {
    let value = schema.get("default").cloned().unwrap_or_else(|| {
        let kind = schema["type"].as_str().or_else(|| schema["type"][0].as_str());
        match kind {
            Some("boolean") => Value::Bool(false),
            Some("integer" | "number") => 0.into(),
            Some("string") => "".into(),
            Some("array") => Value::Array(Vec::new()),
            Some("object") => Value::Object(Default::default()),
            _ => Value::Null,
        }
    });
    pretty(&value)
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

/// `value ?? '-'`.
fn or_dash(value: &Value) -> String {
    value.as_str().unwrap_or("-").to_string()
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn joined(value: &Value, separator: &str) -> String {
    list(value).filter_map(Value::as_str).collect::<Vec<_>>().join(separator)
}

/// A table of `rows`, when there are any.
fn table(label: &'static str, headers: &[&'static str], rows: Vec<Vec<String>>) -> Option<Feature> {
    (!rows.is_empty()).then(|| Feature { label, headers: headers.to_vec(), rows, ..Feature::default() })
}

fn coded(mut feature: Option<Feature>, code: &'static [usize], chips: &'static [usize]) -> Option<Feature> {
    if let Some(feature) = &mut feature {
        (feature.code, feature.chips) = (code, chips);
    }
    feature
}

fn markdown_feature(label: &'static str, markdown: String) -> Option<Feature> {
    (!markdown.is_empty()).then(|| Feature { label, markdown, ..Feature::default() })
}

/// One row per entry of `contributes.<point>`, ordered by the field `by` if given.
fn entries(contributes: &Value, point: &str, by: Option<&str>, row: impl Fn(&Value) -> Vec<String>) -> Vec<Vec<String>> {
    let mut all: Vec<&Value> = list(&contributes[point]).collect();
    if let Some(by) = by {
        all.sort_by_key(|v| text(&v[by]));
    }
    all.into_iter().map(row).collect()
}

/// `viewsContainers` and `views`: entries under the location they go to, ordered by id.
fn by_location(value: &Value, name: &str) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = value
        .as_object()
        .into_iter()
        .flatten()
        .flat_map(|(at, all)| list(all).map(move |v| vec![text(&v["id"]), text(&v[name]), at.clone()]))
        .collect();
    rows.sort();
    rows
}

/// Code-OSS `IExtensionFeaturesRegistry` feature IDs paired with their `features()` labels.
const FEATURE_MAP: [(&str, &str); 26] = [
    ("activationEvents", "Activation Events"),
    ("enabledApiProposals", "API Proposals"),
    ("authentication", "Authentication"),
    ("chatAgents", "Chat Agents"),
    ("chatInstructions", "Chat Instructions"),
    ("chatParticipants", "Chat Participants"),
    ("chatPlugins", "Chat Plugins"),
    ("chatPromptFiles", "Chat Prompt Files"),
    ("chatSkills", "Chat Skills"),
    ("colors", "Colors"),
    ("commands", "Commands"),
    ("customEditors", "Custom Editors"),
    ("debuggers", "Debuggers"),
    ("jsonValidation", "JSON Validation"),
    ("languageModelToolSets", "Language Model Tool Sets"),
    ("languageModelTools", "Language Model Tools"),
    ("localizations", "Language Packs"),
    ("mcp", "MCP Servers"),
    ("notebookRenderer", "Notebook Renderers"),
    ("notebooks", "Notebooks"),
    ("languages", "Programming Languages"),
    ("configuration", "Settings"),
    ("configurationDefaults", "Settings Default Overrides"),
    ("themes", "Themes"),
    ("viewsContainers", "View Containers"),
    ("views", "Views"),
];

pub(super) fn feature_ids() -> impl Iterator<Item = &'static str> {
    FEATURE_MAP.iter().map(|(id, _)| *id)
}

/// Whether `ext` contributes the registered feature `feature_id` (Code-OSS `@contribute:<id>`).
pub(super) fn has_feature(ext: &Extension, feature_id: &str) -> bool {
    let Some(&(_, label)) = FEATURE_MAP.iter().find(|(id, _)| *id == feature_id) else {
        return false;
    };
    features(&ext.id, &ext.manifest).iter().any(|f| f.label == label)
}

/// What the manifest contributes, by label.
pub(super) fn features(id: &str, manifest: &Value) -> Vec<Feature> {
    let extension = Extension { id: id.to_string(), dir: PathBuf::new(), builtin: false, manifest: manifest.clone() };
    let found = contributions(std::slice::from_ref(&extension));
    let contributes = &manifest["contributes"];

    let mut settings: Vec<Vec<String>> = found
        .configuration
        .iter()
        .flat_map(|c| &c.properties)
        .map(|(key, schema)| {
            let description = schema.get("markdownDescription").unwrap_or(&schema["description"]);
            vec![key.clone(), text(description), default_of(schema)]
        })
        .collect();
    settings.sort();
    let mut overrides: Vec<Vec<String>> = found
        .configuration_defaults
        .iter()
        .flat_map(|(key, value)| match key.strip_prefix('[') {
            Some(_) => {
                let languages = key.trim_matches(['[', ']']).split("][").collect::<Vec<_>>().join(", ");
                let inner = value.as_object().into_iter().flatten();
                inner.map(|(k, v)| vec![languages.clone(), k.clone(), pretty(v)]).collect()
            }
            None => vec![vec![String::new(), key.clone(), pretty(value)]],
        })
        .collect();
    overrides.sort_by(|a, b| a.first().cmp(&b.first()));

    // Keybindings of commands the extension doesn't declare are listed too, without a title.
    let mut ids: Vec<(String, String)> = found.commands.iter().map(|c| (c.command.clone(), c.title.clone())).collect();
    for binding in &found.keybindings {
        if !ids.iter().any(|(id, _)| *id == binding.command) {
            ids.push((binding.command.clone(), String::new()));
        }
    }
    ids.sort();
    let commands = ids.into_iter().map(|(command, title)| {
        let keys: Vec<String> = found.keybindings.iter().filter(|b| b.command == command).map(|b| crate::keymap::key_label(&b.key.to_ascii_lowercase().replace('+', "-"))).collect();
        let mut contexts: Vec<&str> = found
            .menus
            .iter()
            .filter(|(menu, items)| *menu != "commandPalette" && items.iter().any(|i| i.command == command))
            .map(|(menu, _)| menu.as_str())
            .collect();
        contexts.sort_unstable();
        let hidden = found
            .menus
            .get("commandPalette")
            .is_some_and(|items| items.iter().any(|i| i.command == command && i.when.as_deref() == Some("false")));
        if !hidden {
            contexts.insert(0, "commandPalette");
        }
        vec![command, title, keys.join(", "), contexts.join(", ")]
    });

    let mut colors: Vec<Vec<String>> = found
        .colors
        .iter()
        .map(|c| {
            let contrast = c.high_contrast.clone().unwrap_or_default();
            vec![c.id.clone(), c.description.clone(), c.dark.clone(), c.light.clone(), contrast]
        })
        .collect();
    colors.sort();

    let mut themes = String::new();
    for (key, title) in [("themes", "Color Themes"), ("iconThemes", "File Icon Themes"), ("productIconThemes", "Product Icon Themes")] {
        let labels: String = list(&contributes[key]).map(|t| format!("- {}\n", text(&t["label"]))).collect();
        if !labels.is_empty() {
            themes.push_str(&format!("### {title}\n\n{labels}\n"));
        }
    }

    // Declared languages, then the ones only a grammar or snippets name.
    let grammars: Vec<&str> = list(&contributes["grammars"]).filter_map(|g| g["language"].as_str()).collect();
    let snippets: Vec<&str> = list(&contributes["snippets"]).filter_map(|s| s["language"].as_str()).collect();
    let mark = |on: bool| if on { "\u{2714}\u{FE0E}" } else { "\u{2014}" }.to_string();
    let mut languages: Vec<(String, String, String)> = found
        .languages
        .iter()
        .map(|l| (l.id.clone(), l.aliases.first().unwrap_or(&l.id).clone(), l.extensions.join(" ")))
        .collect();
    for &other in grammars.iter().chain(&snippets) {
        if !languages.iter().any(|(id, ..)| id == other) {
            languages.push((other.to_string(), other.to_string(), String::new()));
        }
    }
    languages.sort();
    let languages = languages.into_iter().map(|(id, name, extensions)| {
        let (grammar, snippet) = (mark(grammars.contains(&id.as_str())), mark(snippets.contains(&id.as_str())));
        vec![id, name, extensions, grammar, snippet]
    });

    let names = |value: &Value| list(value).filter_map(Value::as_str).map(|v| format!("- `{v}`\n")).collect::<String>();
    let proposals = manifest.get("originalEnabledApiProposals").unwrap_or(&manifest["enabledApiProposals"]);

    let file = |v: &Value| vec![or_dash(&v["name"]), or_dash(&v["description"]), text(&v["path"])];
    let chat_files = |label, point| table(label, &["Name", "Description", "Path"], entries(contributes, point, None, file));

    let participants = list(&contributes["chatParticipants"]).filter(|p| p["isDefault"] != true).map(|p| {
        let commands: Vec<String> = list(&p["commands"]).map(|c| format!("/{}", text(&c["name"]))).collect();
        let commands = if commands.is_empty() { "-".to_string() } else { commands.join("\n") };
        vec![format!("@{}", text(&p["name"])), text(&p["fullName"]), or_dash(&p["description"]), commands]
    });
    let priority = |v: &Value| match v.as_object() {
        Some(by) => by.iter().map(|(editor, p)| format!("{editor}: {}", text(p))).collect::<Vec<_>>().join(", "),
        None => text(v),
    };
    let editors = entries(contributes, "customEditors", None, |v| {
        let patterns: Vec<&str> = list(&v["selector"]).filter_map(|s| s["filenamePattern"].as_str()).collect();
        vec![text(&v["viewType"]), priority(&v["priority"]), patterns.join(", ")]
    });
    let validation = entries(contributes, "jsonValidation", None, |v| {
        let files = if v["fileMatch"].is_array() { joined(&v["fileMatch"], ", ") } else { text(&v["fileMatch"]) };
        vec![files, text(&v["url"])]
    });
    let tools = entries(contributes, "languageModelTools", None, |v| {
        let description = v["userDescription"].as_str().map_or_else(|| text(&v["modelDescription"]), str::to_string);
        vec![text(&v["name"]), text(&v["displayName"]), description]
    });
    let tool_sets = entries(contributes, "languageModelToolSets", None, |v| {
        let reference = v["referenceName"].as_str().map_or_else(|| "none".to_string(), |r| format!("#{r}"));
        vec![text(&v["name"]), reference, joined(&v["tools"], ", "), text(&v["description"])]
    });

    let mut out: Vec<Feature> = [
        markdown_feature("Activation Events", names(&manifest["activationEvents"])),
        markdown_feature("API Proposals", names(proposals)),
        table("Authentication", &["Label", "ID", "MCP Authorization Servers"], entries(contributes, "authentication", Some("label"), |v| {
            vec![text(&v["label"]), text(&v["id"]), joined(&v["authorizationServerGlobs"], ",\n")]
        })),
        chat_files("Chat Agents", "chatAgents"),
        chat_files("Chat Instructions", "chatInstructions"),
        table("Chat Participants", &["Name", "Full Name", "Description", "Commands"], participants.collect()),
        table("Chat Plugins", &["Path", "When"], entries(contributes, "chatPlugins", None, |v| vec![text(&v["path"]), or_dash(&v["when"])])),
        chat_files("Chat Prompt Files", "chatPromptFiles"),
        chat_files("Chat Skills", "chatSkills"),
        coded(table("Colors", &["ID", "Description", "Dark Default", "Light Default", "High Contrast Default"], colors), &[0, 2, 3, 4], &[]),
        coded(table("Commands", &["ID", "Title", "Keyboard Shortcuts", "Menu Contexts"], commands.collect()), &[0], &[3]),
        table("Custom Editors", &["View Type", "Priority", "Filename Pattern"], editors),
        table("Debuggers", &["Name", "Type"], entries(contributes, "debuggers", None, |v| vec![text(&v["label"]), text(&v["type"])])),
        coded(table("JSON Validation", &["File Match", "Schema"], validation), &[0], &[]),
        coded(table("Language Model Tool Sets", &["Name", "Reference Name", "Tools", "Description"], tool_sets), &[0, 1], &[]),
        coded(table("Language Model Tools", &["Name", "Display Name", "Description"], tools), &[0], &[]),
        table("Language Packs", &["Language ID", "Language Name", "Language Name (Localized)"], entries(contributes, "localizations", Some("languageId"), |v| {
            vec![text(&v["languageId"]), text(&v["languageName"]), text(&v["localizedLanguageName"])]
        })),
        coded(table("MCP Servers", &["ID", "Name"], entries(contributes, "mcpServerDefinitionProviders", None, |v| vec![text(&v["id"]), text(&v["label"])])), &[0], &[]),
        table("Notebook Renderers", &["Name", "Mimetypes"], entries(contributes, "notebookRenderer", Some("displayName"), |v| {
            vec![text(&v["displayName"]), joined(&v["mimeTypes"], ",")]
        })),
        table("Notebooks", &["ID", "Name"], entries(contributes, "notebooks", Some("type"), |v| vec![text(&v["type"]), text(&v["displayName"])])),
        coded(table("Programming Languages", &["ID", "Name", "File Extensions", "Grammar", "Snippets"], languages.collect()), &[], &[2]),
        coded(table("Settings", &["ID", "Description", "Default"], settings), &[0, 2], &[]),
        coded(table("Settings Default Overrides", &["Languages", "Setting", "Override Value"], overrides), &[1, 2], &[]),
        markdown_feature("Themes", themes),
        table("View Containers", &["ID", "Title", "Where"], by_location(&contributes["viewsContainers"], "title")),
        table("Views", &["ID", "Name", "Where"], by_location(&contributes["views"], "name")),
    ]
    .into_iter()
    .flatten()
    .collect();
    // Code-OSS `localeCompare`: case doesn't order.
    out.sort_by_key(|f| f.label.to_lowercase());
    out
}

/// Code-OSS "Runtime Status", for an extension the running host has.
pub(super) fn runtime_status(id: &str, manifest: &Value, cx: &App) -> Option<Feature> {
    let host = cx.try_global::<ExtHostGlobal>()?.0.read(cx);
    if !host.hosts(id) || (manifest["main"].is_null() && manifest["browser"].is_null()) {
        return None;
    }
    let activation = match host.activation(id) {
        None => "Not yet activated".to_string(),
        Some(a) => match a.startup {
            true => format!("Activated on Startup: `{}ms`", a.call),
            false => format!("Activated by `{}` event: `{}ms`", a.event, a.call),
        },
    };
    let mut markdown = format!("### Activation\n\n{activation}");
    let errors = host.runtime_errors(id);
    if !errors.is_empty() {
        markdown.push_str(&format!("\n\n### Uncaught Errors ({})", errors.len()));
        errors.iter().for_each(|e| markdown.push_str(&format!("\n\n{e}")));
    }
    Some(Feature { label: "Runtime Status", markdown, ..Feature::default() })
}

impl Workbench {
    /// The list, its sash and the picked feature, in `width` (unscaled) of room.
    pub(super) fn render_extension_features(&mut self, id: &str, features: &[Feature], width: f32, font: &EditorFont, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let picked = self.extensions.editors.get(id).map_or(0, |e| e.feature).min(features.len().saturating_sub(1));
        let hover = color(cx, "list.hoverBackground");
        let line = color(cx, "panelSection.border");
        // The list gives way before the view goes under its least width.
        self.extensions.feature_list_max = (width - VIEW_MIN).max(LIST_MIN);
        let list_width = self.extensions.feature_list_width.clamp(LIST_MIN, self.extensions.feature_list_max);
        let rows = features.iter().enumerate().map(|(i, feature)| {
            let id = id.to_string();
            part(format!("ext-feature:{}", feature.label))
                .id(feature.label)
                .flex_none()
                .h(px(22. * s))
                .line_height(px(22. * s))
                .px(px(10. * s))
                .truncate()
                .cursor_pointer()
                .map(|d| match i == picked {
                    true => d.bg(color(cx, "list.activeSelectionBackground")).text_color(color(cx, "list.activeSelectionForeground")),
                    false => d.hover(move |d| d.bg(hover)),
                })
                .child(feature.label)
                .on_click(cx.listener(move |wb, _, _, cx| {
                    if let Some(editor) = wb.extensions.editors.get_mut(&id) {
                        editor.feature = i;
                        cx.notify();
                    }
                }))
        });
        let list = part("ext-feature-list")
            .id("ext-feature-list")
            .flex_none()
            .w(px(list_width * s))
            .h_full()
            .pl(px(24. * s))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .children(rows);
        // The separator, with a wider grip over it.
        let sash = div().relative().flex_none().w(px(1.)).h_full().bg(line).child(
            part("ext-feature-sash")
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(-2. * s))
                .w(px(4. * s))
                .cursor_col_resize()
                .on_mouse_down(MouseButton::Left, cx.listener(|wb, ev: &gpui::MouseDownEvent, _, cx| {
                    wb.sash = Some(Sash::Features { last_x: ev.position.x.into() });
                    cx.stop_propagation();
                })),
        );
        let view = features.get(picked).map(|feature| {
            let mut view = div()
                .id(SharedString::from(format!("ext-feature-view:{id}:{}", feature.label)))
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scroll()
                .pl(px(24. * s))
                .pr(px(10. * s))
                .flex()
                .flex_col()
                .text_size(px(13. * s))
                .child(div().flex_none().text_size(px(26. * s)).line_height(px(32. * s)).font_weight(FontWeight::SEMIBOLD).py(px(10. * s)).child(feature.label));
            if !feature.headers.is_empty() {
                let cell = |column: usize, value: &str| {
                    let cell = div().flex_1().min_w_0().pl(px(4. * s)).pr(px(16. * s)).py(px(2. * s));
                    let chip = |text: &str| markdown::code_chip(text.to_string(), font, 13. * s, s);
                    if value.is_empty() {
                        cell
                    } else if feature.code.contains(&column) {
                        cell.child(div().flex().child(chip(value)))
                    } else if feature.chips.contains(&column) {
                        let words = value.split([' ', ',']).filter(|w| !w.is_empty());
                        cell.child(div().flex().flex_wrap().gap(px(4. * s)).children(words.map(chip)))
                    } else {
                        cell.child(value.to_string())
                    }
                };
                let head = div()
                    .flex()
                    .border_b_1()
                    .border_color(line)
                    .font_weight(FontWeight::SEMIBOLD)
                    .children(feature.headers.iter().map(|h| div().flex_1().min_w_0().pl(px(4. * s)).pr(px(16. * s)).py(px(2. * s)).child(*h)));
                view = view.child(head).children(feature.rows.iter().enumerate().map(|(n, row)| {
                    div()
                        .flex()
                        .when(n % 2 == 0, |d| d.bg(rgba(0x8282820a)))
                        .children(row.iter().enumerate().map(|(column, value)| cell(column, value)))
                }));
            }
            if !feature.markdown.is_empty() {
                let blocks = markdown::parse_document(&feature.markdown);
                view = view.child(markdown::render_feature(&blocks, font, cx));
            }
            view
        });
        div().size_full().pt(px(14. * s)).flex().child(list).child(sash).children(view).into_any_element()
    }
}
