use crate::{Found, Import, ReportKind, ReportLine, parse_jsonc};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

pub fn read_vscode(found: &Found) -> Import {
    let mut import = Import::default();

    if let Some(text) = read_optional(
        &found.user_dir.join("settings.json"),
        "settings.json",
        &mut import.report,
    ) {
        match parse_jsonc(&text) {
            Ok(Value::Object(map)) => import.settings = map,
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
        &found.user_dir.join("keybindings.json"),
        "keybindings.json",
        &mut import.report,
    ) {
        match parse_jsonc(&text) {
            Ok(Value::Array(arr)) => import.keybindings = arr,
            Ok(Value::Null) => {}
            Ok(_) => import.report.push(ReportLine {
                kind: ReportKind::Failed,
                item: "keybindings.json".into(),
                note: "Expected a JSON array.".into(),
            }),
            Err(note) => import.report.push(ReportLine {
                kind: ReportKind::Failed,
                item: "keybindings.json".into(),
                note,
            }),
        }
    }

    read_snippets(&found.user_dir.join("snippets"), &mut import);
    check_profiles(&found.user_dir.join("profiles"), &mut import.report);

    if let Some(ext_dir) = &found.extensions_dir {
        read_extensions(ext_dir, &mut import);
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

/// Collects `.json` and `.code-snippets` files directly under `snippets/`.
/// Matches Code-OSS `vs/workbench/services/userDataProfile/browser/snippetsResource.ts:114-122`.
fn read_snippets(snippets_dir: &Path, import: &mut Import) {
    let entries = match fs::read_dir(snippets_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return,
        Err(e) => {
            import.report.push(ReportLine {
                kind: ReportKind::Failed,
                item: "snippets".into(),
                note: e.to_string(),
            });
            return;
        }
    };

    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_file() {
            continue;
        }
        let path = entry.path();
        let is_snippet = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("json") || ext.eq_ignore_ascii_case("code-snippets")
            });
        if is_snippet {
            import.snippets.push(path);
        }
    }
    import.snippets.sort();
}

/// Reports non-default VS Code profiles stored under `User/profiles/`.
/// Matches Code-OSS `vs/platform/userDataProfile/common/userDataProfile.ts:273`.
fn check_profiles(profiles_dir: &Path, report: &mut Vec<ReportLine>) {
    let Ok(mut entries) = fs::read_dir(profiles_dir) else {
        return;
    };
    if entries.any(|e| e.is_ok()) {
        report.push(ReportLine {
            kind: ReportKind::Skipped,
            item: "profiles".into(),
            note: "Profiles other than the default profile are not imported.".into(),
        });
    }
}

/// Reads `extensions.json` and filters entries marked in `.obsolete`.
/// Matches Code-OSS `vs/platform/extensionManagement/common/extensionsProfileScannerService.ts:23-29,230-280`,
/// `vs/platform/extensionManagement/node/extensionManagementService.ts:558,822-858`, and
/// `vs/platform/extensionManagement/common/extensionManagementUtil.ts:55-57`.
fn read_extensions(ext_dir: &Path, import: &mut Import) {
    let list_path = ext_dir.join("extensions.json");
    let text = match fs::read_to_string(&list_path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            import.report.push(ReportLine {
                kind: ReportKind::Skipped,
                item: "extensions.json".into(),
                note: format!("No extension list found at {}.", list_path.display()),
            });
            return;
        }
        Err(e) => {
            import.report.push(ReportLine {
                kind: ReportKind::Failed,
                item: "extensions.json".into(),
                note: e.to_string(),
            });
            return;
        }
    };

    let entries = match parse_jsonc(&text) {
        Ok(Value::Array(arr)) => arr,
        Ok(Value::Null) => return,
        Ok(_) => {
            import.report.push(ReportLine {
                kind: ReportKind::Failed,
                item: "extensions.json".into(),
                note: "Expected a JSON array.".into(),
            });
            return;
        }
        Err(note) => {
            import.report.push(ReportLine {
                kind: ReportKind::Failed,
                item: "extensions.json".into(),
                note,
            });
            return;
        }
    };

    let obsolete = read_obsolete(&ext_dir.join(".obsolete"));
    let mut seen = HashSet::new();

    for entry in entries {
        let Some(id) = entry
            .get("identifier")
            .and_then(|ident| ident.get("id"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let id_lower = id.to_ascii_lowercase();
        if id_lower.is_empty() || is_obsolete(&entry, &id_lower, &obsolete) {
            continue;
        }
        if seen.insert(id_lower.clone()) {
            import.extensions.push(id_lower);
        }
    }
}

fn read_obsolete(path: &Path) -> HashSet<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return HashSet::new();
    };
    let Ok(Value::Object(map)) = parse_jsonc(&text) else {
        return HashSet::new();
    };
    map.into_iter()
        .filter_map(|(k, v)| (v == Value::Bool(true)).then(|| k.to_ascii_lowercase()))
        .collect()
}

