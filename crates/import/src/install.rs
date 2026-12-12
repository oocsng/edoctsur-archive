//! `.vsix` install, dependency and pack resolution, and uninstall through `.obsolete`.

use crate::openvsx::{ExtAction, classify, installed, is_safe_segment};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use zip::ZipArchive;

#[derive(Debug, PartialEq)]
pub struct Plan {
    /// Ids to install, dependencies before the extensions that need them.
    pub install: Vec<String>,
    /// Id and reason.
    pub skipped: Vec<(String, String)>,
}

#[derive(Debug, PartialEq)]
pub struct Installed {
    pub id: String,
    pub version: String,
    pub folder: PathBuf,
    pub replaced: Option<PathBuf>,
}

/// Walks `extensionDependencies`, then `extensionPack`, depth first.
/// A dependency that can't be resolved fails whatever needs it; a pack member is only reported.
pub fn resolve(
    root: &str,
    ext_dir: &Path,
    manifest_of: &dyn Fn(&str) -> Result<Value, String>,
) -> Result<Plan, String> {
    let mut walk = Walk {
        ext_dir,
        manifest_of,
        seen: HashMap::new(),
        plan: Plan {
            install: Vec::new(),
            skipped: Vec::new(),
        },
    };
    let root = root.to_ascii_lowercase();
    // A covered or installed root is still installed: the user asked for it by name.
    match classify(&root) {
        ExtAction::MicrosoftOnly(replacement) => walk.report(&root, microsoft_only(replacement)),
        _ => walk.visit(&root)?,
    }
    Ok(walk.plan)
}

struct Walk<'a> {
    ext_dir: &'a Path,
    manifest_of: &'a dyn Fn(&str) -> Result<Value, String>,
    /// `Some(error)` once an id has failed.
    seen: HashMap<String, Option<String>>,
    plan: Plan,
}

impl Walk<'_> {
    fn visit(&mut self, id: &str) -> Result<(), String> {
        if let Some(failed) = self.seen.get(id) {
            return failed.clone().map_or(Ok(()), Err);
        }
        self.seen.insert(id.to_string(), None);
        let mark = self.plan.install.len();
        let result = self.children(id);
        match &result {
            Ok(()) => self.plan.install.push(id.to_string()),
            Err(err) => {
                // Drop what was only pulled in for this one; another path may add it again.
                for dropped in self.plan.install.drain(mark..) {
                    self.seen.remove(&dropped);
                }
                self.seen.insert(id.to_string(), Some(err.clone()));
            }
        }
        result
    }

    fn children(&mut self, id: &str) -> Result<(), String> {
        let manifest = (self.manifest_of)(id)?;
        let ids = |key: &str| -> Vec<String> {
            manifest
                .get(key)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_ascii_lowercase)
                .collect()
        };
        for dep in ids("extensionDependencies") {
            if !self.skip(&dep) {
                self.visit(&dep).map_err(|err| {
                    if err == "Not found on Open VSX." {
                        format!("Cannot install '{id}' extension because it depends on an unknown '{dep}' extension.")
                    } else {
                        err
                    }
                })?;
            }
        }
        for member in ids("extensionPack") {
            if !self.skip(&member)
                && let Err(err) = self.visit(&member)
            {
                self.report(&member, err);
            }
        }
        Ok(())
    }

    fn skip(&mut self, id: &str) -> bool {
        let reason = match classify(id) {
            ExtAction::Covered(builtin) => format!("Built in ({builtin})."),
            ExtAction::MicrosoftOnly(replacement) => microsoft_only(replacement),
            ExtAction::Install if installed(self.ext_dir, id) => "Already installed.".to_string(),
            ExtAction::Install => return false,
        };
        self.report(id, reason);
        true
    }

    fn report(&mut self, id: &str, reason: String) {
        if !self.plan.skipped.iter().any(|(seen, _)| seen == id) {
            self.plan.skipped.push((id.to_string(), reason));
        }
    }
}

