use serde_json::Value;
use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::time::Duration;
use zip::ZipArchive;

const OPEN_VSX_API: &str = "https://open-vsx.org/api";
const TARGET_PLATFORM: &str = "win32-x64";
const MAX_VSIX_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtAction {
    Install,
    Covered(&'static str),
    MicrosoftOnly(Option<&'static str>),
}

/// Classifies an extension id (`publisher.name`, case-insensitive) into install,
/// covered by a built-in LSP server, or Microsoft-only (with optional open replacement).
pub fn classify(id: &str) -> ExtAction {
    let id = id.to_ascii_lowercase();

    for &(covered_id, builtin) in edoctsur_extensions::BUILTIN_COVERED {
        if id == covered_id {
            return ExtAction::Covered(builtin);
        }
    }

    match id.as_str() {
        "ms-python.vscode-pylance" => {
            return ExtAction::MicrosoftOnly(Some("basedpyright (built in)"));
        }
        "ms-vscode.cpptools" | "ms-vscode.cpptools-extension-pack" => {
            return ExtAction::MicrosoftOnly(Some("clangd (built in)"));
        }
        "ms-vscode.vscode-settings-sync" => return ExtAction::MicrosoftOnly(None),
        _ => {}
    }

    if id.starts_with("ms-vscode-remote.")
        || id.starts_with("ms-vscode.remote-")
        || id.starts_with("ms-vsliveshare.")
        || id.starts_with("github.copilot")
    {
        return ExtAction::MicrosoftOnly(None);
    }

    ExtAction::Install
}

/// Returns true if `<ext_dir>` contains a folder `<id>-<version>[-<platform>]` with a `package.json`.
/// Matches Code-OSS `vs/platform/extensionManagement/common/extensionManagementUtil.ts:30,55-57`.
pub fn installed(ext_dir: &Path, id: &str) -> bool {
    let Ok(entries) = fs::read_dir(ext_dir) else {
        return false;
    };
    let prefix = format!("{}-", id.to_ascii_lowercase());
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_ascii_lowercase) else {
            continue;
        };
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        if rest.as_bytes().first().is_some_and(u8::is_ascii_digit)
            && path.join("package.json").is_file()
        {
            return true;
        }
    }
    false
}

/// Performs an HTTP GET with a 30 s timeout and a generic User-Agent.
pub fn http_get(url: &str) -> Result<Vec<u8>, String> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("edoctsur")
        .build();
    let agent: ureq::Agent = config.into();
    let mut resp = agent.get(url).call().map_err(|e| match e {
        ureq::Error::StatusCode(code) => format!("HTTP {code}"),
        other => other.to_string(),
    })?;
    resp.body_mut()
        .with_config()
        .limit(MAX_VSIX_BYTES)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

