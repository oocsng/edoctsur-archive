use crate::{Found, Import, ReportKind, ReportLine, parse_jsonc};
use serde_json::{Map, Value, json};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

/// Direct 1:1 Zed -> VS Code setting name mappings.
const DIRECT_SETTINGS: &[(&str, &str)] = &[
    ("buffer_font_size", "editor.fontSize"),
    ("tab_size", "editor.tabSize"),
    ("preferred_line_length", "editor.wordWrapColumn"),
    (
        "remove_trailing_whitespace_on_save",
        "files.trimTrailingWhitespace",
    ),
    ("ensure_final_newline_on_save", "files.insertFinalNewline"),
];

/// Zed action -> VS Code command id mappings.
const ACTIONS: &[(&str, &str)] = &[
    ("command_palette::Toggle", "workbench.action.showCommands"),
    ("file_finder::Toggle", "workbench.action.quickOpen"),
    ("go_to_line::Toggle", "workbench.action.gotoLine"),
    (
        "workspace::ToggleLeftDock",
        "workbench.action.toggleSidebarVisibility",
    ),
    ("workspace::ToggleBottomDock", "workbench.action.togglePanel"),
    (
        "terminal_panel::Toggle",
        "workbench.action.terminal.toggleTerminal",
    ),
    (
        "terminal_panel::ToggleFocus",
        "workbench.action.terminal.toggleTerminal",
    ),
    ("workspace::NewTerminal", "workbench.action.terminal.new"),
    (
        "workspace::NewFile",
        "workbench.action.files.newUntitledFile",
    ),
    ("workspace::Open", "workbench.action.files.openFolder"),
    ("workspace::Save", "workbench.action.files.save"),
    ("workspace::SaveAs", "workbench.action.files.saveAs"),
    (
        "pane::CloseActiveItem",
        "workbench.action.closeActiveEditor",
    ),
    ("pane::ActivateNextItem", "workbench.action.nextEditor"),
    (
        "pane::ActivatePreviousItem",
        "workbench.action.previousEditor",
    ),
    ("pane::DeploySearch", "workbench.action.findInFiles"),
    ("buffer_search::Deploy", "actions.find"),
    ("project_panel::ToggleFocus", "workbench.view.explorer"),
    ("diagnostics::Deploy", "workbench.actions.view.problems"),
    ("zed::OpenSettings", "workbench.action.openSettings"),
    (
        "zed::OpenKeymap",
        "workbench.action.openGlobalKeybindings",
    ),
    ("editor::Undo", "undo"),
    ("editor::Redo", "redo"),
    ("editor::Cut", "editor.action.clipboardCutAction"),
    ("editor::Copy", "editor.action.clipboardCopyAction"),
    ("editor::Paste", "editor.action.clipboardPasteAction"),
    ("editor::SelectAll", "editor.action.selectAll"),
    ("editor::GoToDefinition", "editor.action.revealDefinition"),
    ("editor::FindAllReferences", "editor.action.goToReferences"),
    ("editor::Rename", "editor.action.rename"),
    ("editor::Format", "editor.action.formatDocument"),
    ("editor::ToggleComments", "editor.action.commentLine"),
    ("editor::Hover", "editor.action.showHover"),
    ("editor::ShowCompletions", "editor.action.triggerSuggest"),
    ("editor::ToggleCodeActions", "editor.action.quickFix"),
    ("editor::MoveLineUp", "editor.action.moveLinesUpAction"),
    ("editor::MoveLineDown", "editor.action.moveLinesDownAction"),
    (
        "editor::DuplicateLineDown",
        "editor.action.copyLinesDownAction",
    ),
    ("editor::DeleteLine", "editor.action.deleteLines"),
    (
        "editor::SelectNext",
        "editor.action.addSelectionToNextFindMatch",
    ),
    (
        "editor::AddSelectionAbove",
        "editor.action.insertCursorAbove",
    ),
    (
        "editor::AddSelectionBelow",
        "editor.action.insertCursorBelow",
    ),
    ("editor::ToggleFold", "editor.toggleFold"),
];

pub fn read_zed(found: &Found, known_themes: &[String]) -> Import {
    let mut import = Import::default();

    if let Some(text) = read_optional(
        &found.user_dir.join("settings.json"),
        "settings.json",
        &mut import.report,
    ) {
        match parse_jsonc(&text) {
            Ok(Value::Object(map)) => map_settings(&map, known_themes, &mut import),
            Ok(Value::Null) => {}
            Ok(_) => import.report.push(ReportLine {
                kind: ReportKind::Failed,
                item: "settings.json".into(),
                note: "Expected a JSON object.".into(),
            }),
            Err(note) => import.report.push(ReportLine {
                kind: ReportKind::Failed,
                item: "settings.json".into(),
                note,
            }),
        }
    }

    if let Some(text) = read_optional(
        &found.user_dir.join("keymap.json"),
        "keymap.json",
        &mut import.report,
    ) {
        match parse_jsonc(&text) {
            Ok(Value::Array(arr)) => map_keymap(&arr, &mut import),
            Ok(Value::Null) => {}
            Ok(_) => import.report.push(ReportLine {
                kind: ReportKind::Failed,
                item: "keymap.json".into(),
                note: "Expected a JSON array.".into(),
            }),
            Err(note) => import.report.push(ReportLine {
                kind: ReportKind::Failed,
                item: "keymap.json".into(),
                note,
            }),
        }
    }

    import
}

