//! Shell-specific globals (live aliases and PowerShell cmdlets/commands) and caching.
//! Matches `extensions/terminal-suggest/src/shell/{bash,zsh,fish,pwsh,common}.ts`
//! and `extensions/terminal-suggest/src/terminalSuggestMain.ts:46-185,582-597`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use serde_json::Value;

use super::{Completion, CompletionKind};

/// 7-day cache TTL (`extensions/terminal-suggest/src/terminalSuggestMain.ts:52`).
pub const CACHE_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Supported shell types for terminal suggest.
/// Matches `TerminalShellType` in `extensions/terminal-suggest/src/constants.ts:12-19`
/// and `getTerminalShellType` in `extensions/terminal-suggest/src/terminalSuggestMain.ts:582-597`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SuggestShell {
    Bash,
    GitBash,
    Zsh,
    Fish,
    PowerShell,
    WindowsPowerShell,
}

impl SuggestShell {
    /// Maps a shell executable path or filename to its `SuggestShell`, or `None` for
    /// unsupported shells (such as `cmd.exe`), matching `terminalSuggestMain.ts:264-267,582-597`.
    pub fn from_executable(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
        match name.as_str() {
            "bash.exe" => Some(Self::GitBash),
            "bash" => Some(if cfg!(windows) { Self::GitBash } else { Self::Bash }),
            "pwsh.exe" | "pwsh" => Some(Self::PowerShell),
            "powershell.exe" | "powershell" => Some(Self::WindowsPowerShell),
            "zsh.exe" | "zsh" => Some(Self::Zsh),
            "fish.exe" | "fish" => Some(Self::Fish),
            _ => None,
        }
    }

    pub fn is_powershell(self) -> bool {
        matches!(self, Self::PowerShell | Self::WindowsPowerShell)
    }

    pub fn is_bash(self) -> bool {
        matches!(self, Self::Bash | Self::GitBash)
    }
}

/// A cached shell global (alias, PowerShell cmdlet/function/command).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellGlobal {
    pub label: String,
    pub detail: Option<String>,
    pub kind: CompletionKind,
}

impl ShellGlobal {
    pub fn to_completion(&self, replacement_start: usize, replacement_len: usize) -> Completion {
        Completion {
            label: self.label.clone(),
            detail: self.detail.clone(),
            documentation: None,
            kind: self.kind,
            replacement_start,
            replacement_len,
        }
    }
}

#[derive(Clone, Debug)]
struct CacheEntry {
    globals: Vec<ShellGlobal>,
    path_env: Option<String>,
    timestamp: SystemTime,
}

#[derive(Default)]
struct GlobalsCache {
    entries: HashMap<(SuggestShell, PathBuf), CacheEntry>,
    /// Per-key lock to deduplicate concurrent fetches (`terminalSuggestMain.ts:48,144-182`).
    inflight: HashMap<(SuggestShell, PathBuf), Arc<Mutex<()>>>,
}

fn cache() -> &'static Mutex<GlobalsCache> {
    static CACHE: OnceLock<Mutex<GlobalsCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(GlobalsCache::default()))
}

/// Clears all cached shell globals (`terminalSuggestMain.ts:323-325`).
pub fn clear_cached_globals() {
    let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.entries.clear();
}

/// Returns cached shell globals for `(shell, exe)`, fetching on miss, 7-day expiry,
/// or `PATH` change (`terminalSuggestMain.ts:86-185`).
pub fn cached_shell_globals(
    shell: SuggestShell,
    exe: &Path,
    path_env: Option<&str>,
) -> Vec<ShellGlobal> {
    cached_shell_globals_with(shell, exe, path_env, SystemTime::now(), fetch_shell_globals)
}

pub(crate) fn cached_shell_globals_with<F>(
    shell: SuggestShell,
    exe: &Path,
    path_env: Option<&str>,
    now: SystemTime,
    fetcher: F,
) -> Vec<ShellGlobal>
where
    F: FnOnce(SuggestShell, &Path) -> Vec<ShellGlobal>,
{
    let key = (shell, exe.to_path_buf());
    let key_lock = {
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = check_cache_hit(&mut guard.entries, &key, path_env, now) {
            return hit;
        }
        guard
            .inflight
            .entry(key.clone())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };

    // Serialize fetches for the same `(shell, exe)` so concurrent requests don't double-spawn.
    let _inflight_guard = key_lock.lock().unwrap_or_else(|e| e.into_inner());

    // Re-check cache after acquiring per-key lock.
    {
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = check_cache_hit(&mut guard.entries, &key, path_env, now) {
            return hit;
        }
    }

    let globals = fetcher(shell, exe);
    let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.entries.insert(
        key,
        CacheEntry {
            globals: globals.clone(),
            path_env: path_env.map(ToOwned::to_owned),
            timestamp: now,
        },
    );
    globals
}

