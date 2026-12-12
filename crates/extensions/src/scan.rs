use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::nls::apply_nls;

#[derive(Clone, Debug, PartialEq)]
pub struct Extension {
    /// `"publisher.name"`, lowercased.
    pub id: String,
    pub dir: PathBuf,
    pub builtin: bool,
    /// Parsed `package.json` with `"%key%"` strings resolved from `package.nls.json`.
    pub manifest: Value,
}

/// Scans extension directories (`(path, builtin)`).
/// A user extension overrides a built-in one with the same id.
/// Folders with a missing or invalid `package.json` are skipped with a warning.
pub fn scan(dirs: &[(PathBuf, bool)]) -> (Vec<Extension>, Vec<String>) {
    let mut exts: Vec<Extension> = Vec::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();
    let mut warnings: Vec<String> = Vec::new();

    for (root, builtin) in dirs {
        let root_abs = std::path::absolute(root).unwrap_or_else(|_| root.clone());
        let entries = match std::fs::read_dir(&root_abs) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                warnings.push(format!("can't read {}: {e}", root_abs.display()));
                continue;
            }
        };

        let mut subdirs: Vec<PathBuf> = Vec::new();
        for entry in entries {
            match entry {
                Ok(e) => {
                    let path = e.path();
                    if path.is_dir() {
                        subdirs.push(path);
                    }
                }
                Err(e) => warnings.push(format!("can't read entry in {}: {e}", root_abs.display())),
            }
        }
        subdirs.sort();

        let removed = obsolete(&root_abs);
        for ext_dir in subdirs {
            let name = ext_dir.file_name().and_then(OsStr::to_str).unwrap_or_default();
            // Uninstalled or replaced, and (in user folders) install scratch directories.
            if removed.contains(name) || (!*builtin && name.starts_with('.')) {
                continue;
            }
            let Some(ext) = load_extension(&ext_dir, *builtin, &mut warnings) else {
                continue;
            };
            if let Some(&idx) = by_id.get(&ext.id) {
                // User extensions always win over built-in ones, regardless of directory order.
                if !exts[idx].builtin && ext.builtin {
                    continue;
                }
                exts[idx] = ext;
            } else {
                by_id.insert(ext.id.clone(), exts.len());
                exts.push(ext);
            }
        }
    }

    (exts, warnings)
}

/// The folders of `root` listed in its `.obsolete` file (Code-OSS's `{"<folder>": true}`):
/// uninstalled or replaced, awaiting deletion.
pub fn obsolete(root: &Path) -> HashSet<String> {
    std::fs::read(root.join(".obsolete"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<HashMap<String, Value>>(&bytes).ok())
        .into_iter()
        .flatten()
        .filter(|(_, removed)| *removed == Value::Bool(true))
        .map(|(folder, _)| folder)
        .collect()
}

fn load_extension(ext_dir: &Path, builtin: bool, warnings: &mut Vec<String>) -> Option<Extension> {
    let pkg_path = ext_dir.join("package.json");
    let raw = match std::fs::read_to_string(&pkg_path) {
        Ok(text) => text,
        Err(e) => {
            warnings.push(format!("skipping {}: can't read package.json: {e}", ext_dir.display()));
            return None;
        }
    };
    let mut manifest: Value = match serde_json::from_str(raw.strip_prefix('\u{feff}').unwrap_or(&raw)) {
        Ok(v) => v,
        Err(e) => {
            warnings.push(format!("skipping {}: invalid package.json: {e}", ext_dir.display()));
            return None;
        }
    };

    let Some(obj) = manifest.as_object() else {
        warnings.push(format!("skipping {}: package.json root is not an object", ext_dir.display()));
        return None;
    };
    let publisher = obj.get("publisher").and_then(Value::as_str).filter(|s| !s.is_empty());
    let name = obj.get("name").and_then(Value::as_str).filter(|s| !s.is_empty());
    let (Some(publisher), Some(name)) = (publisher, name) else {
        warnings.push(format!(
            "skipping {}: package.json missing publisher or name",
            ext_dir.display()
        ));
        return None;
    };
    let id = format!("{}.{}", publisher.to_lowercase(), name.to_lowercase());

    if let Some(warning) = apply_nls(ext_dir, &mut manifest) {
        warnings.push(warning);
    }

    Some(Extension {
        id,
        dir: ext_dir.to_path_buf(),
        builtin,
        manifest,
    })
}

/// Default user extensions directory: `%USERPROFILE%\.edoctsur\extensions` on Windows,
/// `$HOME/.edoctsur/extensions` elsewhere; `None` if neither variable is set.
pub fn user_extensions_dir() -> Option<PathBuf> {
    resolve_user_extensions_dir(
        cfg!(windows),
        std::env::var_os("USERPROFILE").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

fn resolve_user_extensions_dir(
    is_windows: bool,
    userprofile: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Option<PathBuf> {
    let userprofile = userprofile.filter(|s| !s.is_empty());
    let home = home.filter(|s| !s.is_empty());
    let base = if is_windows {
        userprofile.or(home)
    } else {
        home
    }?;
    Some(PathBuf::from(base).join(".edoctsur").join("extensions"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_extensions_dir_follows_platform_env_vars() {
        let win = resolve_user_extensions_dir(
            true,
            Some(OsStr::new("C:\\Profile")),
            Some(OsStr::new("/home/alt")),
        );
        assert_eq!(win, Some(PathBuf::from("C:\\Profile").join(".edoctsur").join("extensions")));

        let unix = resolve_user_extensions_dir(
            false,
            Some(OsStr::new("C:\\Profile")),
            Some(OsStr::new("/home/alt")),
        );
        assert_eq!(unix, Some(PathBuf::from("/home/alt").join(".edoctsur").join("extensions")));

        assert_eq!(resolve_user_extensions_dir(true, None, None), None);
        assert_eq!(resolve_user_extensions_dir(false, Some(OsStr::new("C:\\Profile")), None), None);
        assert_eq!(resolve_user_extensions_dir(true, Some(OsStr::new("")), None), None);
    }

    #[test]
    fn obsolete_and_dot_folders_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["a.old-1.0.0", "a.new-1.0.0", ".temp"] {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
            let name = folder.trim_start_matches('.').replace('.', "-");
            std::fs::write(
                dir.path().join(folder).join("package.json"),
                format!(r#"{{"publisher":"a","name":"{name}"}}"#),
            )
            .unwrap();
        }
        std::fs::write(dir.path().join(".obsolete"), r#"{"a.old-1.0.0":true}"#).unwrap();
        let (exts, _) = scan(&[(dir.path().to_path_buf(), false)]);
        let found: Vec<_> = exts.iter().map(|e| e.dir.file_name().unwrap()).collect();
        assert_eq!(found, ["a.new-1.0.0"]);
    }

    #[test]
    fn nonexistent_scan_root_is_ignored_without_warning() {
        let missing = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/does-not-exist");
        let (exts, warnings) = scan(&[(missing, false)]);
        assert!(exts.is_empty());
        assert!(warnings.is_empty());
    }
}
