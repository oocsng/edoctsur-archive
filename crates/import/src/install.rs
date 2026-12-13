//! `.vsix` install, dependency and pack resolution, and uninstall through `.obsolete`.

use crate::engine::is_engine_valid;
use crate::gallery::{Fetch, text_asset};
use crate::openvsx::{ExtAction, Meta, classify, installed, is_safe_segment, latest};
use edoctsur_extensions::{CODE_OSS_VERSION, Extension};
use serde_json::{Map, Value};
use std::cell::RefCell;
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

/// `resolve` against Open VSX, every id in the root's channel. The second value holds what to
/// install, with `install_meta`, in the plan's order.
pub fn plan_gallery(
    root: &str,
    pre_release: bool,
    ext_dir: &Path,
    fetch: &Fetch<'_>,
) -> Result<(Plan, Vec<Meta>), String> {
    let found = RefCell::new(HashMap::new());
    let plan = resolve(root, ext_dir, &|id| {
        let meta = latest(id, pre_release, fetch)?;
        let manifest = serde_json::from_str(&text_asset(&meta.manifest, fetch)?)
            .map_err(|e| format!("Invalid manifest of '{id}': {e}"))?;
        found.borrow_mut().insert(id.to_string(), meta);
        Ok(manifest)
    })?;
    let mut found = found.into_inner();
    let metas = plan.install.iter().filter_map(|id| found.remove(id)).collect();
    Ok((plan, metas))
}

/// `id` and the installed members of its pack, recursively; built-ins are left alone.
/// Code-OSS `getAllPackedExtensions`.
pub fn pack_closure<'a>(id: &str, installed: &'a [Extension]) -> Vec<&'a Extension> {
    let user = |id: &str| {
        installed
            .iter()
            .find(|e| !e.builtin && e.id.eq_ignore_ascii_case(id))
    };
    let mut set: Vec<&Extension> = user(id).into_iter().collect();
    let mut next = 0;
    while let Some(ext) = set.get(next).copied() {
        for member in names(ext, "extensionPack").filter_map(user) {
            if !set.iter().any(|e| e.id == member.id) {
                set.push(member);
            }
        }
        next += 1;
    }
    set
}

fn names<'a>(ext: &'a Extension, key: &str) -> impl Iterator<Item = &'a str> {
    let list = ext.manifest.get(key).and_then(Value::as_array);
    list.into_iter().flatten().filter_map(Value::as_str)
}

fn depends_on(ext: &Extension, id: &str) -> bool {
    names(ext, "extensionDependencies").any(|dep| dep.eq_ignore_ascii_case(id))
}

fn display_name(ext: &Extension) -> &str {
    ["displayName", "name"]
        .iter()
        .find_map(|key| ext.manifest[key].as_str().filter(|s| !s.is_empty()))
        .unwrap_or(&ext.id)
}

/// `'A'`, `'A' and 'B'`, or `'A', 'B' and other`, with the verb and noun as Code-OSS words them.
fn who(dependents: &[&Extension], others: &str) -> String {
    let name = |i: usize| display_name(dependents[i]);
    match dependents.len() {
        1 => format!("'{}' extension depends", name(0)),
        2 => format!("'{}' and '{}' extensions depend", name(0), name(1)),
        _ => format!("'{}', '{}' {others} depend", name(0), name(1)),
    }
}

/// Refuses when one of `others` outside `set` depends on a member of it. `set[0]` is what the
/// user asked to uninstall. The messages are `getDependentsErrorMessage`'s.
pub fn check_dependents(set: &[&Extension], others: &[&Extension]) -> Result<(), String> {
    for ext in set {
        let left: Vec<&Extension> = others
            .iter()
            .copied()
            .filter(|o| depends_on(o, &ext.id) && !set.iter().any(|s| s.id == o.id))
            .collect();
        if left.is_empty() {
            continue;
        }
        let root = set[0];
        let name = display_name(root);
        return Err(if ext.id == root.id {
            format!(
                "Cannot uninstall '{name}' extension. {} on this.",
                who(&left, "and other extension")
            )
        } else {
            // Code-OSS has a stray space after "extension" in the one-dependent message.
            let space = if left.len() == 1 { " " } else { "" };
            format!(
                "Cannot uninstall '{name}' extension{space}. It includes uninstalling '{}' extension and {} on this.",
                display_name(ext),
                who(&left, "and other extensions")
            )
        });
    }
    Ok(())
}

