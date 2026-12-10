//! Shell integration (Git Bash injection, OSC 633 / 7 / 9;9, command detection, prompt input model).
//! Behaviour and constants match Code-OSS `terminalEnvironment.ts`, `shellIntegrationAddon.ts`,
//! `commandDetectionCapability.ts`, and `promptInputModel.ts`.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::profiles::Profile;

/// Opaque handle to a line marker tracked by `Screen` across scroll, trim, and reflow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MarkerId(pub(crate) u64);

/// Result of injecting shell integration into a shell profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InjectionResult {
    pub profile: Profile,
    pub nonce: String,
}

/// Code-OSS `terminalEnvironment.ts:339-340,362-368`.
fn is_bash_login_args(args: &[String]) -> bool {
    let filtered: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| !a.eq_ignore_ascii_case("-i") && !a.eq_ignore_ascii_case("--interactive"))
        .collect();
    filtered.len() == 1
        && (filtered[0].eq_ignore_ascii_case("--login") || filtered[0].eq_ignore_ascii_case("-l"))
}

/// Code-OSS `terminalEnvironment.ts:338,341,343-360`.
fn is_pwsh_implied_arg(arg: &str) -> bool {
    arg.eq_ignore_ascii_case("-nol") || arg.eq_ignore_ascii_case("-nologo")
}

fn is_pwsh_login_arg(arg: &str) -> bool {
    arg.eq_ignore_ascii_case("-login") || arg.eq_ignore_ascii_case("-l")
}

fn are_pwsh_implied_args(args: &[String]) -> bool {
    args.is_empty() || (args.len() == 1 && is_pwsh_implied_arg(&args[0]))
}

fn are_pwsh_login_args(args: &[String]) -> bool {
    (args.len() == 1 && is_pwsh_login_arg(&args[0]))
        || (args.len() == 2
            && ((is_pwsh_login_arg(&args[0]) && is_pwsh_implied_arg(&args[1]))
                || (is_pwsh_implied_arg(&args[0]) && is_pwsh_login_arg(&args[1]))))
}

/// Injects Code-OSS shell integration for Git Bash (`bash.exe`) and PowerShell
/// (`pwsh.exe` / `powershell.exe`) when enabled and args are supported.
/// Source: Code-OSS `src/vs/platform/terminal/node/terminalEnvironment.ts:57-142,329-368`.
pub fn inject_shell_integration(
    profile: &Profile,
    scripts_dir: &Path,
    enabled: bool,
) -> Option<InjectionResult> {
    if !enabled {
        return None;
    }
    let exe = profile
        .path
        .file_name()?
        .to_string_lossy()
        .to_ascii_lowercase();

    if exe == "pwsh.exe" || exe == "powershell.exe" {
        let login = if are_pwsh_implied_args(&profile.args) {
            false
        } else if are_pwsh_login_args(&profile.args) {
            true
        } else {
            return None;
        };

        let nonce = generate_nonce();
        let script_root = scripts_dir.to_string_lossy().replace('/', "\\");
        let cmd = format!("try {{ . \"{script_root}\\shellIntegration.ps1\" }} catch {{}}");

        let mut injected = profile.clone();
        // Code-OSS `terminalEnvironment.ts:329-330`.
        injected.args = if login {
            vec!["-l".to_string(), "-noexit".to_string(), "-command".to_string(), cmd]
        } else {
            vec!["-noexit".to_string(), "-command".to_string(), cmd]
        };
        injected.env.push(("VSCODE_INJECTION".to_string(), Some("1".to_string())));
        injected.env.push(("VSCODE_NONCE".to_string(), Some(nonce.clone())));
        injected.env.push(("VSCODE_STABLE".to_string(), Some("1".to_string())));
        injected.env.push(("VSCODE_A11Y_MODE".to_string(), Some("0".to_string())));
        return Some(InjectionResult { profile: injected, nonce });
    }

    if exe != "bash.exe" {
        return None;
    }
    let login = if profile.args.is_empty() {
        false
    } else if is_bash_login_args(&profile.args) {
        true
    } else {
        return None;
    };

    let nonce = generate_nonce();
    let script = scripts_dir
        .join("shellIntegration-bash.sh")
        .to_string_lossy()
        .replace('\\', "/");

    let mut injected = profile.clone();
    // Code-OSS `terminalEnvironment.ts:335`: `['--init-file', '{0}/shellIntegration-bash.sh']`.
    injected.args = vec!["--init-file".to_string(), script];
    injected.env.push(("VSCODE_INJECTION".to_string(), Some("1".to_string())));
    injected.env.push(("VSCODE_NONCE".to_string(), Some(nonce.clone())));
    injected.env.push(("VSCODE_STABLE".to_string(), Some("1".to_string())));
    if login {
        injected.env.push(("VSCODE_SHELL_LOGIN".to_string(), Some("1".to_string())));
    }
    Some(InjectionResult { profile: injected, nonce })
}