fn read_optional(path: &Path, item: &str, report: &mut Vec<ReportLine>) -> Option<String> {
    match fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => {
            report.push(ReportLine {
                kind: ReportKind::Failed,
                item: item.into(),
                note: e.to_string(),
            });
            None
        }
    }
}

fn report_unmapped(report: &mut Vec<ReportLine>, item: impl Into<String>, note: impl Into<String>) {
    report.push(ReportLine {
        kind: ReportKind::NotAvailable,
        item: item.into(),
        note: note.into(),
    });
}

fn map_line_height(value: &Value) -> Option<Value> {
    match value {
        Value::String(s) if s == "comfortable" => Some(json!(1.618)),
        Value::String(s) if s == "standard" => Some(json!(1.3)),
        Value::Object(obj) => obj
            .get("custom")
            .filter(|v| v.is_number())
            .cloned(),
        _ => None,
    }
}

fn map_settings(map: &Map<String, Value>, known_themes: &[String], import: &mut Import) {
    let fallbacks: Vec<&str> = map
        .get("buffer_font_fallbacks")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    for (key, value) in map {
        if let Some((_, vs_key)) = DIRECT_SETTINGS.iter().find(|(z, _)| z == key) {
            import.settings.insert((*vs_key).into(), value.clone());
            continue;
        }

        match key.as_str() {
            "buffer_font_family" => {
                if let Some(family) = value.as_str() {
                    let mut parts = vec![family];
                    parts.extend(&fallbacks);
                    import
                        .settings
                        .insert("editor.fontFamily".into(), Value::String(parts.join(", ")));
                } else {
                    report_unmapped(&mut import.report, key, "No equivalent.");
                }
            }
            "buffer_font_fallbacks" => {
                if !map.contains_key("buffer_font_family") && !fallbacks.is_empty() {
                    import.settings.insert(
                        "editor.fontFamily".into(),
                        Value::String(fallbacks.join(", ")),
                    );
                }
            }
            "buffer_line_height" => {
                if let Some(lh) = map_line_height(value) {
                    import.settings.insert("editor.lineHeight".into(), lh);
                } else {
                    report_unmapped(&mut import.report, key, "No equivalent.");
                }
            }
            "hard_tabs" => {
                if let Some(b) = value.as_bool() {
                    import
                        .settings
                        .insert("editor.insertSpaces".into(), Value::Bool(!b));
                } else {
                    report_unmapped(&mut import.report, key, "No equivalent.");
                }
            }
            "soft_wrap" => {
                let mapped = value.as_str().and_then(|s| match s {
                    "none" | "prefer_line" => Some("off"),
                    "editor_width" => Some("on"),
                    "bounded" => Some("bounded"),
                    "preferred_line_length" => Some("wordWrapColumn"),
                    _ => None,
                });
                if let Some(v) = mapped {
                    import
                        .settings
                        .insert("editor.wordWrap".into(), Value::String(v.into()));
                } else {
                    report_unmapped(&mut import.report, key, "No equivalent.");
                }
            }
            "show_whitespaces" => {
                let valid = value.as_str().filter(|s| {
                    matches!(*s, "selection" | "none" | "all" | "boundary" | "trailing")
                });
                if let Some(v) = valid {
                    import
                        .settings
                        .insert("editor.renderWhitespace".into(), Value::String(v.into()));
                } else {
                    report_unmapped(&mut import.report, key, "No equivalent.");
                }
            }
            // Format-on-save modes match Code-OSS `vs/workbench/contrib/files/browser/files.contribution.ts:396-409`.
            "format_on_save" => match value.as_str() {
                Some("on") => {
                    import
                        .settings
                        .insert("editor.formatOnSave".into(), Value::Bool(true));
                }
                Some("off") => {
                    import
                        .settings
                        .insert("editor.formatOnSave".into(), Value::Bool(false));
                }
                Some("modifications") => {
                    import
                        .settings
                        .insert("editor.formatOnSave".into(), Value::Bool(true));
                    import.settings.insert(
                        "editor.formatOnSaveMode".into(),
                        Value::String("modifications".into()),
                    );
                }
                Some("modifications_if_available") => {
                    import
                        .settings
                        .insert("editor.formatOnSave".into(), Value::Bool(true));
                    import.settings.insert(
                        "editor.formatOnSaveMode".into(),
                        Value::String("modificationsIfAvailable".into()),
                    );
                }
                _ => report_unmapped(&mut import.report, key, "No equivalent."),
            },
            // Auto-save values match Code-OSS `vs/workbench/contrib/files/browser/files.contribution.ts:261-280`.
            "autosave" => match value {
                Value::String(s) if s == "off" => {
                    import
                        .settings
                        .insert("files.autoSave".into(), Value::String("off".into()));
                }
                Value::String(s) if s == "on_focus_change" => {
                    import.settings.insert(
                        "files.autoSave".into(),
                        Value::String("onFocusChange".into()),
                    );
                }
                Value::String(s) if s == "on_window_change" => {
                    import.settings.insert(
                        "files.autoSave".into(),
                        Value::String("onWindowChange".into()),
                    );
                }
                Value::Object(obj) => {
                    if let Some(ms) = obj
                        .get("after_delay")
                        .and_then(|d| d.get("milliseconds"))
                        .filter(|n| n.is_number())
                    {
                        import
                            .settings
                            .insert("files.autoSave".into(), Value::String("afterDelay".into()));
                        import
                            .settings
                            .insert("files.autoSaveDelay".into(), ms.clone());
                    } else {
                        report_unmapped(&mut import.report, key, "No equivalent.");
                    }
                }
                _ => report_unmapped(&mut import.report, key, "No equivalent."),
            },
            "cursor_blink" => {
                if let Some(b) = value.as_bool() {
                    let v = if b { "blink" } else { "solid" };
                    import
                        .settings
                        .insert("editor.cursorBlinking".into(), Value::String(v.into()));
                } else {
                    report_unmapped(&mut import.report, key, "No equivalent.");
                }
            }
            "relative_line_numbers" => match value {
                Value::String(s) if s == "enabled" || s == "wrapped" => {
                    if import.settings.get("editor.lineNumbers") != Some(&json!("off")) {
                        import
                            .settings
                            .insert("editor.lineNumbers".into(), Value::String("relative".into()));
                    }
                }
                Value::Bool(true) => {
                    if import.settings.get("editor.lineNumbers") != Some(&json!("off")) {
                        import
                            .settings
                            .insert("editor.lineNumbers".into(), Value::String("relative".into()));
                    }
                }
                Value::String(s) if s == "disabled" => {}
                Value::Bool(false) => {}
                _ => report_unmapped(&mut import.report, key, "No equivalent."),
            },
            "gutter" => map_gutter(value, import),
            "minimap" => map_minimap(value, import),
            "indent_guides" => map_indent_guides(value, import),
            "file_scan_exclusions" => {
                if let Some(arr) = value.as_array() {
                    let mut exclude = Map::new();
                    for entry in arr {
                        if let Some(glob) = entry.as_str()
                            && glob != "..."
                        {
                            exclude.insert(glob.into(), Value::Bool(true));
                        }
                    }
                    if !exclude.is_empty() {
                        import
                            .settings
                            .insert("files.exclude".into(), Value::Object(exclude));
                    }
                } else {
                    report_unmapped(&mut import.report, key, "No equivalent.");
                }
            }
            "theme" => map_theme(value, known_themes, import),
            "terminal" => map_terminal(value, import),
            "base_keymap" => {
                if value.as_str() != Some("VSCode") {
                    report_unmapped(&mut import.report, key, "No equivalent.");
                }
            }
            "vim_mode" => {
                if value.as_bool() == Some(true) {
                    report_unmapped(
                        &mut import.report,
                        "vim_mode",
                        "Vim mode needs the Vim extension (vscodevim.vim).",
                    );
                }
            }
            _ => report_unmapped(&mut import.report, key, "No equivalent."),
        }
    }
}