fn microsoft_only(replacement: Option<&str>) -> String {
    match replacement {
        Some(replacement) => format!("Microsoft-only; use {replacement}."),
        None => "Microsoft-only.".to_string(),
    }
}

/// Installs a local `.vsix` file.
pub fn install_vsix(file: &Path, ext_dir: &Path) -> Result<Installed, String> {
    let file = fs::File::open(file).map_err(|e| format!("Failed to open VSIX: {e}"))?;
    extract(io::BufReader::new(file), ext_dir, None, None)
}

/// Lists every folder of `id` in `.obsolete`; `purge_obsolete` deletes them later, since a
/// running extension host may hold their files open. Returns the last (newest-sorted) folder.
pub fn uninstall(ext_dir: &Path, id: &str) -> Result<PathBuf, String> {
    let _disk = lock();
    let folders = live_folders(ext_dir, id);
    let Some(last) = folders.last() else {
        return Err(format!("Extension '{id}' is not installed."));
    };
    update_obsolete(ext_dir, |list| {
        for folder in &folders {
            list.insert(folder.clone(), Value::Bool(true));
        }
    })?;
    Ok(ext_dir.join(last))
}

/// Deletes the folders listed in `.obsolete`; run at start-up. Returns the failures, which stay
/// listed for the next run.
pub fn purge_obsolete(ext_dir: &Path) -> Vec<String> {
    let _disk = lock();
    let mut failures = Vec::new();
    let listed = edoctsur_extensions::obsolete(ext_dir);
    if listed.is_empty() {
        return failures;
    }
    let updated = update_obsolete(ext_dir, |list| {
        for folder in &listed {
            // The list is a file anyone can edit: only ever delete direct children.
            if !is_safe_segment(folder) {
                failures.push(format!("Ignored unsafe entry in .obsolete: {folder}"));
            } else if let Err(e) = fs::remove_dir_all(ext_dir.join(folder))
                && e.kind() != io::ErrorKind::NotFound
            {
                failures.push(format!("Unable to delete {folder}: {e}"));
                continue;
            }
            list.remove(folder);
        }
    });
    failures.extend(updated.err());
    failures
}

/// Sorted names of the `<id>-<version>[-<platform>]` folders of `id` not listed in `.obsolete`.
pub(crate) fn live_folders(ext_dir: &Path, id: &str) -> Vec<String> {
    let Ok(entries) = fs::read_dir(ext_dir) else {
        return Vec::new();
    };
    let prefix = format!("{}-", id.to_ascii_lowercase());
    let obsolete = edoctsur_extensions::obsolete(ext_dir);
    let mut folders: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().join("package.json").is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            name.to_ascii_lowercase()
                .strip_prefix(&prefix)
                .is_some_and(is_version)
                && !obsolete.contains(name)
        })
        .collect();
    folders.sort();
    folders
}

/// Starts with `major.minor.patch`, so that `a.b` doesn't claim the folders of `a.b-2`.
fn is_version(s: &str) -> bool {
    let mut parts = s.splitn(3, '.');
    let number =
        |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    number(parts.next())
        && number(parts.next())
        && parts
            .next()
            .is_some_and(|p| p.starts_with(|c: char| c.is_ascii_digit()))
}

