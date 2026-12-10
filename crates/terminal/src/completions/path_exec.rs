//! PATH executable scanner for Windows Git Bash with per-directory caching.
//! Matches `extensions/terminal-suggest/src/env/pathExecutableCache.ts:81-218` and
//! `extensions/terminal-suggest/src/helpers/executable.ts:28-107`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use super::{Completion, CompletionKind};

/// The 13 default Windows executable extensions from
/// `extensions/terminal-suggest/src/helpers/executable.ts:28-45`.
pub const WINDOWS_DEFAULT_EXEC_EXTENSIONS: &[&str] = &[
    ".exe", ".bat", ".cmd", ".com", ".msi", ".ps1", ".vbs", ".js", ".jar", ".py", ".rb", ".pl",
    ".sh",
];

#[derive(Clone, Debug)]
struct CachedEntry {
    name: String,
    documentation: String,
}

#[derive(Clone, Debug)]
struct CachedDir {
    modified: Option<SystemTime>,
    entries: Vec<CachedEntry>,
}

fn dir_cache() -> &'static Mutex<HashMap<PathBuf, CachedDir>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedDir>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Checks whether `filename` matches one of the 13 default Windows executable extensions,
/// respecting optional `windowsExecutableExtensions` overrides.
/// Matches `WindowsExecutableExtensionsCache` in `extensions/terminal-suggest/src/helpers/executable.ts:52-107`.
pub fn is_windows_executable(filename: &str, overrides: Option<&HashMap<String, bool>>) -> bool {
    let Some(ext) = Path::new(filename).extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let dot_ext = format!(".{}", ext.to_ascii_lowercase());
    let bare_ext = ext.to_ascii_lowercase();

    if let Some(map) = overrides
        && let Some(&allowed) = map.get(&dot_ext).or_else(|| map.get(&bare_ext))
    {
        return allowed;
    }

    WINDOWS_DEFAULT_EXEC_EXTENSIONS.contains(&dot_ext.as_str())
}

/// Strips a Windows `\\?\` verbatim prefix if present.
pub(crate) fn strip_verbatim_prefix(path: &Path) -> String {
    let s = path.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

fn scan_dir(dir: &Path) -> Vec<CachedEntry> {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let Ok(sym_meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let is_symlink = sym_meta.file_type().is_symlink();
        let is_file = if is_symlink {
            fs::metadata(&path).map(|m| m.is_file()).unwrap_or(false)
        } else {
            sym_meta.is_file()
        };
        if !is_file {
            continue;
        }
        let doc = if is_symlink {
            match fs::canonicalize(&path) {
                Ok(real) if real != path => {
                    format!("{} -> {}", path.display(), strip_verbatim_prefix(&real))
                }
                _ => path.display().to_string(),
            }
        } else {
            path.display().to_string()
        };
        entries.push(CachedEntry {
            name,
            documentation: doc,
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

fn cached_dir_entries(dir: &Path) -> Vec<CachedEntry> {
    let modified = fs::metadata(dir).and_then(|m| m.modified()).ok();
    let guard = dir_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(cached) = guard.get(dir)
        && cached.modified == modified
    {
        return cached.entries.clone();
    }
    drop(guard);

    let entries = scan_dir(dir);
    let mut guard = dir_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(
        dir.to_path_buf(),
        CachedDir {
            modified,
            entries: entries.clone(),
        },
    );
    entries
}

/// Strips a recognized Windows executable extension (e.g. `docker.exe` -> `docker`,
/// `npm.cmd` -> `npm`), preserving dotfiles (`lastDotIndex > 0`).
/// Matches `removeAnyFileExtension` (`extensions/terminal-suggest/src/helpers/file.ts:6-8`)
/// and `extensions/terminal-suggest/src/terminalSuggestMain.ts:488-495`.
pub(crate) fn strip_windows_exe_ext<'a>(
    name: &'a str,
    overrides: Option<&HashMap<String, bool>>,
) -> &'a str {
    if is_windows_executable(name, overrides)
        && let Some((stem, _)) = name.rsplit_once('.')
        && !stem.is_empty()
    {
        return stem;
    }
    name
}

/// Returns true if `cmd_lower` (extension stripped, lowercase) matches any executable in `path_env`.
/// Matches `specLabelToAvailableCommandMap` in
/// `extensions/terminal-suggest/src/fig/figInterface.ts:51-60`.
pub fn has_path_command(
    path_env: &str,
    cmd_lower: &str,
    overrides: Option<&HashMap<String, bool>>,
) -> bool {
    let mut visited_dirs = HashSet::new();
    for raw_dir in path_env.split(';') {
        let trimmed = raw_dir.trim().trim_matches('"');
        if trimmed.is_empty() {
            continue;
        }
        let dir = PathBuf::from(trimmed);
        if !visited_dirs.insert(dir.clone()) {
            continue;
        }
        for entry in cached_dir_entries(&dir) {
            if !is_windows_executable(&entry.name, overrides) {
                continue;
            }
            if strip_windows_exe_ext(&entry.name, overrides).eq_ignore_ascii_case(cmd_lower) {
                return true;
            }
        }
    }
    false
}

/// Scans `path_env` (`;`-delimited on Windows) for executable files, using the per-directory cache.
pub fn path_completions(
    path_env: &str,
    replacement_start: usize,
    replacement_len: usize,
    overrides: Option<&HashMap<String, bool>>,
    seen: &mut HashSet<String>,
) -> Vec<Completion> {
    let mut out = Vec::new();
    let mut visited_dirs = HashSet::new();

    for raw_dir in path_env.split(';') {
        let trimmed = raw_dir.trim().trim_matches('"');
        if trimmed.is_empty() {
            continue;
        }
        let dir = PathBuf::from(trimmed);
        if !visited_dirs.insert(dir.clone()) {
            continue;
        }
        for entry in cached_dir_entries(&dir) {
            if !is_windows_executable(&entry.name, overrides) {
                continue;
            }
            if !seen.insert(entry.name.to_ascii_lowercase()) {
                continue;
            }
            out.push(Completion {
                label: entry.name,
                detail: None,
                documentation: Some(entry.documentation),
                kind: CompletionKind::Method,
                replacement_start,
                replacement_len,
            });
        }
    }

    out
}