fn check_cache_hit(
    entries: &mut HashMap<(SuggestShell, PathBuf), CacheEntry>,
    key: &(SuggestShell, PathBuf),
    path_env: Option<&str>,
    now: SystemTime,
) -> Option<Vec<ShellGlobal>> {
    let entry = entries.get(key)?;
    let expired = now
        .duration_since(entry.timestamp)
        .is_ok_and(|age| age > CACHE_MAX_AGE);
    if expired {
        entries.remove(key);
        return None;
    }
    if entry.path_env.as_deref() != path_env {
        return None;
    }
    Some(entry.globals.clone())
}

/// Parses `bash -ic alias` output.
/// Matches `extensions/terminal-suggest/src/shell/bash.ts:18-21` and `common.ts:70-96`:
/// `/^alias (?<alias>[a-zA-Z0-9\.:-]+)='(?<resolved>.+)'$/`.
pub fn parse_bash_aliases(output: &str) -> Vec<ShellGlobal> {
    let mut result = Vec::new();
    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        let Some(rest) = line.strip_prefix("alias ") else {
            continue;
        };
        let Some(eq) = rest.find("='") else {
            continue;
        };
        let alias = &rest[..eq];
        if alias.is_empty()
            || !alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-'))
        {
            continue;
        }
        let Some(resolved) = rest[eq + 2..].strip_suffix('\'') else {
            continue;
        };
        if resolved.is_empty() {
            continue;
        }
        result.push(ShellGlobal {
            label: alias.to_string(),
            detail: Some(resolved.to_string()),
            kind: CompletionKind::Alias,
        });
    }
    result
}

/// Parses `zsh -ic alias` output.
/// Matches `extensions/terminal-suggest/src/shell/zsh.ts:21-24` and `common.ts:70-96`:
/// `/^(?<alias>[a-zA-Z0-9\._:-]+)=(?<quote>['"]?)(?<resolved>.+?)\k<quote>$/`.
pub fn parse_zsh_aliases(output: &str) -> Vec<ShellGlobal> {
    let mut result = Vec::new();
    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        let Some(eq) = line.find('=') else {
            continue;
        };
        let alias = &line[..eq];
        if alias.is_empty()
            || !alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
        {
            continue;
        }
        let rhs = &line[eq + 1..];
        let resolved = if let Some(inner) = rhs.strip_prefix('\'').and_then(|s| s.strip_suffix('\''))
        {
            inner
        } else if let Some(inner) = rhs.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            inner
        } else {
            rhs
        };
        if resolved.is_empty() {
            continue;
        }
        result.push(ShellGlobal {
            label: alias.to_string(),
            detail: Some(resolved.to_string()),
            kind: CompletionKind::Alias,
        });
    }
    result
}

/// Parses `fish -ic alias` output.
/// Matches `extensions/terminal-suggest/src/shell/fish.ts:89-91` and `common.ts:70-96`:
/// `/^alias (?<alias>[a-zA-Z0-9\.:-]+) (?<resolved>.+)$/`.
pub fn parse_fish_aliases(output: &str) -> Vec<ShellGlobal> {
    let mut result = Vec::new();
    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        let Some(rest) = line.strip_prefix("alias ") else {
            continue;
        };
        let Some(sp) = rest.find(' ') else {
            continue;
        };
        let alias = &rest[..sp];
        if alias.is_empty()
            || !alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-'))
        {
            continue;
        }
        let resolved = &rest[sp + 1..];
        if resolved.is_empty() {
            continue;
        }
        result.push(ShellGlobal {
            label: alias.to_string(),
            detail: Some(resolved.to_string()),
            kind: CompletionKind::Alias,
        });
    }
    result
}

/// Maps PowerShell `CommandType` enum values to `CompletionKind`.
/// Matches `pwshCommandTypeToCompletionKind` in `extensions/terminal-suggest/src/shell/pwsh.ts:34-55`.
fn pwsh_command_type_kind(command_type: i64) -> CompletionKind {
    match command_type {
        1 => CompletionKind::Alias,
        2 | 4 | 8 | 16 | 32 | 64 => CompletionKind::Method,
        256 => CompletionKind::Argument,
        _ => CompletionKind::Method,
    }
}