/// Checks and unpacks a VSIX's `extension/` folder. `expect` is the gallery's id and version.
pub(crate) fn extract<R: Read + Seek>(
    vsix: R,
    ext_dir: &Path,
    platform: Option<&str>,
    expect: Option<(&str, &str)>,
) -> Result<Installed, String> {
    let mut archive = ZipArchive::new(vsix).map_err(|e| format!("Invalid VSIX archive: {e}"))?;

    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|e| format!("Invalid VSIX entry: {e}"))?;
        if file.enclosed_name().is_none() || !is_safe_zip_name(file.name()) {
            return Err(format!("Unsafe path in VSIX: {}", file.name()));
        }
    }

    let mut package = Vec::new();
    archive
        .by_name("extension/package.json")
        .map_err(|_| "extension/package.json not found inside zip.".to_string())?
        .take(16 * 1024 * 1024)
        .read_to_end(&mut package)
        .map_err(|e| format!("Invalid VSIX entry: {e}"))?;
    let package: Value =
        serde_json::from_slice(package.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&package))
            .map_err(|_| "VSIX invalid: package.json is not a JSON file.".to_string())?;
    let field = |key: &str| {
        package
            .get(key)
            .and_then(Value::as_str)
            .filter(|v| is_safe_segment(v))
            .ok_or_else(|| format!("VSIX invalid: package.json has no valid {key}."))
    };
    let publisher = field("publisher")?.to_ascii_lowercase();
    let name = field("name")?.to_ascii_lowercase();
    let version = field("version")?;
    if publisher.starts_with('.') || publisher.contains('.') || !is_version(version) {
        return Err("VSIX invalid: package.json has no valid publisher or version.".into());
    }
    let id = format!("{publisher}.{name}");
    if expect.is_some_and(|(want_id, want_version)| want_id != id || want_version != version) {
        return Err(format!(
            "Cannot install '{id}' extension because of manifest mismatch with Marketplace"
        ));
    }
    let folder = match platform {
        Some(tp) if !is_safe_segment(tp) => {
            return Err(format!("Invalid targetPlatform in metadata: {tp}"));
        }
        Some(tp) => format!("{id}-{version}-{tp}"),
        None => format!("{id}-{version}"),
    };

    let _disk = lock();
    fs::create_dir_all(ext_dir)
        .map_err(|e| format!("Failed to create extensions directory: {e}"))?;

    let target = ext_dir.join(&folder);
    // As Code-OSS: a gallery install keeps an existing folder of this version (a running host may
    // hold it open, e.g. after uninstall), while a VSIX install replaces it.
    let reuse = expect.is_some()
        && fs::read(target.join("package.json"))
            .is_ok_and(|bytes| serde_json::from_slice::<Value>(&bytes).is_ok());
    let overwrite = !reuse && target.exists();
    if !reuse {
        unpack(&mut archive, ext_dir, &id, &target)?;
    }

    let mut others = live_folders(ext_dir, &id);
    others.retain(|other| *other != folder);
    update_obsolete(ext_dir, |list| {
        list.remove(&folder);
        for other in &others {
            list.insert(other.clone(), Value::Bool(true));
        }
    })?;

    Ok(Installed {
        version: version.to_string(),
        replaced: if overwrite {
            Some(target.clone())
        } else {
            others.last().map(|other| ext_dir.join(other))
        },
        folder: target,
        id,
    })
}

/// Unpacks `extension/` into a scratch folder, then renames it to `target`.
fn unpack<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    ext_dir: &Path,
    id: &str,
    target: &Path,
) -> Result<(), String> {
    // Dot folders are skipped by the scanner, so a crash can't leave a half-installed extension.
    let temp = TempDir::new(ext_dir.join(format!(".install-{id}")))?;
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

        let dest = temp.0.join(rel);
        if file.is_dir() {
            fs::create_dir_all(&dest)
                .map_err(|e| format!("Failed to create directory {}: {e}", dest.display()))?;
        } else {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
            }
            let mut out = fs::File::create(&dest)
                .map_err(|e| format!("Failed to create file {}: {e}", dest.display()))?;
            io::copy(&mut file, &mut out)
                .map_err(|e| format!("Failed to extract {}: {e}", dest.display()))?;
        }
    }

    let aside = ext_dir.join(format!(".old-{id}"));
    let overwrite = target.exists();
    if overwrite {
        // Move the old folder away whole: deleting in place could leave a running one half gone.
        let _ = fs::remove_dir_all(&aside);
        fs::rename(target, &aside).map_err(|_| {
            format!("Unable to delete the existing folder '{}' while installing the extension '{id}'. Please delete the folder manually and try again", target.display())
        })?;
    }
    if let Err(e) = fs::rename(&temp.0, target) {
        if overwrite {
            let _ = fs::rename(&aside, target);
        }
        return Err(format!("Failed to finalize extension folder: {e}"));
    }
    let _ = fs::remove_dir_all(&aside);
    Ok(())
}

