//! Filesystem completion resolver for Windows Git Bash.
//! Matches `TerminalCompletionService.resolveResources` in
//! `src/vs/workbench/contrib/terminalContrib/suggest/browser/terminalCompletionService.ts:250-708`
//! and `terminalGitBashHelpers.ts:14-42`.

use std::fs;
use std::path::{Path, PathBuf};

use super::path_exec::strip_verbatim_prefix;
use super::{Completion, CompletionKind};

/// Options controlling filesystem resource resolution.
#[derive(Clone, Copy, Debug)]
pub struct ResourceOptions<'a> {
    pub cwd: Option<&'a Path>,
    pub home: Option<&'a Path>,
    pub cdpath: Option<&'a str>,
    pub show_files: bool,
    pub show_directories: bool,
    pub is_cd_command: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PathType {
    Relative,
    Tilde,
    Absolute,
}

/// Converts a Git Bash absolute path to a Windows absolute path.
/// Matches `gitBashToWindowsPath` in `terminalGitBashHelpers.ts:14-29`.
pub fn git_bash_to_windows_path(path: &str, drive_letter: Option<&str>) -> String {
    let system_drive = drive_letter.unwrap_or("C:").to_ascii_uppercase();
    if path == "/" {
        return format!("{system_drive}\\");
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 2
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && (bytes.len() == 2 || bytes[2] == b'/')
    {
        let drive = (bytes[1] as char).to_ascii_uppercase();
        let rest = if bytes.len() > 2 {
            path[2..].replace('/', "\\")
        } else {
            "\\".to_string()
        };
        return format!("{drive}:{rest}");
    }
    path.replace('/', "\\")
}

/// Converts a Windows absolute path (e.g. `C:\Users\foo`) to a Git Bash path (`/c/Users/foo`).
/// Matches `windowsToGitBashPath` in `terminalGitBashHelpers.ts:37-42`.
pub fn windows_to_git_bash_path(path: &str) -> String {
    let bytes = path.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = path[3..].replace('\\', "/");
        return format!("/{drive}/{rest}");
    }
    path.replace('\\', "/")
}