fn map_gutter(value: &Value, import: &mut Import) {
    let Some(obj) = value.as_object() else {
        report_unmapped(&mut import.report, "gutter", "No equivalent.");
        return;
    };
    for (sub, val) in obj {
        if sub == "line_numbers" {
            match val.as_bool() {
                Some(false) => {
                    import
                        .settings
                        .insert("editor.lineNumbers".into(), Value::String("off".into()));
                }
                Some(true) => {}
                None => report_unmapped(&mut import.report, "gutter.line_numbers", "No equivalent."),
            }
        } else {
            report_unmapped(&mut import.report, format!("gutter.{sub}"), "No equivalent.");
        }
    }
}

fn map_minimap(value: &Value, import: &mut Import) {
    let Some(obj) = value.as_object() else {
        report_unmapped(&mut import.report, "minimap", "No equivalent.");
        return;
    };
    for (sub, val) in obj {
        if sub == "show" {
            match val.as_str() {
                Some("never") => {
                    import
                        .settings
                        .insert("editor.minimap.enabled".into(), Value::Bool(false));
                }
                Some("always") => {
                    import
                        .settings
                        .insert("editor.minimap.enabled".into(), Value::Bool(true));
                }
                _ => report_unmapped(&mut import.report, "minimap.show", "No equivalent."),
            }
        } else {
            report_unmapped(
                &mut import.report,
                format!("minimap.{sub}"),
                "No equivalent.",
            );
        }
    }
}

fn map_indent_guides(value: &Value, import: &mut Import) {
    let Some(obj) = value.as_object() else {
        report_unmapped(&mut import.report, "indent_guides", "No equivalent.");
        return;
    };
    for (sub, val) in obj {
        if sub == "enabled" {
            if let Some(b) = val.as_bool() {
                import
                    .settings
                    .insert("editor.guides.indentation".into(), Value::Bool(b));
            } else {
                report_unmapped(
                    &mut import.report,
                    "indent_guides.enabled",
                    "No equivalent.",
                );
            }
        } else {
            report_unmapped(
                &mut import.report,
                format!("indent_guides.{sub}"),
                "No equivalent.",
            );
        }
    }
}

fn map_theme(value: &Value, known_themes: &[String], import: &mut Import) {
    let candidate = match value {
        Value::String(name) => Some(name.as_str()),
        Value::Object(obj) => {
            let mode = obj.get("mode").and_then(Value::as_str).unwrap_or("system");
            let field = if mode == "light" { "light" } else { "dark" };
            obj.get(field).and_then(Value::as_str)
        }
        _ => None,
    };

    let Some(name) = candidate else {
        report_unmapped(&mut import.report, "theme", "No equivalent.");
        return;
    };

    if known_themes.iter().any(|t| t == name) {
        import
            .settings
            .insert("workbench.colorTheme".into(), Value::String(name.into()));
    } else {
        report_unmapped(
            &mut import.report,
            "theme",
            format!("Theme \"{name}\" is not installed."),
        );
    }
}

