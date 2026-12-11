//! Activation-event evaluation for code extensions.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use edoctsur_extensions::BUILTIN_COVERED;
use globset::{GlobBuilder, GlobSetBuilder};
use serde_json::Value;

pub use crate::init_data::ExtDesc;

/// Returns true when the manifest declares a Node `main` entry point and `id`
/// is not covered by a built-in language server.
pub fn is_code_extension(manifest: &Value, id: &str) -> bool {
    let has_main = manifest
        .get("main")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    if !has_main {
        return false;
    }
    !BUILTIN_COVERED
        .iter()
        .any(|(covered, _)| covered.eq_ignore_ascii_case(id))
}

/// True when the manifest's `main` resolves to a file under `dir`, the way Node resolves it
/// (as given, then `.js`, `.cjs`, then `index.js` in a folder). Built-in extensions copied
/// for their grammars keep `main` but ship without their JS; those must never start Node.
pub fn main_file_exists(manifest: &Value, dir: &Path) -> bool {
    let Some(main) = manifest.get("main").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return false;
    };
    let p = dir.join(main);
    let with_ext = |ext: &str| {
        let mut s = p.clone().into_os_string();
        s.push(ext);
        PathBuf::from(s)
    };
    p.is_file() || with_ext(".js").is_file() || with_ext(".cjs").is_file() || p.join("index.js").is_file()
}

/// Returns declared `activationEvents` plus implicit events derived from
/// `contributes`, deduplicated in first-seen order.
pub fn activation_events(manifest: &Value) -> Vec<String> {
    let mut events = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |ev: String| {
        if seen.insert(ev.clone()) {
            events.push(ev);
        }
    };

    if let Some(arr) = manifest.get("activationEvents").and_then(Value::as_array) {
        for item in arr {
            if let Some(s) = item.as_str()
                && !s.is_empty()
            {
                push(s.to_owned());
            }
        }
    }

    let Some(contributes) = manifest.get("contributes").and_then(Value::as_object) else {
        return events;
    };

    if let Some(v) = contributes.get("commands") {
        for item in items(v) {
            if let Some(id) = non_empty_str(item, "command") {
                push(format!("onCommand:{id}"));
            }
        }
    }

    if let Some(v) = contributes.get("languages") {
        for item in items(v) {
            if let Some(id) = non_empty_str(item, "id") {
                push(format!("onLanguage:{id}"));
            }
        }
    }

    if let Some(views) = contributes.get("views").and_then(Value::as_object) {
        for list in views.values() {
            for item in items(list) {
                if let Some(id) = non_empty_str(item, "id") {
                    push(format!("onView:{id}"));
                }
            }
        }
    }

    if let Some(v) = contributes.get("customEditors") {
        for item in items(v) {
            if let Some(vt) = non_empty_str(item, "viewType") {
                push(format!("onCustomEditor:{vt}"));
            }
        }
    }

    if let Some(v) = contributes.get("terminal") {
        for term in items(v) {
            if let Some(profiles) = term.get("profiles") {
                for profile in items(profiles) {
                    if let Some(id) = non_empty_str(profile, "id") {
                        push(format!("onTerminalProfile:{id}"));
                    }
                }
            }
        }
    }

    if let Some(v) = contributes.get("authentication") {
        for item in items(v) {
            if let Some(id) = non_empty_str(item, "id") {
                push(format!("onAuthenticationRequest:{id}"));
            }
        }
    }

    if let Some(v) = contributes.get("walkthroughs") {
        for item in items(v) {
            if let Some(id) = non_empty_str(item, "id") {
                push(format!("onWalkthrough:{id}"));
            }
        }
    }

    events
}

/// Returns the ids of code extensions listening for `event`.
/// `*` matches only when `event == "*"`.
pub fn matching(exts: &[ExtDesc], event: &str) -> Vec<String> {
    exts.iter()
        .filter(|ext| is_code_extension(&ext.manifest, &ext.id))
        .filter(|ext| activation_events(&ext.manifest).iter().any(|e| e == event))
        .map(|ext| ext.id.clone())
        .collect()
}