fn is_obsolete(entry: &Value, id_lower: &str, obsolete: &HashSet<String>) -> bool {
    if obsolete.is_empty() {
        return false;
    }
    if let Some(rel) = entry.get("relativeLocation").and_then(Value::as_str)
        && obsolete.contains(&rel.to_ascii_lowercase())
    {
        return true;
    }
    if let Some(version) = entry.get("version").and_then(Value::as_str) {
        if obsolete.contains(&format!("{id_lower}-{version}")) {
            return true;
        }
        if let Some(tp) = entry
            .get("metadata")
            .and_then(|m| m.get("targetPlatform"))
            .and_then(Value::as_str)
            && !tp.eq_ignore_ascii_case("undefined")
            && !tp.eq_ignore_ascii_case("universal")
            && obsolete.contains(&format!("{id_lower}-{version}-{}", tp.to_ascii_lowercase()))
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ReportKind, ReportLine, Source};
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::time::SystemTime;
    use tempfile::tempdir;

    fn make_found(user_dir: PathBuf, extensions_dir: Option<PathBuf>) -> Found {
        Found {
            source: Source::VsCode,
            user_dir,
            extensions_dir,
        }
    }

    #[test]
    fn reads_settings_keybindings_snippets_extensions() {
        let dir = tempdir().unwrap();
        let user = dir.path().join("User");
        let snippets = user.join("snippets");
        let exts = dir.path().join("extensions");
        fs::create_dir_all(&snippets).unwrap();
        fs::create_dir_all(&exts).unwrap();

        fs::write(
            user.join("settings.json"),
            r#"{
                // a comment
                "editor.fontSize": 15,
                "editor.tabSize": 2,
            }"#,
        )
        .unwrap();
        fs::write(
            user.join("keybindings.json"),
            r#"[
                { "key": "ctrl+k", "command": "a.cmd" },
                { "key": "ctrl+j", "command": "b.cmd", "when": "editorTextFocus" },
            ]"#,
        )
        .unwrap();
        let rust_snip = snippets.join("rust.json");
        let all_snip = snippets.join("all.code-snippets");
        fs::write(&rust_snip, "{}").unwrap();
        fs::write(&all_snip, "{}").unwrap();
        fs::write(snippets.join("ignore.txt"), "not a snippet").unwrap();

        fs::write(
            exts.join("extensions.json"),
            r#"[
                { "identifier": { "id": "A.B" }, "version": "1.0.0", "relativeLocation": "a.b-1.0.0" },
                { "identifier": { "id": "c.d" }, "version": "1.0.0", "relativeLocation": "c.d-1.0.0" },
                { "identifier": { "id": "e.f" }, "version": "2.1.0", "relativeLocation": "e.f-2.1.0" }
            ]"#,
        )
        .unwrap();
        fs::write(exts.join(".obsolete"), r#"{"c.d-1.0.0": true}"#).unwrap();

        let imp = read_vscode(&make_found(user, Some(exts)));
        assert_eq!(imp.settings.get("editor.fontSize"), Some(&json!(15)));
        assert_eq!(imp.settings.get("editor.tabSize"), Some(&json!(2)));
        assert_eq!(imp.keybindings.len(), 2);
        assert_eq!(imp.keybindings[0]["key"], json!("ctrl+k"));
        assert_eq!(imp.keybindings[1]["command"], json!("b.cmd"));
        assert_eq!(imp.snippets, vec![all_snip, rust_snip]);
        assert_eq!(imp.extensions, vec!["a.b", "e.f"]);
        assert!(imp.report.is_empty(), "unexpected report: {:?}", imp.report);
    }

    #[test]
    fn missing_extension_list_reported() {
        let dir = tempdir().unwrap();
        let user = dir.path().join("User");
        let exts = dir.path().join("extensions");
        fs::create_dir_all(&user).unwrap();
        fs::write(user.join("settings.json"), r#"{"editor.tabSize": 4}"#).unwrap();

        let imp = read_vscode(&make_found(user, Some(exts.clone())));
        let expected_path = exts.join("extensions.json");
        assert_eq!(imp.settings.get("editor.tabSize"), Some(&json!(4)));
        assert!(imp.extensions.is_empty());
        assert_eq!(
            imp.report,
            vec![ReportLine {
                kind: ReportKind::Skipped,
                item: "extensions.json".into(),
                note: format!("No extension list found at {}.", expected_path.display()),
            }]
        );
    }

    #[test]
    fn broken_file_is_reported() {
        let dir = tempdir().unwrap();
        let user = dir.path().join("User");
        let exts = dir.path().join("extensions");
        fs::create_dir_all(&user).unwrap();
        fs::create_dir_all(&exts).unwrap();
        fs::write(user.join("settings.json"), "{ not valid json").unwrap();
        fs::write(
            user.join("keybindings.json"),
            r#"[{ "key": "ctrl+p", "command": "workbench.action.quickOpen" }]"#,
        )
        .unwrap();
        fs::write(exts.join("extensions.json"), "[]").unwrap();

        let imp = read_vscode(&make_found(user, Some(exts)));
        assert!(imp.settings.is_empty());
        assert_eq!(imp.keybindings.len(), 1);
        assert_eq!(imp.report.len(), 1);
        assert_eq!(imp.report[0].kind, ReportKind::Failed);
        assert_eq!(imp.report[0].item, "settings.json");
    }

    #[test]
    fn profiles_are_reported() {
        let dir = tempdir().unwrap();
        let user = dir.path().join("User");
        let profile = user.join("profiles").join("x1");
        let exts = dir.path().join("extensions");
        fs::create_dir_all(&profile).unwrap();
        fs::create_dir_all(&exts).unwrap();
        fs::write(profile.join("settings.json"), r#"{"editor.tabSize": 8}"#).unwrap();
        fs::write(exts.join("extensions.json"), "[]").unwrap();

        let imp = read_vscode(&make_found(user, Some(exts)));
        assert!(imp.settings.is_empty());
        assert_eq!(
            imp.report,
            vec![ReportLine {
                kind: ReportKind::Skipped,
                item: "profiles".into(),
                note: "Profiles other than the default profile are not imported.".into(),
            }]
        );
    }

    #[test]
    fn source_untouched() {
        let dir = tempdir().unwrap();
        let user = dir.path().join("User");
        let snippets = user.join("snippets");
        let exts = dir.path().join("extensions");
        fs::create_dir_all(&snippets).unwrap();
        fs::create_dir_all(&exts).unwrap();

        let files = vec![
            (user.join("settings.json"), r#"{"editor.fontSize": 14}"#),
            (
                user.join("keybindings.json"),
                r#"[{"key":"ctrl+a","command":"selectAll"}]"#,
            ),
            (snippets.join("rs.json"), r#"{"fn":{"prefix":"fn","body":[]}}"#),
            (
                exts.join("extensions.json"),
                r#"[{"identifier":{"id":"pub.ext"},"version":"1.0.0"}]"#,
            ),
            (exts.join(".obsolete"), r#"{}"#),
        ];
        for (path, content) in &files {
            fs::write(path, content).unwrap();
        }

        let snapshot = |paths: &[(PathBuf, &str)]| -> Vec<(Vec<u8>, SystemTime)> {
            paths
                .iter()
                .map(|(p, _)| {
                    let bytes = fs::read(p).unwrap();
                    let mtime = fs::metadata(p).unwrap().modified().unwrap();
                    (bytes, mtime)
                })
                .collect()
        };

        let before = snapshot(&files);
        let _imp = read_vscode(&make_found(user, Some(exts)));
        let after = snapshot(&files);
        assert_eq!(before, after);
    }
}