fn map_terminal(value: &Value, import: &mut Import) {
    let Some(obj) = value.as_object() else {
        report_unmapped(&mut import.report, "terminal", "No equivalent.");
        return;
    };
    for (sub, val) in obj {
        match sub.as_str() {
            "font_family" if val.is_string() => {
                import
                    .settings
                    .insert("terminal.integrated.fontFamily".into(), val.clone());
            }
            "font_size" if val.is_number() => {
                import
                    .settings
                    .insert("terminal.integrated.fontSize".into(), val.clone());
            }
            "line_height" => {
                if let Some(lh) = map_line_height(val) {
                    import
                        .settings
                        .insert("terminal.integrated.lineHeight".into(), lh);
                } else {
                    report_unmapped(
                        &mut import.report,
                        "terminal.line_height",
                        "No equivalent.",
                    );
                }
            }
            _ => report_unmapped(
                &mut import.report,
                format!("terminal.{sub}"),
                "No equivalent.",
            ),
        }
    }
}

fn map_context(ctx: Option<&str>) -> Result<Option<&'static str>, &str> {
    match ctx.map(str::trim) {
        None | Some("") | Some("Workspace") | Some("Pane") => Ok(None),
        Some("Editor") | Some("Editor && mode == full") => Ok(Some("editorTextFocus")),
        Some("Terminal") => Ok(Some("terminalFocus")),
        Some("!Terminal") => Ok(Some("!terminalFocus")),
        Some("ProjectPanel") => Ok(Some("filesExplorerFocus")),
        Some(other) => Err(other),
    }
}

/// Converts a Zed keybinding string (e.g. `shift-alt-f`, `ctrl-k ctrl-s`) into
/// Code-OSS user-settings format (`ctrl+shift+alt+win+<key>`).
/// Modifier order and Windows `win` label match Code-OSS
/// `vs/base/common/keybindingLabels.ts:130-180`.
fn convert_keystroke(zed_key: &str) -> String {
    zed_key
        .split_whitespace()
        .map(convert_chord_part)
        .collect::<Vec<_>>()
        .join(" ")
}

fn convert_chord_part(part: &str) -> String {
    let mut ctrl = false;
    let mut shift = false;
    let mut alt = false;
    let mut win = false;
    let mut rest = part;

    loop {
        if let Some(next) = strip_prefix_ignore_ascii_case(rest, "ctrl-")
            && !next.is_empty()
        {
            ctrl = true;
            rest = next;
        } else if let Some(next) = strip_prefix_ignore_ascii_case(rest, "shift-")
            && !next.is_empty()
        {
            shift = true;
            rest = next;
        } else if let Some(next) = strip_prefix_ignore_ascii_case(rest, "alt-")
            && !next.is_empty()
        {
            alt = true;
            rest = next;
        } else if let Some(next) = strip_prefix_ignore_ascii_case(rest, "cmd-")
            .or_else(|| strip_prefix_ignore_ascii_case(rest, "super-"))
            .or_else(|| strip_prefix_ignore_ascii_case(rest, "win-"))
            && !next.is_empty()
        {
            win = true;
            rest = next;
        } else {
            break;
        }
    }

    let mut out = Vec::new();
    if ctrl {
        out.push("ctrl");
    }
    if shift {
        out.push("shift");
    }
    if alt {
        out.push("alt");
    }
    if win {
        out.push("win");
    }
    let key = rest.to_ascii_lowercase();
    out.push(&key);
    out.join("+")
}

fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &s[prefix.len()..])
}

fn describe_action(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Array(arr) => arr
            .first()
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| value.to_string()),
        _ => value.to_string(),
    }
}