fn is_safe_zip_name(name: &str) -> bool {
    if name.starts_with('/') || name.starts_with('\\') || name.contains('\0') {
        return false;
    }
    // `:` anywhere: `extension/C:/x` would replace the destination when joined.
    // Dots and spaces only: Windows trims `.. ` to `..`.
    !name.split(['/', '\\']).any(|part| {
        part.contains(':') || (part.len() > 1 && part.trim_end_matches(['.', ' ']).is_empty())
    })
}

/// Serializes changes to an extensions folder within this process.
fn lock() -> MutexGuard<'static, ()> {
    static DISK: Mutex<()> = Mutex::new(());
    DISK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Rewrites `.obsolete` (`{"<folder>": true}`), deleting it when nothing is left.
fn update_obsolete(
    ext_dir: &Path,
    change: impl FnOnce(&mut Map<String, Value>),
) -> Result<(), String> {
    let path = ext_dir.join(".obsolete");
    let fail = |e: io::Error| format!("Failed to update {}: {e}", path.display());
    let before: Map<String, Value> = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Map::new(),
        Err(e) => return Err(fail(e)),
    };
    let mut list = before.clone();
    change(&mut list);
    if list == before {
        return Ok(());
    }
    if list.is_empty() {
        return fs::remove_file(&path).map_err(fail);
    }
    let temp = ext_dir.join(".obsolete.tmp");
    fs::write(&temp, Value::Object(list).to_string()).map_err(fail)?;
    fs::rename(&temp, &path).map_err(fail)
}

/// A scratch folder, removed on drop unless it was renamed away.
struct TempDir(PathBuf);