/// Downloads and installs an extension from Open VSX into `<ext_dir>/<id>-<version>[-<platform>]`.
/// Returns the installed version string.
/// Matches Code-OSS `vs/platform/extensionManagement/common/extensionManagementUtil.ts:55-57`,
/// `vs/platform/extensionManagement/node/extensionManagementService.ts:646-687`, and
/// `vs/base/node/zip.ts:144-156`.
// shortcut: extensionDependencies and extensionPack are not resolved; the source's list already
// holds the extensions the user had installed. The Open VSX install in the extension-host plan
// adds resolution.
pub fn install(
    id: &str,
    ext_dir: &Path,
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<String, String> {
    let id_lower = id.to_ascii_lowercase();
    let Some((namespace, name)) = id_lower.split_once('.') else {
        return Err(format!("Invalid extension id: {id}"));
    };
    if !is_safe_segment(namespace) || !is_safe_segment(name) {
        return Err(format!("Invalid extension id: {id}"));
    }

    let platform_url = format!("{OPEN_VSX_API}/{namespace}/{name}/{TARGET_PLATFORM}");
    let plain_url = format!("{OPEN_VSX_API}/{namespace}/{name}");

    let meta_bytes = match fetch(&platform_url) {
        Ok(bytes) => bytes,
        Err(err) if is_not_found(&err) => match fetch(&plain_url) {
            Ok(bytes) => bytes,
            Err(err) if is_not_found(&err) => return Err("Not found on Open VSX.".into()),
            Err(err) => return Err(err),
        },
        Err(err) => return Err(err),
    };

    let meta: Value = serde_json::from_slice(&meta_bytes)
        .map_err(|e| format!("Invalid Open VSX metadata: {e}"))?;
    let version = meta
        .get("version")
        .and_then(Value::as_str)
        .filter(|v| is_safe_segment(v))
        .ok_or_else(|| "Open VSX metadata missing valid version.".to_string())?;
    let download_url = meta
        .get("files")
        .and_then(|f| f.get("download"))
        .and_then(Value::as_str)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| "Open VSX metadata missing download URL.".to_string())?;

    let folder_name = match meta.get("targetPlatform").and_then(Value::as_str) {
        Some(tp)
            if !tp.is_empty()
                && !tp.eq_ignore_ascii_case("universal")
                && !tp.eq_ignore_ascii_case("undefined") =>
        {
            if !is_safe_segment(tp) {
                return Err(format!("Invalid targetPlatform in metadata: {tp}"));
            }
            format!("{id_lower}-{version}-{}", tp.to_ascii_lowercase())
        }
        _ => format!("{id_lower}-{version}"),
    };

    let vsix_bytes = fetch(download_url)?;
    let mut archive = ZipArchive::new(Cursor::new(vsix_bytes))
        .map_err(|e| format!("Invalid VSIX archive: {e}"))?;

    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|e| format!("Invalid VSIX entry: {e}"))?;
        if file.enclosed_name().is_none() || !is_safe_zip_name(file.name()) {
            return Err(format!("Unsafe path in VSIX: {}", file.name()));
        }
    }

    fs::create_dir_all(ext_dir)
        .map_err(|e| format!("Failed to create extensions directory: {e}"))?;

    let temp_dir = ext_dir.join(format!(".import-{id_lower}"));
    if temp_dir.exists() {
        fs::remove_dir_all(&temp_dir)
            .map_err(|e| format!("Failed to clean temp folder: {e}"))?;
    }
    fs::create_dir_all(&temp_dir).map_err(|e| format!("Failed to create temp folder: {e}"))?;
    let mut guard = TempDirGuard::new(temp_dir.clone());

    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| format!("Failed to read VSIX entry: {e}"))?;
        let Some(enclosed) = file.enclosed_name() else {
            return Err(format!("Unsafe path in VSIX: {}", file.name()));
        };
        let Ok(rel) = enclosed.strip_prefix("extension") else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }

        let dest = temp_dir.join(rel);
        if file.is_dir() {
            fs::create_dir_all(&dest)
                .map_err(|e| format!("Failed to create directory {}: {e}", dest.display()))?;
        } else {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    format!("Failed to create directory {}: {e}", parent.display())
                })?;
            }
            let mut out = fs::File::create(&dest)
                .map_err(|e| format!("Failed to create file {}: {e}", dest.display()))?;
            io::copy(&mut file, &mut out)
                .map_err(|e| format!("Failed to extract {}: {e}", dest.display()))?;
        }
    }

    let final_dir = ext_dir.join(&folder_name);
    fs::rename(&temp_dir, &final_dir)
        .map_err(|e| format!("Failed to finalize extension folder: {e}"))?;
    guard.disarm();

    Ok(version.to_string())
}

fn is_not_found(err: &str) -> bool {
    err.contains("404")
}

fn is_safe_segment(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains(['/', '\\', ':', '\0'])
}

fn is_safe_zip_name(name: &str) -> bool {
    if name.starts_with('/') || name.starts_with('\\') || name.contains('\0') {
        return false;
    }
    let mut parts = name.split(['/', '\\']);
    if let Some(first) = parts.next()
        && (first == ".." || first.contains(':'))
    {
        return false;
    }
    !parts.any(|p| p == "..")
}

struct TempDirGuard {
    path: PathBuf,
    armed: bool,
}