/// Generates a random hex nonce for `VSCODE_NONCE` (no external crate needed).
pub fn generate_nonce() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let pid = u128::from(std::process::id());
    let a = nanos ^ (pid << 64) ^ (u128::from(n).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let b = a.wrapping_mul(0x517c_c1b7_2722_0a95).rotate_left(37) ^ u128::from(n);
    format!("{:016x}{:016x}", a as u64, b as u64)
}

/// Deserializes OSC 633 escaped values (`\\` -> `\`, `\xAB` -> byte char).
/// Source: Code-OSS `src/vs/platform/terminal/common/xterm/shellIntegrationAddon.ts:800-820`.
pub fn deserialize_osc_message(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'\\' => {
                    out.push('\\');
                    i += 2;
                    continue;
                }
                b'x' if i + 3 < bytes.len() => {
                    if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 2]), hex_val(bytes[i + 3])) {
                        out.push(char::from((hi << 4) | lo));
                        i += 4;
                        continue;
                    }
                }
                _ => {}
            }
        }
        let ch = raw[i..].chars().next().expect("valid utf8");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut raw = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            raw.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        raw.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&raw).into_owned()
}

/// Parses OSC 7 `file://host/path` into a filesystem path.
/// Source: Code-OSS `src/vs/platform/terminal/common/xterm/shellIntegrationAddon.ts:680-725`.
pub fn parse_osc7_cwd(data: &str) -> Option<String> {
    let rest = data.strip_prefix("file://")?;
    let slash = rest.find('/')?;
    let decoded = percent_decode(&rest[slash..]);
    if decoded.is_empty() {
        return None;
    }
    let b = decoded.as_bytes();
    // `/C:/path` -> `C:/path`
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        return Some(decoded[1..].to_string());
    }
    // MSYS2 `/c/path` -> `c:/path`
    if b.len() >= 2
        && b[0] == b'/'
        && b[1].is_ascii_alphabetic()
        && (b.len() == 2 || b[2] == b'/')
    {
        let drive = decoded.as_bytes()[1] as char;
        return Some(format!("{drive}:{}", &decoded[2..]));
    }
    Some(decoded)
}

/// Parses OSC 9;9 `<cwd>` (ConEmu / Windows Terminal CWD sequence).
/// Source: Code-OSS `src/vs/platform/terminal/common/xterm/shellIntegrationAddon.ts:360-380`.
pub fn parse_osc9_9_cwd(data: &str) -> Option<String> {
    let trimmed = data.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// State of the prompt input model (`promptInputModel.ts:15-19`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PromptInputState {
    #[default]
    Unknown,
    Input,
    Execute,
}

/// Tracks the user's current command line between OSC 633;B and C (`promptInputModel.ts`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PromptInputModel {
    pub value: String,
    pub cursor_index: usize,
    pub prefix: String,
    pub suffix: String,
    pub state: PromptInputState,
}