fn opt_str_field<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    match obj.get(key) {
        Some(Value::String(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn valid_opt_str_field(obj: &serde_json::Map<String, Value>, key: &str) -> bool {
    matches!(obj.get(key), None | Some(Value::Null) | Some(Value::String(_)))
}

/// Validates an entry matching `isPwshGetCommandEntry` (`extensions/terminal-suggest/src/shell/pwsh.ts:148-158`).
fn is_pwsh_entry(val: &Value) -> Option<(&serde_json::Map<String, Value>, &str, i64)> {
    let obj = val.as_object()?;
    let name = obj.get("Name")?.as_str()?;
    let cmd_type = obj.get("CommandType")?.as_i64()?;
    if !valid_opt_str_field(obj, "DisplayName")
        || !valid_opt_str_field(obj, "Definition")
        || !valid_opt_str_field(obj, "ModuleName")
        || !valid_opt_str_field(obj, "Version")
    {
        return None;
    }
    Some((obj, name, cmd_type))
}

fn build_pwsh_detail(definition: Option<&str>, module: Option<&str>, version: Option<&str>) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(def) = definition
        && !def.is_empty()
    {
        parts.push(def.to_string());
    }
    if let (Some(m), Some(v)) = (module, version)
        && !m.is_empty()
        && !v.is_empty()
    {
        parts.push(format!("{m} v{v}"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n\n"))
    }
}

/// Parses `Get-Command -CommandType Alias ... | ConvertTo-Json` output.
/// Matches `getAliases` in `extensions/terminal-suggest/src/shell/pwsh.ts:57-101`.
pub fn parse_pwsh_aliases(output: &str) -> Vec<ShellGlobal> {
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(output) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for item in &arr {
        let Some((obj, name, _)) = is_pwsh_entry(item) else {
            continue;
        };
        let display_name = opt_str_field(obj, "DisplayName");
        // Aliases sometimes use the same Name and DisplayName; show as Method in that case (`pwsh.ts:75-76`).
        let is_alias = display_name != Some(name);
        let detail = build_pwsh_detail(
            opt_str_field(obj, "Definition"),
            opt_str_field(obj, "ModuleName"),
            opt_str_field(obj, "Version"),
        );
        result.push(ShellGlobal {
            label: name.to_string(),
            detail,
            kind: if is_alias {
                CompletionKind::Alias
            } else {
                CompletionKind::Method
            },
        });
    }
    result
}

/// Parses `Get-Command -All ... | ConvertTo-Json` output.
/// Matches `getCommands` in `extensions/terminal-suggest/src/shell/pwsh.ts:103-137`.
pub fn parse_pwsh_commands(output: &str) -> Vec<ShellGlobal> {
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(output) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for item in &arr {
        let Some((obj, name, cmd_type)) = is_pwsh_entry(item) else {
            continue;
        };
        // Skip aliases here; they come from `getAliases` (`pwsh.ts:121`).
        if cmd_type == 1 {
            continue;
        }
        let detail = build_pwsh_detail(
            opt_str_field(obj, "Definition").map(str::trim),
            opt_str_field(obj, "ModuleName"),
            opt_str_field(obj, "Version"),
        );
        result.push(ShellGlobal {
            label: name.to_string(),
            detail,
            kind: pwsh_command_type_kind(cmd_type),
        });
    }
    result
}

fn run_hidden(exe: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // `CREATE_NO_WINDOW` matches `windowsHide: true` in `terminalSuggestMain.ts:157`.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

const PWSH_ALIASES_CMD: &str = r#"Get-Command -CommandType Alias | Select-Object Name, CommandType, Definition, DisplayName, ModuleName, @{Name="Version";Expression={$_.Version.ToString()}} | ConvertTo-Json"#;
const PWSH_COMMANDS_CMD: &str = r#"Get-Command -All | Select-Object Name, CommandType, Definition, ModuleName, @{Name="Version";Expression={$_.Version.ToString()}} | ConvertTo-Json"#;

/// Fetches live globals from the shell executable.
/// Matches `getBashGlobals` (`bash.ts:11-21`), `getZshGlobals` (`zsh.ts:14-24`),
/// `getFishGlobals` (`fish.ts:14-19,89-91`), and `getPwshGlobals` (`pwsh.ts:11-16`).
pub fn fetch_shell_globals(shell: SuggestShell, exe: &Path) -> Vec<ShellGlobal> {
    let interactive_flag = if cfg!(target_os = "macos") { "-icl" } else { "-ic" };
    match shell {
        SuggestShell::Bash | SuggestShell::GitBash => run_hidden(exe, &[interactive_flag, "alias"])
            .map(|out| parse_bash_aliases(&out))
            .unwrap_or_default(),
        SuggestShell::Zsh => run_hidden(exe, &[interactive_flag, "alias"])
            .map(|out| parse_zsh_aliases(&out))
            .unwrap_or_default(),
        SuggestShell::Fish => run_hidden(exe, &["-ic", "alias"])
            .map(|out| parse_fish_aliases(&out))
            .unwrap_or_default(),
        SuggestShell::PowerShell | SuggestShell::WindowsPowerShell => {
            let mut items = run_hidden(exe, &["-Command", PWSH_ALIASES_CMD])
                .map(|out| parse_pwsh_aliases(&out))
                .unwrap_or_default();
            if let Some(out) = run_hidden(exe, &["-Command", PWSH_COMMANDS_CMD]) {
                items.extend(parse_pwsh_commands(&out));
            }
            items
        }
    }
}