/// Returns the ids of code extensions with a `workspaceContains:` pattern
/// matching any folder-relative path in `files`.
pub fn workspace_contains(exts: &[ExtDesc], files: &[PathBuf]) -> Vec<String> {
    if files.is_empty() {
        return Vec::new();
    }
    let normalized: Vec<String> = files.iter().map(|p| normalize_rel_path(p)).collect();

    exts.iter()
        .filter(|ext| is_code_extension(&ext.manifest, &ext.id))
        .filter(|ext| {
            let mut builder = GlobSetBuilder::new();
            let mut count = 0usize;
            for ev in activation_events(&ext.manifest) {
                let Some(raw) = ev.strip_prefix("workspaceContains:") else {
                    continue;
                };
                let pat = normalize_pattern(raw);
                if pat.is_empty() {
                    continue;
                }
                if let Ok(glob) = GlobBuilder::new(&pat).literal_separator(true).build() {
                    builder.add(glob);
                    count += 1;
                }
            }
            if count == 0 {
                return false;
            }
            let Ok(set) = builder.build() else {
                return false;
            };
            normalized.iter().any(|f| set.is_match(f))
        })
        .map(|ext| ext.id.clone())
        .collect()
}

fn items(v: &Value) -> &[Value] {
    match v {
        Value::Array(arr) => arr.as_slice(),
        Value::Object(_) => std::slice::from_ref(v),
        _ => &[],
    }
}

fn non_empty_str<'a>(obj: &'a Value, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn normalize_rel_path(p: &Path) -> String {
    normalize_pattern(&p.to_string_lossy())
}