/// Escapes Bash metacharacters in file/folder completion labels.
/// Matches `escapeTerminalCompletionLabel` in `terminalCompletionService.ts:683-689`.
pub fn escape_bash_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    for ch in label.chars() {
        if matches!(
            ch,
            '[' | ']' | '(' | ')' | '\'' | '"' | '\\' | '`' | '*' | '?' | ';' | '|' | '&' | '<' | '>'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Strips a `VAR=rhs` prefix if present, returning `(rhs, char_offset_from_start)`.
/// Matches `terminalCompletionService.ts:283-286`.
fn strip_env_var_prefix(last_word: &str) -> (&str, usize) {
    if let Some(eq_idx) = last_word.find('=') {
        let lhs = &last_word[..eq_idx];
        let rhs = &last_word[eq_idx + 1..];
        if !lhs.is_empty()
            && !rhs.is_empty()
            && lhs.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_')
        {
            return (rhs, eq_idx + 1);
        }
    }
    (last_word, 0)
}

/// Matches `getIsAbsolutePath` for Git Bash in `terminalCompletionService.ts:691-694`.
fn is_git_bash_absolute(word: &str) -> bool {
    if word.starts_with('/') {
        return true;
    }
    let bytes = word.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/'
}

/// Matches `addPathRelativePrefix` in `terminalCompletionService.ts:669-677`.
fn add_path_relative_prefix(text: &str, sep: char, has_dot_prefix: bool) -> String {
    if !has_dot_prefix {
        if text.starts_with(sep) {
            return format!(".{text}");
        }
        return format!(".{sep}{text}");
    }
    text.to_string()
}

fn is_windows_absolute(word: &str) -> bool {
    let bytes = word.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// Matches `getFriendlyPath` for Git Bash (`sep = '\\'`) in `terminalCompletionService.ts:655-663`.
fn friendly_path(path: &Path, is_dir: bool) -> String {
    let mut s = strip_verbatim_prefix(path).replace('/', "\\");
    if is_dir && !s.ends_with('\\') {
        s.push('\\');
    }
    s
}

/// Resolves filesystem completions (`.`, children, `$CDPATH`, `../`, `~`) for Git Bash.
pub fn resolve_resources(
    opts: ResourceOptions<'_>,
    last_word_raw: &str,
    replacement_start: usize,
    replacement_len: usize,
) -> Vec<Completion> {
    resolve_resources_for_shell(
        opts,
        super::shell_globals::SuggestShell::GitBash,
        last_word_raw,
        replacement_start,
        replacement_len,
    )
}

/// Resolves filesystem completions using shell-appropriate path separators and escaping.
/// Matches `TerminalCompletionService.resolveResources` in
/// `src/vs/workbench/contrib/terminalContrib/suggest/browser/terminalCompletionService.ts:250-708`.
pub fn resolve_resources_for_shell(
    opts: ResourceOptions<'_>,
    shell: super::shell_globals::SuggestShell,
    last_word_raw: &str,
    replacement_start: usize,
    replacement_len: usize,
) -> Vec<Completion> {
    // Files requested implies folders requested (`terminalCompletionService.ts:261`).
    let show_directories = opts.show_directories || opts.show_files;
    let show_files = opts.show_files;
    if !show_directories && !show_files {
        return Vec::new();
    }

    let use_windows_paths = shell.is_powershell();
    let sep = if use_windows_paths { '\\' } else { '/' };

    let (last_word, env_prefix_chars) = strip_env_var_prefix(last_word_raw);
    let repl_start = replacement_start + env_prefix_chars;
    let repl_len = replacement_len.saturating_sub(env_prefix_chars);

    let last_slash = if use_windows_paths {
        last_word.rfind(['\\', '/'])
    } else {
        last_word.rfind('/')
    };
    let last_word_folder: String = match last_slash {
        Some(idx) => {
            let slice = &last_word[..=idx];
            if use_windows_paths {
                slice.replace('/', "\\")
            } else {
                slice.to_string()
            }
        }
        None => String::new(),
    };
    let has_dot_prefix = last_word_folder.starts_with("./")
        || last_word_folder.starts_with("../")
        || last_word_folder.starts_with(".\\")
        || last_word_folder.starts_with("..\\")
        || last_word_folder == "."
        || last_word_folder == "..";

    let path_type = if last_word.starts_with('~') && last_word_folder.starts_with('~') {
        PathType::Tilde
    } else if (use_windows_paths && is_windows_absolute(last_word))
        || (!use_windows_paths && is_git_bash_absolute(last_word))
    {
        PathType::Absolute
    } else {
        PathType::Relative
    };

    let system_drive = std::env::var("SystemDrive").ok();
    let target_dir: Option<PathBuf> = match path_type {
        PathType::Relative => opts.cwd.map(|cwd| {
            let unescaped = last_word_folder.replace("\\ ", " ");
            if unescaped.is_empty() || unescaped == "./" || unescaped == ".\\" {
                cwd.to_path_buf()
            } else {
                let rel = unescaped
                    .strip_prefix("./")
                    .or_else(|| unescaped.strip_prefix(".\\"))
                    .unwrap_or(&unescaped);
                cwd.join(rel)
            }
        }),
        PathType::Tilde => opts.home.map(|home| {
            let rest = last_word_folder
                .strip_prefix('~')
                .unwrap_or("")
                .trim_start_matches(['/', '\\'])
                .replace("\\ ", " ");
            if rest.is_empty() {
                home.to_path_buf()
            } else {
                home.join(rest)
            }
        }),
        PathType::Absolute => {
            let unescaped = last_word_folder.replace("\\ ", " ");
            if !use_windows_paths && unescaped.starts_with('/') {
                Some(PathBuf::from(git_bash_to_windows_path(
                    &unescaped,
                    system_drive.as_deref(),
                )))
            } else {
                Some(PathBuf::from(unescaped))
            }
        }
    };

    let Some(target_dir) = target_dir else {
        return Vec::new();
    };
    if !target_dir.is_dir() {
        return Vec::new();
    }

    let mut completions = Vec::new();

    // 1. Current directory entry (`.` / `./src/` / `.\src\` / `~/` / `/c/.../`)
    // Matches `terminalCompletionService.ts:444-470`.
    if show_directories {
        let label = match path_type {
            PathType::Tilde | PathType::Absolute => last_word_folder.clone(),
            PathType::Relative => {
                if last_word_folder.is_empty() {
                    ".".to_string()
                } else {
                    add_path_relative_prefix(&last_word_folder, sep, has_dot_prefix)
                }
            }
        };
        completions.push(Completion {
            label,
            detail: Some(friendly_path(&target_dir, true)),
            documentation: None,
            kind: CompletionKind::Folder,
            replacement_start: repl_start,
            replacement_len: repl_len,
        });
    }

    // 2. Direct children (`terminalCompletionService.ts:478-546`).
    if let Ok(read_dir) = fs::read_dir(&target_dir) {
        let mut child_entries: Vec<_> = read_dir.flatten().collect();
        child_entries.sort_by_key(|e| e.file_name());

        for entry in child_entries {
            let child_path = entry.path();
            let Ok(sym_meta) = fs::symlink_metadata(&child_path) else {
                continue;
            };
            let is_symlink = sym_meta.file_type().is_symlink();
            let target_meta = if is_symlink {
                fs::metadata(&child_path).ok()
            } else {
                Some(sym_meta)
            };
            let Some(meta) = target_meta else {
                continue;
            };
            let is_dir = meta.is_dir();
            let is_file = meta.is_file();

            let kind = if show_directories && is_dir {
                if is_symlink {
                    CompletionKind::SymbolicLinkFolder
                } else {
                    CompletionKind::Folder
                }
            } else if show_files && is_file {
                if is_symlink {
                    CompletionKind::SymbolicLinkFile
                } else {
                    CompletionKind::File
                }
            } else {
                continue;
            };

            let name = entry.file_name().to_string_lossy().into_owned();
            let mut label = last_word_folder.clone();
            if !label.is_empty() && !label.ends_with(sep) {
                label.push(sep);
            }
            label.push_str(&name);
            if path_type == PathType::Relative {
                label = add_path_relative_prefix(&label, sep, has_dot_prefix);
            }
            if is_dir && !label.ends_with(sep) {
                label.push(sep);
            }
            // Code-OSS `terminalCompletionService.ts:683-689`: do not bash-escape PowerShell labels.
            if !use_windows_paths {
                label = escape_bash_label(&label);
            }

            let detail = if is_symlink {
                match fs::canonicalize(&child_path) {
                    Ok(real) if real != child_path => Some(format!(
                        "{} -> {}",
                        friendly_path(&child_path, is_dir),
                        friendly_path(&real, is_dir)
                    )),
                    _ => Some(friendly_path(&child_path, is_dir)),
                }
            } else {
                Some(friendly_path(&child_path, is_dir))
            };

            completions.push(Completion {
                label,
                detail,
                documentation: None,
                kind,
                replacement_start: repl_start,
                replacement_len: repl_len,
            });
        }
    }

    // 3. $CDPATH support for `cd ` (`terminalCompletionService.ts:552-591`, default `'absolute'`).
    if path_type == PathType::Relative
        && show_directories
        && opts.is_cd_command
        && let Some(cdpath) = opts.cdpath
    {
        let cdpath_sep = if use_windows_paths { ';' } else { ':' };
        for raw_entry in cdpath.split(cdpath_sep) {
            let trimmed = raw_entry.trim();
            if trimmed.is_empty() {
                continue;
            }
            let dir_path = if !use_windows_paths && trimmed.starts_with('/') {
                PathBuf::from(git_bash_to_windows_path(trimmed, system_drive.as_deref()))
            } else if let Some(cwd) = opts.cwd {
                cwd.join(trimmed)
            } else {
                PathBuf::from(trimmed)
            };
            let Ok(read_dir) = fs::read_dir(&dir_path) else {
                continue;
            };
            let mut entries: Vec<_> = read_dir.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                let child_path = entry.path();
                if !child_path.is_dir() {
                    continue;
                }
                let mut label = if use_windows_paths {
                    friendly_path(&child_path, true)
                } else {
                    windows_to_git_bash_path(&strip_verbatim_prefix(&child_path))
                };
                if !label.ends_with(sep) {
                    label.push(sep);
                }
                if !use_windows_paths {
                    label = escape_bash_label(&label);
                }
                completions.push(Completion {
                    label,
                    detail: Some("CDPATH".to_string()),
                    documentation: None,
                    kind: CompletionKind::Folder,
                    replacement_start: repl_start,
                    replacement_len: repl_len,
                });
            }
        }
    }

    // 4. Parent directory `../` or `..\` at bottom (`terminalCompletionService.ts:598-611`).
    if path_type == PathType::Relative && show_directories {
        let label = if last_word_folder.is_empty() {
            format!("..{sep}")
        } else {
            add_path_relative_prefix(&format!("{last_word_folder}..{sep}"), sep, has_dot_prefix)
        };
        let parent_dir = target_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| target_dir.join(".."));
        completions.push(Completion {
            label,
            detail: Some(friendly_path(&parent_dir, true)),
            documentation: None,
            kind: CompletionKind::Folder,
            replacement_start: repl_start,
            replacement_len: repl_len,
        });
    }

    // 5. Home directory `~` when relative and no slash typed yet (`terminalCompletionService.ts:618-636`).
    if path_type == PathType::Relative
        && !last_word_folder.contains('/')
        && !last_word_folder.contains('\\')
    {
        let detail = opts
            .home
            .map(|h| friendly_path(h, true))
            .unwrap_or_else(|| {
                if use_windows_paths {
                    "Home directory".to_string()
                } else {
                    "$HOME".to_string()
                }
            });
        completions.push(Completion {
            label: "~".to_string(),
            detail: Some(detail),
            documentation: None,
            kind: CompletionKind::Folder,
            replacement_start: repl_start,
            replacement_len: repl_len,
        });
    }

    completions
}