impl TempDir {
    fn new(path: PathBuf) -> Result<Self, String> {
        if path.exists() {
            fs::remove_dir_all(&path).map_err(|e| format!("Failed to clean temp folder: {e}"))?;
        }
        fs::create_dir_all(&path).map_err(|e| format!("Failed to create temp folder: {e}"))?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openvsx::tests::build_vsix;
    use crate::{install_meta, installed, latest};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::collections::HashMap;
    use std::fs;
    use tempfile::{TempDir, tempdir};

    fn gallery<'a>(entries: &'a [(&'a str, Value)]) -> impl Fn(&str) -> Result<Value, String> + 'a {
        |id| {
            entries
                .iter()
                .find(|(key, _)| *key == id)
                .map(|(_, manifest)| manifest.clone())
                .ok_or_else(|| "Not found on Open VSX.".to_string())
        }
    }

    fn package(name: &str, version: &str) -> Vec<u8> {
        build_vsix(&[(
            "extension/package.json",
            format!(r#"{{"publisher":"Acme","name":"{name}","version":"{version}"}}"#).as_bytes(),
        )])
    }

    fn vsix_file(dir: &TempDir, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join("x.vsix");
        fs::write(&path, bytes).unwrap();
        path
    }

    fn add(ext_dir: &Path, name: &str, version: &str) -> Installed {
        let tmp = tempdir().unwrap();
        install_vsix(&vsix_file(&tmp, &package(name, version)), ext_dir).unwrap()
    }

    fn scanned(ext_dir: &Path) -> Vec<String> {
        edoctsur_extensions::scan(&[(ext_dir.to_path_buf(), false)])
            .0
            .iter()
            .map(|e| e.dir.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .map(|rd| {
                rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn obsolete_list(ext_dir: &Path) -> Value {
        serde_json::from_slice(&fs::read(ext_dir.join(".obsolete")).unwrap()).unwrap()
    }

    #[test]
    fn resolve_orders_dependencies_first() {
        let dir = tempdir().unwrap();
        let manifests = [
            ("p.a", json!({"extensionDependencies": ["P.B"]})),
            ("p.b", json!({"extensionDependencies": ["p.c"]})),
            ("p.c", json!({})),
        ];
        let plan = resolve("p.a", dir.path(), &gallery(&manifests)).unwrap();
        assert_eq!(plan.install, ["p.c", "p.b", "p.a"]);
        assert!(plan.skipped.is_empty());
    }

    #[test]
    fn resolve_handles_cycles() {
        let dir = tempdir().unwrap();
        let manifests = [
            ("p.a", json!({"extensionDependencies": ["p.b"]})),
            (
                "p.b",
                json!({"extensionDependencies": ["p.a"], "extensionPack": ["p.b"]}),
            ),
        ];
        let plan = resolve("p.a", dir.path(), &gallery(&manifests)).unwrap();
        assert_eq!(plan.install, ["p.b", "p.a"]);
    }

    #[test]
    fn pack_members_reported_when_missing_or_ms_only() {
        let dir = tempdir().unwrap();
        add(dir.path(), "have", "1.0.0");
        let manifests = [
            (
                "p.pack",
                json!({"extensionPack": [
                    "ms-python.vscode-pylance",
                    "p.gone",
                    "golang.go",
                    "acme.have",
                    "p.ok",
                ]}),
            ),
            ("p.ok", json!({})),
        ];
        let plan = resolve("p.pack", dir.path(), &gallery(&manifests)).unwrap();
        assert_eq!(plan.install, ["p.ok", "p.pack"]);
        let expected = [
            (
                "ms-python.vscode-pylance",
                "Microsoft-only; use basedpyright (built in).",
            ),
            ("p.gone", "Not found on Open VSX."),
            ("golang.go", "Built in (gopls)."),
            ("acme.have", "Already installed."),
        ]
        .map(|(id, why)| (id.to_string(), why.to_string()));
        assert_eq!(plan.skipped, expected);
    }

    #[test]
    fn covered_root_installs_and_ms_only_root_is_skipped() {
        let dir = tempdir().unwrap();
        let manifests = [("golang.go", json!({}))];
        let plan = resolve("golang.go", dir.path(), &gallery(&manifests)).unwrap();
        assert_eq!(plan.install, ["golang.go"]);
        let plan = resolve("GitHub.copilot", dir.path(), &gallery(&manifests)).unwrap();
        assert!(plan.install.is_empty());
        assert_eq!(
            plan.skipped,
            [("github.copilot".to_string(), "Microsoft-only.".to_string())]
        );
    }

    #[test]
    fn missing_dependency_fails_with_code_oss_message() {
        let dir = tempdir().unwrap();
        let manifests = [("p.a", json!({"extensionDependencies": ["p.gone"]}))];
        let err = resolve("p.a", dir.path(), &gallery(&manifests)).unwrap_err();
        assert_eq!(
            err,
            "Cannot install 'p.a' extension because it depends on an unknown 'p.gone' extension."
        );
    }

    #[test]
    fn pack_member_with_missing_dependency_only_reported() {
        let dir = tempdir().unwrap();
        // p.shared is pulled in by the failing member first; p.cyc needs that member back.
        let manifests = [
            (
                "p.pack",
                json!({"extensionPack": ["p.bad", "p.shared", "p.cyc"]}),
            ),
            (
                "p.bad",
                json!({"extensionDependencies": ["p.shared", "p.cyc", "p.gone"]}),
            ),
            ("p.shared", json!({})),
            ("p.cyc", json!({"extensionDependencies": ["p.bad"]})),
        ];
        let plan = resolve("p.pack", dir.path(), &gallery(&manifests)).unwrap();
        assert_eq!(plan.install, ["p.shared", "p.pack"]);
        let why =
            "Cannot install 'p.bad' extension because it depends on an unknown 'p.gone' extension.";
        assert_eq!(
            plan.skipped,
            [("p.bad", why), ("p.cyc", why)].map(|(i, w)| (i.to_string(), w.to_string()))
        );
    }

    #[test]
    fn vsix_without_manifest_refused() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");
        for (entry, body) in [
            ("extension/readme.md", "x"),
            (
                "extension/package.json",
                r#"{"name":"b","version":"1.0.0"}"#,
            ),
            (
                "extension/package.json",
                r#"{"publisher":"a","version":"1.0.0"}"#,
            ),
            ("extension/package.json", r#"{"publisher":"a","name":"b"}"#),
            (
                "extension/package.json",
                r#"{"publisher":"..","name":"b","version":"1.0.0"}"#,
            ),
        ] {
            let vsix = build_vsix(&[(entry, body.as_bytes())]);
            assert!(
                install_vsix(&vsix_file(&dir, &vsix), &ext_dir).is_err(),
                "{body}"
            );
            assert!(!ext_dir.exists(), "{body}");
        }
    }

    #[test]
    fn vsix_zip_slip_refused() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");
        // A drive letter after `extension/` replaces the destination when joined.
        let drive = format!(
            "extension/{}",
            dir.path()
                .join("evil.txt")
                .to_string_lossy()
                .replace('\\', "/")
        );
        for bad in [
            "extension/../../evil.txt",
            "extension/.. /.. /evil.txt",
            "/evil.txt",
            "C:\\evil.txt",
            &drive,
        ] {
            let vsix = build_vsix(&[
                (
                    "extension/package.json",
                    br#"{"publisher":"a","name":"b","version":"1.0.0"}"#,
                ),
                (bad, b"pwned"),
            ]);
            let res = install_vsix(&vsix_file(&dir, &vsix), &ext_dir);
            assert!(res.is_err(), "expected error for {bad}");
            assert!(!dir.path().join("evil.txt").exists(), "{bad}");
            assert!(entries(&ext_dir).is_empty(), "{bad}");
        }
    }

    #[test]
    fn vsix_installs_and_replaces_older_version() {
        let dir = tempdir().unwrap();
        let first = add(dir.path(), "Demo", "1.0.0");
        assert_eq!(first.id, "acme.demo");
        assert_eq!(first.version, "1.0.0");
        assert_eq!(first.folder, dir.path().join("acme.demo-1.0.0"));
        assert_eq!(first.replaced, None);

        let second = add(dir.path(), "Demo", "1.10.0");
        assert_eq!(second.folder, dir.path().join("acme.demo-1.10.0"));
        assert_eq!(second.replaced, Some(first.folder.clone()));
        assert!(first.folder.exists());
        assert_eq!(obsolete_list(dir.path()), json!({"acme.demo-1.0.0": true}));
        assert_eq!(scanned(dir.path()), ["acme.demo-1.10.0"]);

        // Same version again: overwritten in place.
        let third = add(dir.path(), "Demo", "1.10.0");
        assert_eq!(third.replaced, Some(third.folder.clone()));
        assert_eq!(
            entries(dir.path()),
            [".obsolete", "acme.demo-1.0.0", "acme.demo-1.10.0"]
        );
    }

    #[test]
    fn uninstall_then_reinstall_is_visible_again() {
        let dir = tempdir().unwrap();
        add(dir.path(), "demo", "1.0.0");
        assert_eq!(
            uninstall(dir.path(), "Acme.Demo"),
            Ok(dir.path().join("acme.demo-1.0.0"))
        );
        assert!(!installed(dir.path(), "acme.demo"));
        assert!(scanned(dir.path()).is_empty());
        add(dir.path(), "demo", "1.0.0");
        assert!(installed(dir.path(), "acme.demo"));
        assert_eq!(scanned(dir.path()), ["acme.demo-1.0.0"]);
        assert!(!dir.path().join(".obsolete").exists());
    }

    #[test]
    fn uninstall_lists_every_folder_of_only_that_id() {
        let dir = tempdir().unwrap();
        for folder in [
            "acme.demo-1.0.0",
            "acme.demo-2.0.0-win32-x64",
            "acme.demo-2-1.0.0",
        ] {
            fs::create_dir(dir.path().join(folder)).unwrap();
            fs::write(dir.path().join(folder).join("package.json"), "{}").unwrap();
        }
        uninstall(dir.path(), "acme.demo").unwrap();
        assert_eq!(
            obsolete_list(dir.path()),
            json!({"acme.demo-1.0.0": true, "acme.demo-2.0.0-win32-x64": true})
        );
        assert_eq!(
            uninstall(dir.path(), "acme.demo"),
            Err("Extension 'acme.demo' is not installed.".to_string())
        );
    }

    #[test]
    fn purge_removes_listed_and_clears_list() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");
        add(&ext_dir, "demo", "1.0.0");
        add(&ext_dir, "other", "1.0.0");
        fs::write(dir.path().join("keep.txt"), "x").unwrap();
        fs::write(
            ext_dir.join(".obsolete"),
            r#"{"acme.demo-1.0.0":true,"acme.gone-1.0.0":true,"..":true}"#,
        )
        .unwrap();
        let failures = purge_obsolete(&ext_dir);
        assert_eq!(failures.len(), 1, "{failures:?}"); // ".." is refused
        assert_eq!(entries(&ext_dir), ["acme.other-1.0.0"]);
        assert!(dir.path().join("keep.txt").exists());
        assert!(purge_obsolete(&dir.path().join("missing")).is_empty());
    }

    fn served(vsix: Vec<u8>, sha256: String) -> impl Fn(&str) -> Result<Vec<u8>, String> {
        let meta = br#"{"version":"1.0.0","targetPlatform":"universal","files":{"download":"https://example.invalid/d.vsix","sha256":"https://example.invalid/d.sha256","manifest":"https://example.invalid/package.json"}}"#;
        let responses: HashMap<&str, Vec<u8>> = HashMap::from([
            ("https://open-vsx.org/api/acme/demo", meta.to_vec()),
            ("https://example.invalid/d.vsix", vsix),
            ("https://example.invalid/d.sha256", sha256.into_bytes()),
        ]);
        move |url| responses.get(url).cloned().ok_or_else(|| "HTTP 404".into())
    }

    #[test]
    fn sha256_mismatch_leaves_nothing() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");
        let fetch = served(package("demo", "1.0.0"), "0".repeat(64));
        let meta = latest("acme.demo", false, &fetch).unwrap();
        assert_eq!(meta.manifest, "https://example.invalid/package.json");
        assert_eq!(
            install_meta(&meta, &ext_dir, &fetch),
            Err("The downloaded extension is corrupt.".to_string())
        );
        assert!(!ext_dir.exists());
    }

    #[test]
    fn sha256_match_installs() {
        let dir = tempdir().unwrap();
        let vsix = package("demo", "1.0.0");
        let sum = format!("{:X}  demo.vsix\n", Sha256::digest(&vsix));
        let fetch = served(vsix, sum);
        let meta = latest("acme.demo", false, &fetch).unwrap();
        let done = install_meta(&meta, dir.path(), &fetch).unwrap();
        assert_eq!(done.folder, dir.path().join("acme.demo-1.0.0"));
    }

    #[test]
    fn gallery_reinstall_reuses_the_folder() {
        // A running host may still hold the folder of an uninstalled extension open.
        let dir = tempdir().unwrap();
        let vsix = package("demo", "1.0.0");
        let sum = format!("{:x}", Sha256::digest(&vsix));
        let fetch = served(vsix, sum);
        let meta = latest("acme.demo", false, &fetch).unwrap();
        let folder = install_meta(&meta, dir.path(), &fetch).unwrap().folder;
        fs::write(folder.join("marker"), "x").unwrap();
        uninstall(dir.path(), "acme.demo").unwrap();

        let again = install_meta(&meta, dir.path(), &fetch).unwrap();
        assert_eq!((again.folder, again.replaced), (folder.clone(), None));
        assert!(folder.join("marker").exists());
        assert!(installed(dir.path(), "acme.demo"));
        assert!(!dir.path().join(".obsolete").exists());
    }

    #[test]
    fn download_of_another_package_refused() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");
        let vsix = package("other", "1.0.0");
        let sum = format!("{:x}", Sha256::digest(&vsix));
        let fetch = served(vsix, sum);
        let meta = latest("acme.demo", false, &fetch).unwrap();
        assert!(install_meta(&meta, &ext_dir, &fetch).is_err());
        assert!(!ext_dir.exists());
    }
}
