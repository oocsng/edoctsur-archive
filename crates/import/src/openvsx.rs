use crate::install::{Installed, extract, live_folders};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Cursor;
use std::path::Path;
use std::time::Duration;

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

/// Returns true if `<ext_dir>` contains a folder `<id>-<version>[-<platform>]` with a `package.json`
/// that isn't listed in `.obsolete`.
/// Matches Code-OSS `vs/platform/extensionManagement/common/extensionManagementUtil.ts:30,55-57`.
pub fn installed(ext_dir: &Path, id: &str) -> bool {
    !live_folders(ext_dir, id).is_empty()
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

/// The latest version of an extension on Open VSX.
#[derive(Debug, PartialEq)]
pub struct Meta {
    pub id: String,
    pub version: String,
    pub download: String,
    pub sha256: Option<String>,
    pub manifest: String,
    pub target_platform: Option<String>,
}

pub fn latest(id: &str, fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Result<Meta, String> {
    let id_lower = id.to_ascii_lowercase();
    let Some((namespace, name)) = id_lower.split_once('.') else {
        return Err(format!("Invalid extension id: {id}"));
    };
    if !is_safe_segment(namespace) || !is_safe_segment(name) || id_lower.contains(['?', '#', '%']) {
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
    let file = |key: &str| {
        meta.get("files")
            .and_then(|f| f.get(key))
            .and_then(Value::as_str)
            .filter(|u| !u.is_empty())
            .map(str::to_string)
    };
    let download =
        file("download").ok_or_else(|| "Open VSX metadata missing download URL.".to_string())?;
    let target_platform = meta
        .get("targetPlatform")
        .and_then(Value::as_str)
        .filter(|tp| {
            !tp.is_empty()
                && !tp.eq_ignore_ascii_case("universal")
                && !tp.eq_ignore_ascii_case("undefined")
        })
        .map(str::to_ascii_lowercase);

    Ok(Meta {
        version: version.to_string(),
        download,
        sha256: file("sha256"),
        manifest: file("manifest").unwrap_or_default(),
        target_platform,
        id: id_lower,
    })
}

/// Downloads, checks and installs `meta` into `<ext_dir>/<id>-<version>[-<platform>]`.
/// Matches Code-OSS `vs/platform/extensionManagement/common/extensionManagementUtil.ts:55-57`,
/// `vs/platform/extensionManagement/node/extensionManagementService.ts:646-687`, and
/// `vs/base/node/zip.ts:144-156`.
pub fn install_meta(
    meta: &Meta,
    ext_dir: &Path,
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Installed, String> {
    let vsix = fetch(&meta.download)?;
    if let Some(url) = &meta.sha256 {
        // The published file is the hex digest, optionally followed by a file name.
        let published = fetch(url)?;
        let actual = format!("{:x}", Sha256::digest(&vsix));
        if !String::from_utf8_lossy(&published)
            .split_whitespace()
            .next()
            .is_some_and(|expected| expected.eq_ignore_ascii_case(&actual))
        {
            return Err("The downloaded extension is corrupt.".into());
        }
    }
    extract(
        Cursor::new(vsix),
        ext_dir,
        meta.target_platform.as_deref(),
        Some((&meta.id, &meta.version)),
    )
}

fn is_not_found(err: &str) -> bool {
    err.contains("404")
}

pub(crate) fn is_safe_segment(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains(['/', '\\', ':', '\0'])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::fs;
    use std::io::Write;
    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;

    pub(crate) fn build_vsix(entries: &[(&str, &[u8])]) -> Vec<u8> {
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

    fn install(
        id: &str,
        ext_dir: &Path,
        fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    ) -> Result<String, String> {
        let meta = latest(id, fetch)?;
        Ok(install_meta(&meta, ext_dir, fetch)?.version)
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