/// Everything "Uninstall All" removes, and the question to ask first.
/// Code-OSS `extensionsWorkbenchService.uninstall`.
pub fn uninstall_all<'a>(
    mut set: Vec<&'a Extension>,
    others: &[&'a Extension],
) -> (Vec<&'a Extension>, Option<String>) {
    let mut dependents = Vec::new();
    let mut next = 0;
    while let Some(ext) = set.get(next).copied() {
        for &other in others {
            if depends_on(other, &ext.id) && !set.iter().any(|s| s.id == other.id) {
                dependents.push(other);
                set.push(other);
            }
        }
        next += 1;
    }
    let prompt = (!dependents.is_empty()).then(|| {
        format!(
            "Cannot uninstall '{}' extension alone. {} on this. Do you want to uninstall all these extensions?",
            display_name(set[0]),
            who(&dependents, "and other extensions")
        )
    });
    (set, prompt)
}

/// Everything "Disable All" turns off, and the questions to ask first, in order. `set` is what the
/// user asked to disable (`set[0]`) with its pack; `enabled` is every enabled extension.
/// Code-OSS `extensionsWorkbenchService.checkAndSetEnablement`.
pub fn disable_all<'a>(
    set: Vec<&'a Extension>,
    enabled: &[&'a Extension],
) -> (Vec<&'a Extension>, Vec<String>) {
    let mut all = set.clone();
    let mut level = set;
    let mut questions = Vec::new();
    loop {
        let dependents: Vec<&Extension> = enabled
            .iter()
            .copied()
            .filter(|e| !all.iter().any(|a| a.id == e.id) && level.iter().any(|l| depends_on(e, &l.id)))
            .collect();
        // Named in the question: the first of this level that something depends on.
        let asked = level.iter().find_map(|of| {
            let by: Vec<&Extension> = dependents.iter().copied().filter(|d| depends_on(d, &of.id)).collect();
            (!by.is_empty()).then_some((*of, by))
        });
        let Some((of, by)) = asked else {
            return (all, questions);
        };
        questions.push(format!(
            "Cannot disable '{}' extension alone. {} on this. Do you want to disable all these extensions?",
            display_name(of),
            who(&by, "and other extensions")
        ));
        all.extend(&dependents);
        let parent = level[0];
        level = dependents;
        level.push(parent);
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

/// Reads `extension/package.json` from a local VSIX archive without unpacking it.
pub fn vsix_manifest(vsix_path: &Path) -> Result<Value, String> {
    let file = fs::File::open(vsix_path)
        .map_err(|e| format!("Failed to open {}: {e}", vsix_path.display()))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("Invalid VSIX archive: {e}"))?;
    let mut package = Vec::new();
    archive
        .by_name("extension/package.json")
        .map_err(|_| "extension/package.json not found inside zip.".to_string())?
        .take(16 * 1024 * 1024)
        .read_to_end(&mut package)
        .map_err(|e| format!("Invalid VSIX entry: {e}"))?;
    serde_json::from_slice(package.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&package))
        .map_err(|_| "VSIX invalid: package.json is not a JSON file.".to_string())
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
    if let Some(engine) = package["engines"]["vscode"].as_str()
        && !engine.is_empty()
        && !is_engine_valid(engine)
    {
        return Err(format!(
            "Unable to install extension '{id}' as it is not compatible with VS Code '{CODE_OSS_VERSION}'."
        ));
    }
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
        let meta = br#"{"version":"1.0.0","targetPlatform":"universal","files":{"download":"https://open-vsx.org/api/f/d.vsix","sha256":"https://open-vsx.org/api/f/d.sha256","manifest":"https://open-vsx.org/api/f/package.json"}}"#;
        let responses: HashMap<&str, Vec<u8>> = HashMap::from([
            ("https://open-vsx.org/api/acme/demo", meta.to_vec()),
            ("https://open-vsx.org/api/f/d.vsix", vsix),
            ("https://open-vsx.org/api/f/d.sha256", sha256.into_bytes()),
        ]);
        move |url| responses.get(url).cloned().ok_or_else(|| "HTTP 404".into())
    }

    #[test]
    fn sha256_mismatch_leaves_nothing() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");
        let fetch = served(package("demo", "1.0.0"), "0".repeat(64));
        let meta = latest("acme.demo", false, &fetch).unwrap();
        assert_eq!(meta.manifest, "https://open-vsx.org/api/f/package.json");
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

    fn engine_package(engine: &str) -> Vec<u8> {
        let json = format!(
            r#"{{"publisher":"Acme","name":"demo","version":"1.0.0","engines":{{"vscode":"{engine}"}}}}"#
        );
        build_vsix(&[("extension/package.json", json.as_bytes())])
    }

    #[test]
    fn incompatible_engine_refused() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");
        let message = "Unable to install extension 'acme.demo' as it is not compatible with VS Code '1.143.1'.";
        let file = vsix_file(&dir, &engine_package("^1.200.0"));
        assert_eq!(install_vsix(&file, &ext_dir), Err(message.to_string()));
        let vsix = engine_package("^1.200.0");
        let sum = format!("{:x}", Sha256::digest(&vsix));
        let fetch = served(vsix, sum);
        let meta = latest("acme.demo", false, &fetch).unwrap();
        assert_eq!(install_meta(&meta, &ext_dir, &fetch), Err(message.to_string()));
        assert!(!ext_dir.exists());
    }

    #[test]
    fn off_host_download_urls_are_not_followed() {
        let dir = tempdir().unwrap();
        let mut meta = Meta {
            id: "acme.demo".into(),
            version: "1.0.0".into(),
            download: "https://example.invalid/d.vsix".into(),
            sha256: None,
            manifest: String::new(),
            target_platform: None,
            published: None,
            pre_release: false,
            publisher_name: None,
        };
        let never = |url: &str| -> Result<Vec<u8>, String> { panic!("fetched {url}") };
        assert!(install_meta(&meta, dir.path(), &never).unwrap_err().starts_with("Not an Open VSX URL"));
        meta.download = "https://open-vsx.org/api/d.vsix".into();
        meta.sha256 = Some("http://open-vsx.org/api/d.sha256".into());
        let first_only = |url: &str| -> Result<Vec<u8>, String> {
            assert_eq!(url, "https://open-vsx.org/api/d.vsix");
            Ok(Vec::new())
        };
        assert!(install_meta(&meta, dir.path(), &first_only).unwrap_err().starts_with("Not an Open VSX URL"));
    }

    #[test]
    fn dependencies_resolve_in_the_roots_channel() {
        let dir = tempdir().unwrap();
        let api = "https://open-vsx.org/api";
        let version = |name: &str, v: &str, pre: bool| {
            format!(
                r#"{{"version":"{v}","preRelease":{pre},"files":{{"download":"{api}/{name}/{v}.vsix","manifest":"{api}/{name}/{v}/package.json"}}}}"#
            )
        };
        let mut pages: HashMap<String, String> = HashMap::new();
        for name in ["root", "dep"] {
            pages.insert(format!("{api}/acme/{name}"), version(name, "2.0.0", true));
            pages.insert(
                format!("{api}/v2/-/query?extensionId=acme.{name}&includeAllVersions=true&targetPlatform=universal&size=1000&offset=0"),
                format!(r#"{{"totalSize":2,"extensions":[{},{}]}}"#, version(name, "2.0.0", true), version(name, "1.0.0", false)),
            );
        }
        for v in ["1.0.0", "2.0.0"] {
            pages.insert(format!("{api}/root/{v}/package.json"), r#"{"extensionDependencies":["acme.dep"]}"#.into());
            pages.insert(format!("{api}/dep/{v}/package.json"), "{}".into());
        }
        let fetch = |url: &str| pages.get(url).map(|p| p.clone().into_bytes()).ok_or_else(|| "HTTP 404".into());
        for (pre, want) in [(false, "1.0.0"), (true, "2.0.0")] {
            let (plan, metas) = plan_gallery("Acme.Root", pre, dir.path(), &fetch).unwrap();
            assert_eq!(plan.install, ["acme.dep", "acme.root"]);
            let got: Vec<_> = metas.iter().map(|m| (m.id.as_str(), m.version.as_str())).collect();
            assert_eq!(got, [("acme.dep", want), ("acme.root", want)]);
        }
    }

    fn ext(id: &str, display: &str, deps: &[&str], pack: &[&str]) -> Extension {
        Extension {
            id: id.into(),
            dir: PathBuf::from(id),
            builtin: false,
            manifest: json!({"name": id, "displayName": display, "extensionDependencies": deps, "extensionPack": pack}),
        }
    }

    fn ids(set: &[&Extension]) -> Vec<String> {
        set.iter().map(|e| e.id.clone()).collect()
    }

    #[test]
    fn uninstalling_a_pack_takes_its_members() {
        let mut built_in = ext("a.builtin", "Built", &[], &[]);
        built_in.builtin = true;
        let all = [
            ext("a.pack", "Pack", &[], &["A.Member", "a.inner", "a.builtin", "a.absent"]),
            ext("a.member", "Member", &[], &[]),
            ext("a.inner", "Inner", &[], &["a.leaf", "a.pack"]),
            ext("a.leaf", "Leaf", &[], &[]),
            built_in,
            ext("a.other", "Other", &[], &[]),
        ];
        assert_eq!(ids(&pack_closure("a.pack", &all)), ["a.pack", "a.member", "a.inner", "a.leaf"]);
        assert_eq!(ids(&pack_closure("a.other", &all)), ["a.other"]);
        assert!(pack_closure("a.builtin", &all).is_empty());
    }

    #[test]
    fn dependents_refuse_with_code_oss_messages() {
        let all = [
            ext("a.base", "Base", &[], &[]),
            ext("a.one", "One", &["A.Base"], &[]),
            ext("a.two", "Two", &["a.base"], &[]),
            ext("a.three", "Three", &["a.base"], &[]),
            ext("a.pack", "Pack", &[], &["a.base"]),
        ];
        let refs: Vec<&Extension> = all.iter().collect();
        let check = |set: &[usize], others: &[usize]| {
            let set: Vec<_> = set.iter().map(|&i| refs[i]).collect();
            let others: Vec<_> = others.iter().map(|&i| refs[i]).collect();
            check_dependents(&set, &others)
        };
        assert_eq!(check(&[0], &[0]), Ok(()));
        assert_eq!(check(&[0], &[1]), Err("Cannot uninstall 'Base' extension. 'One' extension depends on this.".into()));
        assert_eq!(check(&[0], &[1, 2]), Err("Cannot uninstall 'Base' extension. 'One' and 'Two' extensions depend on this.".into()));
        assert_eq!(check(&[0], &[1, 2, 3]), Err("Cannot uninstall 'Base' extension. 'One', 'Two' and other extension depend on this.".into()));
        assert_eq!(check(&[0, 1], &[1]), Ok(()));
        assert_eq!(check(&[4, 0], &[1]), Err("Cannot uninstall 'Pack' extension . It includes uninstalling 'Base' extension and 'One' extension depends on this.".into()));
        assert_eq!(check(&[4, 0], &[1, 2]), Err("Cannot uninstall 'Pack' extension. It includes uninstalling 'Base' extension and 'One' and 'Two' extensions depend on this.".into()));
        assert_eq!(check(&[4, 0], &[1, 2, 3]), Err("Cannot uninstall 'Pack' extension. It includes uninstalling 'Base' extension and 'One', 'Two' and other extensions depend on this.".into()));
    }

    #[test]
    fn uninstall_all_asks_about_transitive_dependents() {
        let all = [
            ext("a.base", "Base", &[], &[]),
            ext("a.one", "One", &["a.base"], &[]),
            ext("a.two", "Two", &["a.one"], &[]),
        ];
        let refs: Vec<&Extension> = all.iter().collect();
        let (set, prompt) = uninstall_all(vec![refs[0]], &refs);
        assert_eq!(ids(&set), ["a.base", "a.one", "a.two"]);
        assert_eq!(prompt.unwrap(), "Cannot uninstall 'Base' extension alone. 'One' and 'Two' extensions depend on this. Do you want to uninstall all these extensions?");
        assert_eq!(uninstall_all(vec![refs[2]], &refs).1, None);
    }

    #[test]
    fn disabling_asks_as_code_oss() {
        let all = [
            ext("a.base", "Base", &[], &[]),
            ext("a.one", "One", &["A.Base"], &[]),
            ext("a.two", "Two", &["a.base"], &[]),
            ext("a.three", "Three", &["a.base"], &[]),
            ext("a.top", "Top", &["a.one"], &[]),
            ext("a.pack", "Pack", &[], &["a.base", "a.member"]),
            ext("a.member", "Member", &["a.base"], &[]),
        ];
        let refs: Vec<&Extension> = all.iter().collect();
        let ask = |set: &[usize], enabled: &[usize]| {
            let set: Vec<_> = set.iter().map(|&i| refs[i]).collect();
            let enabled: Vec<_> = enabled.iter().map(|&i| refs[i]).collect();
            let (set, questions) = disable_all(set, &enabled);
            (ids(&set), questions)
        };
        let question = |of: &str, rest: &str| {
            format!("Cannot disable '{of}' extension alone. {rest} on this. Do you want to disable all these extensions?")
        };
        assert_eq!(ask(&[0], &[0]).1, Vec::<String>::new());
        assert_eq!(ask(&[0], &[0, 1]).1, [question("Base", "'One' extension depends")]);
        assert_eq!(ask(&[0], &[0, 1, 2]).1, [question("Base", "'One' and 'Two' extensions depend")]);
        assert_eq!(ask(&[0], &[0, 1, 2, 3]).1, [question("Base", "'One', 'Two' and other extensions depend")]);
        // Each level asks again about what depends on the previous one.
        assert_eq!(
            ask(&[0], &[0, 1, 4]),
            (
                vec!["a.base".to_string(), "a.one".into(), "a.top".into()],
                vec![question("Base", "'One' extension depends"), question("One", "'Top' extension depends")]
            )
        );
        // A pack member needing another member of the same set isn't asked about.
        assert_eq!(ask(&[5, 0, 6], &[0, 5, 6]).1, Vec::<String>::new());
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