impl TempDirGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::fs;
    use std::io::{Cursor, Write};
    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;

    fn build_vsix(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();
            for &(name, data) in entries {
                writer.start_file(name, opts).unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn classify_table() {
        assert_eq!(
            classify("rust-lang.rust-analyzer"),
            ExtAction::Covered("rust-analyzer")
        );
        assert_eq!(
            classify("llvm-vs-code-extensions.vscode-clangd"),
            ExtAction::Covered("clangd")
        );
        assert_eq!(classify("golang.go"), ExtAction::Covered("gopls"));
        assert_eq!(
            classify("detachhead.basedpyright"),
            ExtAction::Covered("basedpyright")
        );
        assert_eq!(
            classify("ms-vscode.powershell"),
            ExtAction::Covered("PowerShellEditorServices")
        );
        // Case-insensitive matching.
        assert_eq!(
            classify("Rust-Lang.Rust-Analyzer"),
            ExtAction::Covered("rust-analyzer")
        );

        assert_eq!(
            classify("ms-python.vscode-pylance"),
            ExtAction::MicrosoftOnly(Some("basedpyright (built in)"))
        );
        assert_eq!(
            classify("ms-vscode.cpptools"),
            ExtAction::MicrosoftOnly(Some("clangd (built in)"))
        );
        assert_eq!(
            classify("ms-vscode.cpptools-extension-pack"),
            ExtAction::MicrosoftOnly(Some("clangd (built in)"))
        );
        assert_eq!(
            classify("ms-vscode-remote.remote-ssh"),
            ExtAction::MicrosoftOnly(None)
        );
        assert_eq!(
            classify("ms-vscode.remote-explorer"),
            ExtAction::MicrosoftOnly(None)
        );
        assert_eq!(
            classify("ms-vsliveshare.vsliveshare"),
            ExtAction::MicrosoftOnly(None)
        );
        assert_eq!(
            classify("github.copilot"),
            ExtAction::MicrosoftOnly(None)
        );
        assert_eq!(
            classify("github.copilot-chat"),
            ExtAction::MicrosoftOnly(None)
        );
        assert_eq!(
            classify("ms-vscode.vscode-settings-sync"),
            ExtAction::MicrosoftOnly(None)
        );

        assert_eq!(classify("redhat.java"), ExtAction::Install);
    }

    #[test]
    fn installs_into_versioned_folder() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");
        let vsix = build_vsix(&[
            ("extension/package.json", br#"{"publisher":"a","name":"b","version":"1.2.3"}"#),
            ("extension/themes/t.json", br#"{"name":"T"}"#),
            ("[Content_Types].xml", b"<Types/>"),
        ]);

        let responses: HashMap<&str, Result<Vec<u8>, String>> = HashMap::from([
            (
                "https://open-vsx.org/api/a/b/win32-x64",
                Err("HTTP 404".into()),
            ),
            (
                "https://open-vsx.org/api/a/b",
                Ok(br#"{"version":"1.2.3","targetPlatform":"universal","files":{"download":"https://example.invalid/a.b-1.2.3.vsix"}}"#.to_vec()),
            ),
            (
                "https://example.invalid/a.b-1.2.3.vsix",
                Ok(vsix),
            ),
        ]);

        assert!(!installed(&ext_dir, "a.b"));
        let version = install("a.b", &ext_dir, &|url| {
            responses
                .get(url)
                .cloned()
                .unwrap_or_else(|| Err(format!("unexpected url {url}")))
        })
        .unwrap();
        assert_eq!(version, "1.2.3");

        let folder = ext_dir.join("a.b-1.2.3");
        assert!(folder.join("package.json").is_file());
        assert!(folder.join("themes").join("t.json").is_file());
        assert!(!folder.join("[Content_Types].xml").exists());
        assert!(installed(&ext_dir, "a.b"));
    }

    #[test]
    fn platform_build_preferred() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");
        let win_vsix = build_vsix(&[
            ("extension/package.json", br#"{"publisher":"a","name":"b","version":"1.2.3"}"#),
            ("extension/bin/tool.exe", b"win"),
        ]);
        let uni_vsix = build_vsix(&[
            ("extension/package.json", br#"{"publisher":"c","name":"d","version":"2.0.0"}"#),
            ("extension/index.js", b"uni"),
        ]);

        let responses: HashMap<&str, Result<Vec<u8>, String>> = HashMap::from([
            (
                "https://open-vsx.org/api/a/b/win32-x64",
                Ok(br#"{"version":"1.2.3","targetPlatform":"win32-x64","files":{"download":"https://example.invalid/a.b-win.vsix"}}"#.to_vec()),
            ),
            (
                "https://example.invalid/a.b-win.vsix",
                Ok(win_vsix),
            ),
            (
                "https://open-vsx.org/api/c/d/win32-x64",
                Err("HTTP 404".into()),
            ),
            (
                "https://open-vsx.org/api/c/d",
                Ok(br#"{"version":"2.0.0","targetPlatform":"universal","files":{"download":"https://example.invalid/c.d-uni.vsix"}}"#.to_vec()),
            ),
            (
                "https://example.invalid/c.d-uni.vsix",
                Ok(uni_vsix),
            ),
        ]);
        let fetch = |url: &str| {
            responses
                .get(url)
                .cloned()
                .unwrap_or_else(|| Err(format!("unexpected url {url}")))
        };

        assert_eq!(install("a.b", &ext_dir, &fetch).unwrap(), "1.2.3");
        let win_dir = ext_dir.join("a.b-1.2.3-win32-x64");
        assert!(win_dir.join("package.json").is_file());
        assert_eq!(fs::read(win_dir.join("bin").join("tool.exe")).unwrap(), b"win");
        assert!(installed(&ext_dir, "a.b"));

        assert_eq!(install("c.d", &ext_dir, &fetch).unwrap(), "2.0.0");
        let uni_dir = ext_dir.join("c.d-2.0.0");
        assert!(uni_dir.join("package.json").is_file());
        assert_eq!(fs::read(uni_dir.join("index.js")).unwrap(), b"uni");
        assert!(installed(&ext_dir, "c.d"));
    }

    #[test]
    fn zip_slip_refused() {
        for bad_name in ["extension/../../evil.txt", "/evil.txt", "C:\\evil.txt"] {
            let dir = tempdir().unwrap();
            let ext_dir = dir.path().join("extensions");
            let vsix = build_vsix(&[
                ("extension/package.json", br#"{"publisher":"a","name":"b"}"#),
                (bad_name, b"pwned"),
            ]);

            let responses: HashMap<&str, Result<Vec<u8>, String>> = HashMap::from([
                (
                    "https://open-vsx.org/api/a/b/win32-x64",
                    Err("HTTP 404".into()),
                ),
                (
                    "https://open-vsx.org/api/a/b",
                    Ok(br#"{"version":"1.0.0","targetPlatform":"universal","files":{"download":"https://example.invalid/bad.vsix"}}"#.to_vec()),
                ),
                ("https://example.invalid/bad.vsix", Ok(vsix)),
            ]);

            let res = install("a.b", &ext_dir, &|url| {
                responses
                    .get(url)
                    .cloned()
                    .unwrap_or_else(|| Err(format!("unexpected url {url}")))
            });
            assert!(res.is_err(), "expected error for {bad_name}");
            assert!(!dir.path().join("evil.txt").exists());
            if ext_dir.exists() {
                let entries: Vec<_> = fs::read_dir(&ext_dir).unwrap().collect();
                assert!(
                    entries.is_empty(),
                    "leftover entries for {bad_name}: {entries:?}"
                );
            }
        }
    }

    #[test]
    fn not_on_open_vsx() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");

        let res = install("no.such", &ext_dir, &|_| Err("HTTP 404".into()));
        assert_eq!(res, Err("Not found on Open VSX.".into()));
        assert!(!ext_dir.exists());
    }

    #[test]
    fn failed_download_leaves_nothing() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");
        fs::create_dir_all(&ext_dir).unwrap();

        let responses: HashMap<&str, Result<Vec<u8>, String>> = HashMap::from([
            (
                "https://open-vsx.org/api/a/b/win32-x64",
                Err("HTTP 404".into()),
            ),
            (
                "https://open-vsx.org/api/a/b",
                Ok(br#"{"version":"1.0.0","targetPlatform":"universal","files":{"download":"https://example.invalid/a.b.vsix"}}"#.to_vec()),
            ),
            (
                "https://example.invalid/a.b.vsix",
                Err("connection reset".into()),
            ),
        ]);

        let res = install("a.b", &ext_dir, &|url| {
            responses
                .get(url)
                .cloned()
                .unwrap_or_else(|| Err(format!("unexpected url {url}")))
        });
        assert!(res.is_err());
        assert_eq!(fs::read_dir(&ext_dir).unwrap().count(), 0);
    }
}