fn map_keymap(blocks: &[Value], import: &mut Import) {
    for block in blocks {
        let Some(obj) = block.as_object() else {
            continue;
        };
        let Some(bindings) = obj.get("bindings").and_then(Value::as_object) else {
            continue;
        };
        let context_res = map_context(obj.get("context").and_then(Value::as_str));

        for (zed_key, action_val) in bindings {
            let when = match context_res {
                Ok(w) => w,
                Err(ctx) => {
                    report_unmapped(
                        &mut import.report,
                        format!("{zed_key}: {}", describe_action(action_val)),
                        format!("Unsupported context \"{ctx}\"."),
                    );
                    continue;
                }
            };

            match action_val {
                Value::String(action) => {
                    let Some((_, vs_cmd)) = ACTIONS.iter().find(|(z, _)| z == action) else {
                        report_unmapped(
                            &mut import.report,
                            format!("{zed_key}: {action}"),
                            "No equivalent command.",
                        );
                        continue;
                    };
                    let mut entry = Map::new();
                    entry.insert("key".into(), Value::String(convert_keystroke(zed_key)));
                    entry.insert("command".into(), Value::String((*vs_cmd).into()));
                    if let Some(w) = when {
                        entry.insert("when".into(), Value::String(w.into()));
                    }
                    import.keybindings.push(Value::Object(entry));
                }
                Value::Array(_) => {
                    report_unmapped(
                        &mut import.report,
                        format!("{zed_key}: {}", describe_action(action_val)),
                        "Action with arguments is not supported.",
                    );
                }
                Value::Null => {
                    report_unmapped(
                        &mut import.report,
                        format!("{zed_key}: null"),
                        "Unbinding (null) is not imported.",
                    );
                }
                _ => {
                    report_unmapped(
                        &mut import.report,
                        format!("{zed_key}: {}", describe_action(action_val)),
                        "No equivalent command.",
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ReportKind, ReportLine, Source};
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use tempfile::tempdir;

    fn make_found(user_dir: PathBuf) -> Found {
        Found {
            source: Source::Zed,
            user_dir,
            extensions_dir: None,
        }
    }

    fn read_settings(settings_json: &str, known_themes: &[&str]) -> Import {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("settings.json"), settings_json).unwrap();
        let themes: Vec<String> = known_themes.iter().map(|s| (*s).to_string()).collect();
        read_zed(&make_found(dir.path().to_path_buf()), &themes)
    }

    fn read_keymap(keymap_json: &str) -> Import {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("keymap.json"), keymap_json).unwrap();
        read_zed(&make_found(dir.path().to_path_buf()), &[])
    }

    #[test]
    fn maps_settings() {
        // Core scalar and nested settings
        let imp = read_settings(
            r#"{
                // Zed JSONC comment
                "buffer_font_family": "JetBrains Mono",
                "buffer_font_fallbacks": ["Fira Code", "Consolas"],
                "buffer_font_size": 15,
                "buffer_line_height": "comfortable",
                "tab_size": 2,
                "hard_tabs": true,
                "soft_wrap": "editor_width",
                "preferred_line_length": 100,
                "show_whitespaces": "boundary",
                "format_on_save": "on",
                "autosave": "on_focus_change",
                "remove_trailing_whitespace_on_save": true,
                "ensure_final_newline_on_save": false,
                "cursor_blink": false,
                "relative_line_numbers": "enabled",
                "minimap": { "show": "never" },
                "indent_guides": { "enabled": false },
                "file_scan_exclusions": ["**/*.log", "...", "dist/**"],
                "theme": "Solarized Dark",
                "terminal": {
                    "font_family": "Cascadia Mono",
                    "font_size": 13,
                    "line_height": "standard"
                },
                "base_keymap": "VSCode",
            }"#,
            &["Solarized Dark"],
        );

        assert_eq!(
            imp.settings.get("editor.fontFamily"),
            Some(&json!("JetBrains Mono, Fira Code, Consolas"))
        );
        assert_eq!(imp.settings.get("editor.fontSize"), Some(&json!(15)));
        assert_eq!(imp.settings.get("editor.lineHeight"), Some(&json!(1.618)));
        assert_eq!(imp.settings.get("editor.tabSize"), Some(&json!(2)));
        assert_eq!(imp.settings.get("editor.insertSpaces"), Some(&json!(false)));
        assert_eq!(imp.settings.get("editor.wordWrap"), Some(&json!("on")));
        assert_eq!(imp.settings.get("editor.wordWrapColumn"), Some(&json!(100)));
        assert_eq!(
            imp.settings.get("editor.renderWhitespace"),
            Some(&json!("boundary"))
        );
        assert_eq!(imp.settings.get("editor.formatOnSave"), Some(&json!(true)));
        assert_eq!(
            imp.settings.get("files.autoSave"),
            Some(&json!("onFocusChange"))
        );
        assert_eq!(
            imp.settings.get("files.trimTrailingWhitespace"),
            Some(&json!(true))
        );
        assert_eq!(
            imp.settings.get("files.insertFinalNewline"),
            Some(&json!(false))
        );
        assert_eq!(
            imp.settings.get("editor.cursorBlinking"),
            Some(&json!("solid"))
        );
        assert_eq!(
            imp.settings.get("editor.lineNumbers"),
            Some(&json!("relative"))
        );
        assert_eq!(
            imp.settings.get("editor.minimap.enabled"),
            Some(&json!(false))
        );
        assert_eq!(
            imp.settings.get("editor.guides.indentation"),
            Some(&json!(false))
        );
        assert_eq!(
            imp.settings.get("files.exclude"),
            Some(&json!({ "**/*.log": true, "dist/**": true }))
        );
        assert_eq!(
            imp.settings.get("workbench.colorTheme"),
            Some(&json!("Solarized Dark"))
        );
        assert_eq!(
            imp.settings.get("terminal.integrated.fontFamily"),
            Some(&json!("Cascadia Mono"))
        );
        assert_eq!(
            imp.settings.get("terminal.integrated.fontSize"),
            Some(&json!(13))
        );
        assert_eq!(
            imp.settings.get("terminal.integrated.lineHeight"),
            Some(&json!(1.3))
        );
        assert!(imp.report.is_empty(), "unexpected report: {:?}", imp.report);

        // Alternative variants for each multi-variant setting
        let imp = read_settings(
            r#"{
                "buffer_font_family": "Monospace",
                "buffer_line_height": "standard",
                "hard_tabs": false,
                "soft_wrap": "none",
                "show_whitespaces": "selection",
                "format_on_save": "off",
                "autosave": "off",
                "cursor_blink": true,
                "relative_line_numbers": "disabled",
                "gutter": { "line_numbers": false },
                "minimap": { "show": "always" },
                "terminal": { "line_height": { "custom": 1.45 } }
            }"#,
            &[],
        );
        assert_eq!(
            imp.settings.get("editor.fontFamily"),
            Some(&json!("Monospace"))
        );
        assert_eq!(imp.settings.get("editor.lineHeight"), Some(&json!(1.3)));
        assert_eq!(imp.settings.get("editor.insertSpaces"), Some(&json!(true)));
        assert_eq!(imp.settings.get("editor.wordWrap"), Some(&json!("off")));
        assert_eq!(
            imp.settings.get("editor.renderWhitespace"),
            Some(&json!("selection"))
        );
        assert_eq!(imp.settings.get("editor.formatOnSave"), Some(&json!(false)));
        assert_eq!(imp.settings.get("files.autoSave"), Some(&json!("off")));
        assert_eq!(
            imp.settings.get("editor.cursorBlinking"),
            Some(&json!("blink"))
        );
        assert_eq!(imp.settings.get("editor.lineNumbers"), Some(&json!("off")));
        assert_eq!(
            imp.settings.get("editor.minimap.enabled"),
            Some(&json!(true))
        );
        assert_eq!(
            imp.settings.get("terminal.integrated.lineHeight"),
            Some(&json!(1.45))
        );
        assert!(imp.report.is_empty(), "unexpected report: {:?}", imp.report);

        // Custom buffer_line_height, soft_wrap variants, format_on_save modes, autosave delay
        let imp = read_settings(
            r#"{
                "buffer_line_height": { "custom": 1.5 },
                "soft_wrap": "bounded",
                "show_whitespaces": "all",
                "format_on_save": "modifications",
                "autosave": { "after_delay": { "milliseconds": 750 } },
                "relative_line_numbers": "wrapped",
                "terminal": { "line_height": "comfortable" }
            }"#,
            &[],
        );
        assert_eq!(imp.settings.get("editor.lineHeight"), Some(&json!(1.5)));
        assert_eq!(imp.settings.get("editor.wordWrap"), Some(&json!("bounded")));
        assert_eq!(
            imp.settings.get("editor.renderWhitespace"),
            Some(&json!("all"))
        );
        assert_eq!(imp.settings.get("editor.formatOnSave"), Some(&json!(true)));
        assert_eq!(
            imp.settings.get("editor.formatOnSaveMode"),
            Some(&json!("modifications"))
        );
        assert_eq!(
            imp.settings.get("files.autoSave"),
            Some(&json!("afterDelay"))
        );
        assert_eq!(imp.settings.get("files.autoSaveDelay"), Some(&json!(750)));
        assert_eq!(
            imp.settings.get("editor.lineNumbers"),
            Some(&json!("relative"))
        );
        assert_eq!(
            imp.settings.get("terminal.integrated.lineHeight"),
            Some(&json!(1.618))
        );
        assert!(imp.report.is_empty(), "unexpected report: {:?}", imp.report);

        // Deprecated/older variants + remaining values
        let imp = read_settings(
            r#"{
                "soft_wrap": "preferred_line_length",
                "show_whitespaces": "trailing",
                "format_on_save": "modifications_if_available",
                "autosave": "on_window_change",
                "relative_line_numbers": true
            }"#,
            &[],
        );
        assert_eq!(
            imp.settings.get("editor.wordWrap"),
            Some(&json!("wordWrapColumn"))
        );
        assert_eq!(
            imp.settings.get("editor.renderWhitespace"),
            Some(&json!("trailing"))
        );
        assert_eq!(imp.settings.get("editor.formatOnSave"), Some(&json!(true)));
        assert_eq!(
            imp.settings.get("editor.formatOnSaveMode"),
            Some(&json!("modificationsIfAvailable"))
        );
        assert_eq!(
            imp.settings.get("files.autoSave"),
            Some(&json!("onWindowChange"))
        );
        assert_eq!(
            imp.settings.get("editor.lineNumbers"),
            Some(&json!("relative"))
        );
        assert!(imp.report.is_empty(), "unexpected report: {:?}", imp.report);

        // soft_wrap "prefer_line" (deprecated) -> "off", show_whitespaces "none", relative_line_numbers false -> nothing
        let imp = read_settings(
            r#"{
                "soft_wrap": "prefer_line",
                "show_whitespaces": "none",
                "relative_line_numbers": false
            }"#,
            &[],
        );
        assert_eq!(imp.settings.get("editor.wordWrap"), Some(&json!("off")));
        assert_eq!(
            imp.settings.get("editor.renderWhitespace"),
            Some(&json!("none"))
        );
        assert_eq!(imp.settings.get("editor.lineNumbers"), None);
        assert!(imp.report.is_empty(), "unexpected report: {:?}", imp.report);

        // minimap.show = "auto" and non-VSCode base_keymap are reported
        let imp = read_settings(
            r#"{
                "minimap": { "show": "auto" },
                "base_keymap": "JetBrains"
            }"#,
            &[],
        );
        assert_eq!(imp.settings.get("editor.minimap.enabled"), None);
        assert_eq!(imp.report.len(), 2);
        assert!(
            imp.report
                .iter()
                .any(|r| r.kind == ReportKind::NotAvailable && r.item == "minimap.show")
        );
        assert!(
            imp.report
                .iter()
                .any(|r| r.kind == ReportKind::NotAvailable && r.item == "base_keymap")
        );
    }

    #[test]
    fn maps_keymap() {
        let actions: &[(&str, &str)] = &[
            ("command_palette::Toggle", "workbench.action.showCommands"),
            ("file_finder::Toggle", "workbench.action.quickOpen"),
            ("go_to_line::Toggle", "workbench.action.gotoLine"),
            (
                "workspace::ToggleLeftDock",
                "workbench.action.toggleSidebarVisibility",
            ),
            ("workspace::ToggleBottomDock", "workbench.action.togglePanel"),
            (
                "terminal_panel::Toggle",
                "workbench.action.terminal.toggleTerminal",
            ),
            (
                "terminal_panel::ToggleFocus",
                "workbench.action.terminal.toggleTerminal",
            ),
            ("workspace::NewTerminal", "workbench.action.terminal.new"),
            (
                "workspace::NewFile",
                "workbench.action.files.newUntitledFile",
            ),
            ("workspace::Open", "workbench.action.files.openFolder"),
            ("workspace::Save", "workbench.action.files.save"),
            ("workspace::SaveAs", "workbench.action.files.saveAs"),
            (
                "pane::CloseActiveItem",
                "workbench.action.closeActiveEditor",
            ),
            ("pane::ActivateNextItem", "workbench.action.nextEditor"),
            (
                "pane::ActivatePreviousItem",
                "workbench.action.previousEditor",
            ),
            ("pane::DeploySearch", "workbench.action.findInFiles"),
            ("buffer_search::Deploy", "actions.find"),
            ("project_panel::ToggleFocus", "workbench.view.explorer"),
            ("diagnostics::Deploy", "workbench.actions.view.problems"),
            ("zed::OpenSettings", "workbench.action.openSettings"),
            (
                "zed::OpenKeymap",
                "workbench.action.openGlobalKeybindings",
            ),
            ("editor::Undo", "undo"),
            ("editor::Redo", "redo"),
            ("editor::Cut", "editor.action.clipboardCutAction"),
            ("editor::Copy", "editor.action.clipboardCopyAction"),
            ("editor::Paste", "editor.action.clipboardPasteAction"),
            ("editor::SelectAll", "editor.action.selectAll"),
            ("editor::GoToDefinition", "editor.action.revealDefinition"),
            ("editor::FindAllReferences", "editor.action.goToReferences"),
            ("editor::Rename", "editor.action.rename"),
            ("editor::Format", "editor.action.formatDocument"),
            ("editor::ToggleComments", "editor.action.commentLine"),
            ("editor::Hover", "editor.action.showHover"),
            ("editor::ShowCompletions", "editor.action.triggerSuggest"),
            ("editor::ToggleCodeActions", "editor.action.quickFix"),
            ("editor::MoveLineUp", "editor.action.moveLinesUpAction"),
            ("editor::MoveLineDown", "editor.action.moveLinesDownAction"),
            (
                "editor::DuplicateLineDown",
                "editor.action.copyLinesDownAction",
            ),
            ("editor::DeleteLine", "editor.action.deleteLines"),
            (
                "editor::SelectNext",
                "editor.action.addSelectionToNextFindMatch",
            ),
            (
                "editor::AddSelectionAbove",
                "editor.action.insertCursorAbove",
            ),
            (
                "editor::AddSelectionBelow",
                "editor.action.insertCursorBelow",
            ),
            ("editor::ToggleFold", "editor.toggleFold"),
        ];

        // Verify every action in the table
        let mut bindings = serde_json::Map::new();
        for (i, &(zed_action, _)) in actions.iter().enumerate() {
            bindings.insert(format!("ctrl-f{}", i + 1), json!(zed_action));
        }
        let doc = json!([{ "bindings": bindings }]);
        let imp = read_keymap(&doc.to_string());
        assert!(imp.report.is_empty(), "unexpected report: {:?}", imp.report);
        assert_eq!(imp.keybindings.len(), actions.len());
        for (i, &(_, vs_cmd)) in actions.iter().enumerate() {
            let expected_key = format!("ctrl+f{}", i + 1);
            assert!(
                imp.keybindings
                    .iter()
                    .any(|b| b["key"] == json!(expected_key) && b["command"] == json!(vs_cmd)),
                "missing mapping for {vs_cmd}"
            );
        }

        // Verify modifier order, chords, meta/win aliases, backtick, contexts, and unmapped/args/null
        let imp = read_keymap(
            r#"[
                {
                    "bindings": {
                        "ctrl-shift-p": "command_palette::Toggle",
                        "shift-alt-f": "editor::Format",
                        "alt-shift-ctrl-c": "editor::Copy",
                        "ctrl-k ctrl-s": "zed::OpenKeymap",
                        "cmd-p": "file_finder::Toggle",
                        "super-p": "file_finder::Toggle",
                        "win-p": "file_finder::Toggle",
                        "alt-`": "terminal_panel::Toggle"
                    }
                },
                {
                    "context": "Editor",
                    "bindings": { "ctrl-d": "editor::SelectNext" }
                },
                {
                    "context": "Editor && mode == full",
                    "bindings": { "ctrl-/": "editor::ToggleComments" }
                },
                {
                    "context": "Terminal",
                    "bindings": { "ctrl-shift-n": "workspace::NewTerminal" }
                },
                {
                    "context": "ProjectPanel",
                    "bindings": { "ctrl-e": "project_panel::ToggleFocus" }
                },
                {
                    "context": "!Terminal",
                    "bindings": { "ctrl-s": "workspace::Save" }
                },
                {
                    "context": "Workspace",
                    "bindings": { "ctrl-n": "workspace::NewFile" }
                },
                {
                    "context": "Pane",
                    "bindings": { "ctrl-w": "pane::CloseActiveItem" }
                },
                {
                    "context": "VimControl && !menu",
                    "bindings": { "ctrl-r": "editor::Redo" }
                },
                {
                    "bindings": {
                        "ctrl-1": ["editor::Foo", { "arg": true }],
                        "ctrl-2": "unknown::Action",
                        "ctrl-3": null
                    }
                }
            ]"#,
        );

        let expected = vec![
            json!({ "key": "ctrl+shift+p", "command": "workbench.action.showCommands" }),
            json!({ "key": "shift+alt+f", "command": "editor.action.formatDocument" }),
            json!({ "key": "ctrl+shift+alt+c", "command": "editor.action.clipboardCopyAction" }),
            json!({ "key": "ctrl+k ctrl+s", "command": "workbench.action.openGlobalKeybindings" }),
            json!({ "key": "win+p", "command": "workbench.action.quickOpen" }),
            json!({ "key": "win+p", "command": "workbench.action.quickOpen" }),
            json!({ "key": "win+p", "command": "workbench.action.quickOpen" }),
            json!({ "key": "alt+`", "command": "workbench.action.terminal.toggleTerminal" }),
            json!({ "key": "ctrl+d", "command": "editor.action.addSelectionToNextFindMatch", "when": "editorTextFocus" }),
            json!({ "key": "ctrl+/", "command": "editor.action.commentLine", "when": "editorTextFocus" }),
            json!({ "key": "ctrl+shift+n", "command": "workbench.action.terminal.new", "when": "terminalFocus" }),
            json!({ "key": "ctrl+e", "command": "workbench.view.explorer", "when": "filesExplorerFocus" }),
            json!({ "key": "ctrl+s", "command": "workbench.action.files.save", "when": "!terminalFocus" }),
            json!({ "key": "ctrl+n", "command": "workbench.action.files.newUntitledFile" }),
            json!({ "key": "ctrl+w", "command": "workbench.action.closeActiveEditor" }),
        ];

        assert_eq!(imp.keybindings.len(), expected.len());
        for exp in &expected {
            assert!(
                imp.keybindings.contains(exp),
                "missing expected keybinding {exp}, got {:?}",
                imp.keybindings
            );
        }

        // 4 reported items: unsupported context, action with args, unmapped action, null binding
        assert_eq!(imp.report.len(), 4, "report: {:?}", imp.report);
        assert!(imp.report.iter().all(|r| r.kind == ReportKind::NotAvailable));
        assert!(
            imp.report
                .iter()
                .any(|r| r.item.contains("ctrl-r") && r.item.contains("editor::Redo"))
        );
        assert!(
            imp.report
                .iter()
                .any(|r| r.item.contains("ctrl-1") && r.item.contains("editor::Foo"))
        );
        assert!(
            imp.report
                .iter()
                .any(|r| r.item.contains("ctrl-2") && r.item.contains("unknown::Action"))
        );
        assert!(
            imp.report
                .iter()
                .any(|r| r.item.contains("ctrl-3") && r.item.contains("null"))
        );
    }

    #[test]
    fn unmapped_setting_reported() {
        let imp = read_settings(
            r#"{
                "vim_mode": true,
                "telemetry": { "metrics": false },
                "languages": { "Rust": {} },
                "icon_theme": "Zed (Default)",
                "ui_font_size": 14,
                "buffer_font_features": { "calt": false }
            }"#,
            &[],
        );

        assert!(imp.settings.is_empty());
        assert!(imp.report.contains(&ReportLine {
            kind: ReportKind::NotAvailable,
            item: "vim_mode".into(),
            note: "Vim mode needs the Vim extension (vscodevim.vim).".into(),
        }));
        for key in [
            "telemetry",
            "languages",
            "icon_theme",
            "ui_font_size",
            "buffer_font_features",
        ] {
            assert!(
                imp.report.contains(&ReportLine {
                    kind: ReportKind::NotAvailable,
                    item: key.into(),
                    note: "No equivalent.".into(),
                }),
                "missing report for {key}: {:?}",
                imp.report
            );
        }
    }

    #[test]
    fn theme_only_when_known() {
        let imp = read_settings(r#"{ "theme": "Solarized Dark" }"#, &["Solarized Dark"]);
        assert_eq!(
            imp.settings.get("workbench.colorTheme"),
            Some(&json!("Solarized Dark"))
        );
        assert!(imp.report.is_empty());

        let imp = read_settings(r#"{ "theme": "One Dark" }"#, &["Solarized Dark"]);
        assert_eq!(imp.settings.get("workbench.colorTheme"), None);
        assert_eq!(imp.report.len(), 1);
        assert_eq!(imp.report[0].kind, ReportKind::NotAvailable);
        assert_eq!(imp.report[0].item, "theme");

        // Object form: system -> dark
        let imp = read_settings(
            r#"{ "theme": { "mode": "system", "light": "Solarized Light", "dark": "Solarized Dark" } }"#,
            &["Solarized Dark", "Solarized Light"],
        );
        assert_eq!(
            imp.settings.get("workbench.colorTheme"),
            Some(&json!("Solarized Dark"))
        );
        assert!(imp.report.is_empty());

        // Object form: dark -> dark
        let imp = read_settings(
            r#"{ "theme": { "mode": "dark", "light": "Solarized Light", "dark": "Solarized Dark" } }"#,
            &["Solarized Dark", "Solarized Light"],
        );
        assert_eq!(
            imp.settings.get("workbench.colorTheme"),
            Some(&json!("Solarized Dark"))
        );

        // Object form: light -> light
        let imp = read_settings(
            r#"{ "theme": { "mode": "light", "light": "Solarized Light", "dark": "Solarized Dark" } }"#,
            &["Solarized Dark", "Solarized Light"],
        );
        assert_eq!(
            imp.settings.get("workbench.colorTheme"),
            Some(&json!("Solarized Light"))
        );
    }
}