/// A completed command recorded by shell integration (`commandDetectionCapability.ts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalCommand {
    pub prompt_start_marker: Option<MarkerId>,
    pub command_start_marker: Option<MarkerId>,
    pub command_start_x: u16,
    pub executed_marker: Option<MarkerId>,
    pub executed_x: u16,
    pub end_marker: Option<MarkerId>,
    pub exit_code: Option<i32>,
    pub command_line: String,
    pub is_trusted: bool,
    pub cwd: Option<String>,
    /// Start timestamp in Unix milliseconds.
    pub timestamp: u64,
    /// Execution duration in milliseconds.
    pub duration_ms: Option<u64>,
}

/// The in-progress command between OSC 633;A and D (`commandDetectionCapability.ts`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CurrentCommand {
    pub prompt_start_marker: Option<MarkerId>,
    pub command_start_marker: Option<MarkerId>,
    pub command_start_x: u16,
    pub executed_marker: Option<MarkerId>,
    pub executed_x: u16,
    pub command_line: String,
    pub is_trusted: bool,
    pub is_executed: bool,
    pub timestamp: u64,
    pub has_continuation: bool,
}

/// Reference to either a finished command or the currently executing partial command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandRef<'a> {
    Finished(usize, &'a TerminalCommand),
    Current(&'a CurrentCommand),
}

/// Command detection state attached to a `Screen` (`commandDetectionCapability.ts`).
#[derive(Clone, Debug, Default)]
pub struct CommandDetection {
    pub commands: Vec<TerminalCommand>,
    pub current: CurrentCommand,
    pub cwd: Option<String>,
    pub recent_cwds: Vec<String>,
    pub is_windows_pty: bool,
    pub has_rich_command_detection: bool,
    pub nonce: Option<String>,
    pub prompt_input: PromptInputModel,
    pub seen_shell_integration: bool,
    /// Set on OSC 633;B when `is_windows_pty` is true; cleared on C or when recheck settles.
    pub needs_windows_start_recheck: bool,
}

impl CommandDetection {
    pub(crate) fn record_cwd(&mut self, cwd: String) {
        if cwd.is_empty() {
            return;
        }
        self.cwd = Some(cwd.clone());
        self.recent_cwds.retain(|c| c != &cwd);
        self.recent_cwds.push(cwd);
    }

    pub(crate) fn clear_commands(&mut self) {
        self.commands.clear();
        self.current = CurrentCommand::default();
        self.prompt_input = PromptInputModel::default();
        self.needs_windows_start_recheck = false;
    }
}

pub(crate) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn make_profile(name: &str, path: &str, args: &[&str]) -> Profile {
        Profile {
            name: name.to_string(),
            path: PathBuf::from(path),
            args: args.iter().map(|s| (*s).to_string()).collect(),
            env: Vec::new(),
            icon: "terminal".to_string(),
            auto_detected: false,
        }
    }

    fn env_get<'a>(p: &'a Profile, key: &str) -> Option<&'a str> {
        p.env
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .and_then(|(_, v)| v.as_deref())
    }

    #[test]
    fn injection_git_bash_login_and_non_login() {
        let scripts = Path::new(r"C:\app\resources\terminal");
        let git_bash = make_profile("Git Bash", r"C:\Program Files\Git\bin\bash.exe", &["--login", "-i"]);
        let res = inject_shell_integration(&git_bash, scripts, true).expect("should inject Git Bash");
        assert_eq!(res.profile.args.len(), 2);
        assert_eq!(res.profile.args[0], "--init-file");
        assert!(res.profile.args[1].ends_with("shellIntegration-bash.sh"));
        assert_eq!(env_get(&res.profile, "VSCODE_INJECTION"), Some("1"));
        assert_eq!(env_get(&res.profile, "VSCODE_STABLE"), Some("1"));
        assert_eq!(env_get(&res.profile, "VSCODE_SHELL_LOGIN"), Some("1"));
        assert_eq!(env_get(&res.profile, "VSCODE_NONCE"), Some(res.nonce.as_str()));
        assert!(!res.nonce.is_empty());

        // Non-login (empty args): no VSCODE_SHELL_LOGIN.
        let bare_bash = make_profile("Git Bash", r"C:\Git\bin\BASH.EXE", &[]);
        let res2 = inject_shell_integration(&bare_bash, scripts, true).expect("should inject empty-args bash");
        assert_eq!(res2.profile.args[0], "--init-file");
        assert_eq!(env_get(&res2.profile, "VSCODE_SHELL_LOGIN"), None);

        // -l with --interactive also counts as login.
        let short_login = make_profile("Git Bash", r"C:\Git\bin\bash.exe", &["-l", "--interactive"]);
        let res3 = inject_shell_integration(&short_login, scripts, true).expect("should inject -l --interactive");
        assert_eq!(env_get(&res3.profile, "VSCODE_SHELL_LOGIN"), Some("1"));
    }

    #[test]
    fn injection_pwsh_and_windows_powershell() {
        let scripts = Path::new(r"C:\app\resources\terminal");
        let pwsh = make_profile("PowerShell", r"C:\Program Files\PowerShell\7\pwsh.exe", &[]);
        let res = inject_shell_integration(&pwsh, scripts, true).expect("should inject pwsh");
        assert_eq!(res.profile.args.len(), 3);
        assert_eq!(res.profile.args[0], "-noexit");
        assert_eq!(res.profile.args[1], "-command");
        assert!(res.profile.args[2].contains(r"C:\app\resources\terminal\shellIntegration.ps1"));
        assert_eq!(env_get(&res.profile, "VSCODE_INJECTION"), Some("1"));
        assert_eq!(env_get(&res.profile, "VSCODE_STABLE"), Some("1"));
        assert_eq!(env_get(&res.profile, "VSCODE_A11Y_MODE"), Some("0"));
        assert_eq!(env_get(&res.profile, "VSCODE_NONCE"), Some(res.nonce.as_str()));

        let win_ps = make_profile(
            "Windows PowerShell",
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            &["-NoLogo"],
        );
        let res2 = inject_shell_integration(&win_ps, scripts, true).expect("should inject -NoLogo powershell");
        assert_eq!(res2.profile.args[0], "-noexit");

        let login_pwsh = make_profile("PowerShell", r"C:\pwsh\pwsh.exe", &["-l", "-nol"]);
        let res3 = inject_shell_integration(&login_pwsh, scripts, true).expect("should inject login pwsh");
        assert_eq!(res3.profile.args[0], "-l");
        assert_eq!(res3.profile.args[1], "-noexit");

        let custom_pwsh = make_profile("PowerShell", r"C:\pwsh\pwsh.exe", &["-File", "a.ps1"]);
        assert!(inject_shell_integration(&custom_pwsh, scripts, true).is_none());
    }

    #[test]
    fn injection_skipped_for_cmd_custom_args_or_disabled() {
        let scripts = Path::new(r"C:\app\resources\terminal");
        let cmd = make_profile("Command Prompt", r"C:\Windows\System32\cmd.exe", &[]);
        assert!(inject_shell_integration(&cmd, scripts, true).is_none());

        let custom_bash = make_profile("Git Bash", r"C:\Git\bin\bash.exe", &["-c", "echo hi"]);
        assert!(inject_shell_integration(&custom_bash, scripts, true).is_none());

        let git_bash = make_profile("Git Bash", r"C:\Git\bin\bash.exe", &["--login", "-i"]);
        assert!(inject_shell_integration(&git_bash, scripts, false).is_none());
    }

    #[test]
    fn osc_deserialize_and_cwd_parsers() {
        assert_eq!(deserialize_osc_message(r"echo\x20hello\x3bworld\\end"), "echo hello;world\\end");
        assert_eq!(deserialize_osc_message(r"a\x0ab"), "a\nb");
        assert_eq!(parse_osc7_cwd("file://DESKTOP/c/Users/dev"), Some("c:/Users/dev".to_string()));
        assert_eq!(parse_osc7_cwd("file://DESKTOP/C:/Users/dev%20space"), Some("C:/Users/dev space".to_string()));
        assert_eq!(parse_osc9_9_cwd(r"C:\Users\dev"), Some(r"C:\Users\dev".to_string()));
    }
}
