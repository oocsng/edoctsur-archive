use std::collections::HashMap;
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

        for ext_dir in subdirs {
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
    fn nonexistent_scan_root_is_ignored_without_warning() {
        let missing = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/does-not-exist");
        let (exts, warnings) = scan(&[(missing, false)]);
        assert!(exts.is_empty());
        assert!(warnings.is_empty());
    }
}