fn normalize_pattern(raw: &str) -> String {
    let s = raw.replace('\\', "/");
    let mut trimmed = s.as_str();
    while let Some(rest) = trimmed
        .strip_prefix("./")
        .or_else(|| trimmed.strip_prefix('/'))
    {
        trimmed = rest;
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn desc(id: &str, manifest: Value) -> ExtDesc {
        ExtDesc {
            id: id.to_owned(),
            dir: PathBuf::from(format!("C:/fixture/ext/{id}")),
            manifest,
            builtin: false,
        }
    }

    #[test]
    fn main_file_must_exist() {
        let dir = std::env::temp_dir().join(format!("edoctsur-act-main-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("out")).unwrap();
        let m = json!({ "main": "./out/extension" });
        assert!(!main_file_exists(&m, &dir));
        std::fs::write(dir.join("out/extension.js"), "").unwrap();
        assert!(main_file_exists(&m, &dir));
        assert!(main_file_exists(&json!({ "main": "./out/extension.js" }), &dir));
        assert!(!main_file_exists(&json!({}), &dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn declarative_extension_is_not_code() {
        let manifest = json!({
            "name": "warm-theme",
            "contributes": {
                "themes": [{ "label": "Warm", "path": "./themes/warm.json" }]
            }
        });
        assert!(!is_code_extension(&manifest, "acme.warm-theme"));
    }

    #[test]
    fn browser_only_is_not_code() {
        let manifest = json!({
            "name": "web-only",
            "browser": "./dist/web/extension.js",
            "activationEvents": ["*"]
        });
        assert!(!is_code_extension(&manifest, "acme.web-only"));
    }

    #[test]
    fn covered_id_is_not_code() {
        let manifest = json!({
            "name": "rust-analyzer",
            "main": "./out/main.js",
            "activationEvents": ["onLanguage:rust"]
        });
        assert!(!is_code_extension(&manifest, "rust-lang.rust-analyzer"));
        assert!(!is_code_extension(&manifest, "Rust-Lang.Rust-Analyzer"));
    }

    #[test]
    fn implicit_events() {
        let manifest = json!({
            "main": "./out/ext.js",
            "contributes": {
                "commands": [
                    { "command": "a", "title": "A" },
                    { "command": "b", "title": "B" }
                ],
                "languages": [
                    { "id": "x" }
                ]
            }
        });
        let events = activation_events(&manifest);
        assert_eq!(events, vec!["onCommand:a", "onCommand:b", "onLanguage:x"]);
    }

    #[test]
    fn other_implicit_events() {
        let manifest = json!({
            "main": "./out/ext.js",
            "contributes": {
                "views": {
                    "explorer": [{ "id": "acme.tree" }],
                    "scm": [{ "id": "acme.changes" }]
                },
                "customEditors": [{ "viewType": "acme.hex" }],
                "terminal": { "profiles": [{ "id": "acme.shell" }] },
                "authentication": [{ "id": "acme.oauth" }],
                "walkthroughs": [{ "id": "acme.start" }]
            }
        });
        let events = activation_events(&manifest);
        assert!(events.contains(&"onView:acme.tree".to_owned()));
        assert!(events.contains(&"onView:acme.changes".to_owned()));
        assert!(events.contains(&"onCustomEditor:acme.hex".to_owned()));
        assert!(events.contains(&"onTerminalProfile:acme.shell".to_owned()));
        assert!(events.contains(&"onAuthenticationRequest:acme.oauth".to_owned()));
        assert!(events.contains(&"onWalkthrough:acme.start".to_owned()));
    }

    #[test]
    fn rainbow_csv_events() {
        let exts = vec![desc(
            "acme.rainbow-csv",
            json!({
                "main": "./extension.js",
                "activationEvents": [
                    "onLanguage:csv",
                    "onLanguage:tsv",
                    "onLanguage:csv (semicolon)",
                    "onLanguage:csv (pipe)",
                    "onLanguage:csv (whitespace)"
                ]
            }),
        )];
        assert_eq!(
            matching(&exts, "onLanguage:csv (semicolon)"),
            vec!["acme.rainbow-csv"]
        );
        assert!(matching(&exts, "onLanguage:csv (tab)").is_empty());
        assert_eq!(matching(&exts, "onLanguage:csv"), vec!["acme.rainbow-csv"]);
    }

    #[test]
    fn star_only_on_star() {
        let exts = vec![
            desc(
                "acme.eager",
                json!({
                    "main": "./out/ext.js",
                    "activationEvents": ["*"]
                }),
            ),
            desc(
                "acme.rust-helper",
                json!({
                    "main": "./out/ext.js",
                    "activationEvents": ["onLanguage:rust"]
                }),
            ),
        ];
        assert_eq!(matching(&exts, "*"), vec!["acme.eager"]);
        assert_eq!(matching(&exts, "onLanguage:rust"), vec!["acme.rust-helper"]);
        assert!(matching(&exts, "onStartupFinished").is_empty());
    }

    #[test]
    fn workspace_contains_root_and_glob() {
        let exts = vec![
            desc(
                "acme.cmake",
                json!({
                    "main": "./out/ext.js",
                    "activationEvents": ["workspaceContains:CMakeLists.txt"]
                }),
            ),
            desc(
                "acme.dotnet",
                json!({
                    "main": "./out/ext.js",
                    "activationEvents": ["workspaceContains:**/*.csproj"]
                }),
            ),
            desc(
                "acme.theme",
                json!({
                    "activationEvents": ["workspaceContains:CMakeLists.txt"]
                }),
            ),
        ];

        // Nested CMakeLists.txt must NOT match root-only pattern; nested .csproj MUST match **/*.csproj.
        let nested_only = vec![
            PathBuf::from("sub/CMakeLists.txt"),
            PathBuf::from("src\\App\\App.csproj"),
        ];
        assert_eq!(workspace_contains(&exts, &nested_only), vec!["acme.dotnet"]);

        // Root CMakeLists.txt matches acme.cmake, not declarative acme.theme.
        let root_cmake = vec![PathBuf::from("CMakeLists.txt")];
        assert_eq!(workspace_contains(&exts, &root_cmake), vec!["acme.cmake"]);

        // Root .csproj also matches **/*.csproj.
        let root_csproj = vec![PathBuf::from("App.csproj")];
        assert_eq!(workspace_contains(&exts, &root_csproj), vec!["acme.dotnet"]);
    }
}
