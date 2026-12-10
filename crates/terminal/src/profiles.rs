//! Shell profile detection and user profile overrides.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub path: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, Option<String>)>,
    /// Codicon name (Code-OSS `terminalPlatformConfiguration.ts:226-248`, default `terminal`).
    pub icon: String,
    /// Found on the machine but not configured; the launch dropdown hides these (`terminalMenus.ts:826`).
    pub auto_detected: bool,
}

/// Detect Windows shell profiles and merge `terminal.integrated.profiles.windows`.
/// Code-OSS `terminalProfiles.ts:63-165` (`detectAvailableWindowsProfiles`).
pub fn windows_profiles(
    user: Option<&Value>,
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
    wsl_distros: &[String],
) -> Vec<Profile> {
    let system_root = non_empty(env("SystemRoot"))
        .or_else(|| non_empty(env("windir")))
        .unwrap_or_else(|| r"C:\Windows".to_string());
    let system32 = Path::new(&system_root).join("System32");
    let windows_powershell = system32.join(r"WindowsPowerShell\v1.0\powershell.exe");
    let pwsh_path = detect_powershell(env, exists, &windows_powershell);
    let git_bash_path = detect_git_bash(env, exists);
    let drive = non_empty(env("HOMEDRIVE")).unwrap_or_else(|| "C:".to_string());
    let cmder_root = non_empty(env("CMDER_ROOT")).unwrap_or_else(|| format!(r"{drive}\cmder"));
    let cmder_init = format!(r"{cmder_root}\vendor\bin\vscode_init.cmd");
    let cmd = system32.join("cmd.exe");

    // (name, definition, auto-detected). PowerShell, Git Bash and Command Prompt are also in the
    // default setting (`terminalPlatformConfiguration.ts:232-249`), so they count as configured.
    let mut entries: Vec<(String, Value, bool)> = [
        ("PowerShell", json!({"source": "PowerShell", "icon": "terminal-powershell"}), false),
        ("Windows PowerShell", json!({"path": windows_powershell, "icon": "terminal-powershell"}), true),
        ("Git Bash", json!({"source": "Git Bash", "icon": "terminal-git-bash"}), false),
        ("Command Prompt", json!({"path": cmd, "icon": "terminal-cmd"}), false),
        (
            "Cygwin",
            json!({"path": [format!(r"{drive}\cygwin64\bin\bash.exe"), format!(r"{drive}\cygwin\bin\bash.exe")], "args": ["--login"]}),
            true,
        ),
        (
            "bash (MSYS2)",
            json!({"path": [format!(r"{drive}\msys64\usr\bin\bash.exe")], "args": ["--login", "-i"], "env": {"CHERE_INVOKING": "1"}, "icon": "terminal-bash"}),
            true,
        ),
        ("Cmder", json!({"path": cmd, "args": ["/K", cmder_init], "requiresPath": cmder_init}), true),
    ]
    .into_iter()
    .map(|(name, def, auto)| (name.to_string(), def, auto))
    .collect();

    let user = user.and_then(Value::as_object);
    // Code-OSS `terminalProfiles.ts:380-392` (`applyConfigProfilesToMap`).
    for (name, val) in user.into_iter().flatten() {
        let pos = entries.iter().position(|e| e.0 == *name);
        let Some(obj) = val.as_object() else {
            if val.is_null() && let Some(i) = pos {
                entries.remove(i);
            }
            continue;
        };
        // A configured default merges key by key with the user's object, as VS Code settings do.
        let mut def = match pos.map(|i| &entries[i]) {
            Some((_, Value::Object(d), false)) => d.clone(),
            _ => serde_json::Map::new(),
        };
        def.extend(obj.clone());
        if !def.contains_key("icon") && let Some(icon) = pos.and_then(|i| entries[i].1.get("icon")) {
            def.insert("icon".to_string(), icon.clone());
        }
        let entry = (name.clone(), Value::Object(def), false);
        match pos {
            Some(i) => entries[i] = entry,
            None => entries.push(entry),
        }
    }

    let mut profiles = Vec::new();
    for (name, def, auto_detected) in entries {
        let Some(obj) = def.as_object() else {
            continue;
        };
        if let Some(required) = obj.get("requiresPath").and_then(Value::as_str)
            && !exists(Path::new(required))
        {
            continue;
        }
        let source = obj.get("source").and_then(Value::as_str);
        let path = resolve_user_path(obj, source, pwsh_path.as_deref(), git_bash_path.as_deref(), exists);
        let Some(path) = path else {
            continue;
        };

        let args = match obj.get("args").and_then(Value::as_array) {
            Some(arr) => arr
                .iter()
                .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                .collect(),
            None if source == Some("Git Bash") => {
                vec!["--login".to_string(), "-i".to_string()]
            }
            None => Vec::new(),
        };

        let env_vars = match obj.get("env").and_then(Value::as_object) {
            Some(env_obj) => env_obj
                .iter()
                .filter_map(|(k, v)| match v {
                    Value::String(s) => Some((k.clone(), Some(s.clone()))),
                    Value::Null => Some((k.clone(), None)),
                    _ => None,
                })
                .collect(),
            None => Vec::new(),
        };

        // Code-OSS `terminal.integrated.tabs.defaultIcon` defaults to `terminal`.
        let icon = obj
            .get("icon")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| match source {
                Some("PowerShell") => "terminal-powershell".to_string(),
                Some("Git Bash") => "terminal-git-bash".to_string(),
                _ => "terminal".to_string(),
            });

        profiles.push(Profile { name, path, args, env: env_vars, icon, auto_detected });
    }

    // Code-OSS `terminalProfiles.ts:147-162,307-348` (`getWslProfiles`).
    for distro in wsl_distros {
        let name = format!("{distro} (WSL)");
        if user.is_some_and(|u| u.contains_key(&name)) {
            continue;
        }
        let icon = if distro.contains("Ubuntu") {
            "terminal-ubuntu"
        } else if distro.contains("Debian") {
            "terminal-debian"
        } else {
            "terminal-linux"
        };
        profiles.push(Profile {
            name,
            path: system32.join("wsl.exe"),
            args: vec!["-d".to_string(), distro.clone()],
            env: Vec::new(),
            icon: icon.to_string(),
            auto_detected: false,
        });
    }

    profiles
}

/// Distro names from `wsl.exe -l -q` output (UTF-16LE). Docker Desktop's own distros are not
/// user shells (`terminalProfiles.ts:325-329`).
fn parse_wsl_list(stdout: &[u8]) -> Vec<String> {
    let units: Vec<u16> = stdout.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    String::from_utf16_lossy(&units)
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with("docker-desktop"))
        .map(ToOwned::to_owned)
        .collect()
}

static WSL_DISTROS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The distros found by the last `refresh_wsl_distros`; never blocks.
pub fn wsl_distros() -> Vec<String> {
    WSL_DISTROS.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Re-reads the WSL distro list on a background thread (`wsl.exe` can take a second).
// shortcut: no Windows build >= 19041 check (`terminalProfiles.ts:85`); add it if older builds are supported.
pub fn refresh_wsl_distros() {
    std::thread::spawn(|| {
        if let Some(distros) = query_wsl_distros() {
            *WSL_DISTROS.lock().unwrap_or_else(PoisonError::into_inner) = distros;
        }
    });
}

/// Code-OSS `terminalProfiles.ts:309-318`: UTF-16 forced, one second timeout.
fn query_wsl_distros() -> Option<Vec<String>> {
    let mut cmd = Command::new("wsl.exe");
    cmd.args(["-l", "-q"]).env("WSL_UTF8", "0").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // CREATE_NO_WINDOW
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(1);
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().ok()?;
    out.status.success().then(|| parse_wsl_list(&out.stdout))
}

/// Select the default profile: `setting` if present in `profiles`, else `"Git Bash"`, else first.
pub fn default_profile<'a>(profiles: &'a [Profile], setting: Option<&str>) -> Option<&'a Profile> {
    if let Some(name) = setting
        && let Some(found) = profiles.iter().find(|p| p.name == name)
    {
        return Some(found);
    }
    profiles
        .iter()
        .find(|p| p.name == "Git Bash")
        .or_else(|| profiles.first())
}

fn non_empty(val: Option<String>) -> Option<String> {
    val.filter(|s| !s.is_empty())
}

fn resolve_user_path(
    obj: &serde_json::Map<String, Value>,
    source: Option<&str>,
    pwsh_path: Option<&Path>,
    git_bash_path: Option<&Path>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(path_val) = obj.get("path") {
        return match path_val {
            Value::String(s) if !s.is_empty() => Some(PathBuf::from(s)),
            Value::Array(arr) => arr
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .find(|p| exists(p)),
            _ => None,
        };
    }
    match source {
        Some("Git Bash") => git_bash_path.map(Path::to_path_buf),
        Some("PowerShell") => pwsh_path.map(Path::to_path_buf),
        _ => None,
    }
}

fn detect_git_bash(
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let mut bases: Vec<PathBuf> = Vec::new();
    let mut seen = HashSet::new();

    let mut push_base = |dir: PathBuf| {
        let key = dir.to_string_lossy().to_ascii_lowercase();
        if !key.is_empty() && seen.insert(key) {
            bases.push(dir);
        }
    };

    if let Some(path_env) = non_empty(env("PATH")) {
        for entry in path_env.split(';').filter(|s| !s.is_empty()) {
            let git_exe = Path::new(entry).join("git.exe");
            if exists(&git_exe) {
                // Code-OSS: resolve(dirname(git.exe), '../..').
                if let Some(base) = git_exe.parent().and_then(Path::parent).and_then(Path::parent) {
                    push_base(base.to_path_buf());
                }
                break;
            }
        }
    }

    for var in ["ProgramW6432", "ProgramFiles", "ProgramFiles(X86)"] {
        if let Some(dir) = non_empty(env(var)) {
            push_base(PathBuf::from(dir));
        }
    }
    if let Some(local) = non_empty(env("LocalAppData")) {
        push_base(Path::new(&local).join("Program"));
    }

    for base in bases {
        for rel in [r"Git\bin\bash.exe", r"Git\usr\bin\bash.exe", r"usr\bin\bash.exe"] {
            let candidate = base.join(rel);
            if exists(&candidate) {
                return Some(candidate);
            }
        }
    }

    if let Some(profile) = non_empty(env("UserProfile")) {
        for rel in [
            r"scoop\apps\git\current\bin\bash.exe",
            r"scoop\apps\git-with-openssh\current\bin\bash.exe",
        ] {
            let candidate = Path::new(&profile).join(rel);
            if exists(&candidate) {
                return Some(candidate);
            }
        }
    }

    None
}

/// First install in Code-OSS's order (`powershell.ts:215-270`), ending at Windows PowerShell.
// shortcut: version folders 1-20 and the Store package's fixed family name are probed instead of listing the folders.
fn detect_powershell(
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
    windows_powershell: &Path,
) -> Option<PathBuf> {
    let under = |var: &str, rel: String| non_empty(env(var)).map(|dir| Path::new(&dir).join(rel)).filter(|p| exists(p));
    let versioned = |var: &str, suffix: &str| {
        (1..=20).rev().find_map(|v| under(var, format!(r"PowerShell\{v}{suffix}\pwsh.exe")))
    };
    let store = |package: &str| under("LocalAppData", format!(r"Microsoft\WindowsApps\{package}_8wekyb3d8bbwe\pwsh.exe"));

    versioned("ProgramFiles", "")
        .or_else(|| versioned("ProgramFiles(X86)", ""))
        .or_else(|| store("Microsoft.PowerShell"))
        .or_else(|| under("UserProfile", r".dotnet\tools\pwsh.exe".to_string()))
        .or_else(|| versioned("ProgramFiles", "-preview"))
        .or_else(|| store("Microsoft.PowerShellPreview"))
        .or_else(|| versioned("ProgramFiles(X86)", "-preview"))
        .or_else(|| under("UserProfile", r"scoop\apps\pwsh\current\pwsh.exe".to_string()))
        .or_else(|| exists(windows_powershell).then(|| windows_powershell.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    fn make_env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        move |k: &str| map.get(k).cloned()
    }

    fn make_exists(paths: &[&str]) -> impl Fn(&Path) -> bool {
        let set: HashSet<String> = paths
            .iter()
            .map(|p| p.to_ascii_lowercase())
            .collect();
        move |p: &Path| set.contains(&p.to_string_lossy().to_ascii_lowercase())
    }

    #[test]
    fn detects_like_code_oss() {
        let env = make_env(&[
            ("SystemRoot", r"C:\Win"),
            ("ProgramFiles", r"C:\PF"),
            ("ProgramW6432", r"C:\PF"),
            ("ProgramFiles(X86)", r"C:\PF86"),
            ("LocalAppData", r"C:\Local"),
            ("UserProfile", r"C:\Users\Test"),
            ("PATH", r"C:\Win\System32;D:\Tools\Git\cmd"),
        ]);
        let exists = make_exists(&[
            r"C:\PF\PowerShell\7\pwsh.exe",
            r"D:\Tools\Git\cmd\git.exe",
            r"D:\Tools\Git\bin\bash.exe",
            r"C:\PF\Git\bin\bash.exe",
        ]);

        let profiles = windows_profiles(None, &env, &exists, &[]);
        let names: Vec<&str> = profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["PowerShell", "Windows PowerShell", "Git Bash", "Command Prompt"]
        );
        assert_eq!(profiles[0].path, PathBuf::from(r"C:\PF\PowerShell\7\pwsh.exe"));
        assert_eq!(
            profiles[1].path,
            PathBuf::from(r"C:\Win\System32\WindowsPowerShell\v1.0\powershell.exe")
        );
        assert_eq!(profiles[2].path, PathBuf::from(r"D:\Tools\Git\bin\bash.exe"));
        assert_eq!(profiles[2].args, vec!["--login", "-i"]);
        assert_eq!(profiles[3].path, PathBuf::from(r"C:\Win\System32\cmd.exe"));

        // Without pwsh or Git Bash, "PowerShell" falls back to Windows PowerShell.
        let only_ps5 = make_exists(&[r"C:\Win\System32\WindowsPowerShell\v1.0\powershell.exe"]);
        let minimal = windows_profiles(None, &env, &only_ps5, &[]);
        let minimal_names: Vec<&str> = minimal.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(minimal_names, vec!["PowerShell", "Windows PowerShell", "Command Prompt"]);
        assert_eq!(minimal[0].path, minimal[1].path);
    }

    /// What the dropdown lists (`terminalMenus.ts:826`).
    fn listed(profiles: &[Profile]) -> Vec<&str> {
        profiles.iter().filter(|p| !p.auto_detected).map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn pwsh_hides_windows_powershell_and_wsl_distros_are_listed() {
        let env = make_env(&[("SystemRoot", r"C:\Win"), ("ProgramFiles", r"C:\PF"), ("HOMEDRIVE", "C:")]);
        let exists = make_exists(&[
            r"C:\PF\PowerShell\6\pwsh.exe",
            r"C:\PF\PowerShell\7\pwsh.exe",
            r"C:\PF\PowerShell\8-preview\pwsh.exe",
            r"C:\PF\Git\bin\bash.exe",
            r"C:\msys64\usr\bin\bash.exe",
        ]);
        let wsl_output: Vec<u8> = "Ubuntu\r\ndocker-desktop\r\ndocker-desktop-data\r\nDebian\r\n\r\nArch\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let distros = parse_wsl_list(&wsl_output);
        assert_eq!(distros, ["Ubuntu", "Debian", "Arch"]);

        let profiles = windows_profiles(None, &env, &exists, &distros);
        assert_eq!(listed(&profiles), ["PowerShell", "Git Bash", "Command Prompt", "Ubuntu (WSL)", "Debian (WSL)", "Arch (WSL)"]);
        assert_eq!(profiles[0].path, PathBuf::from(r"C:\PF\PowerShell\7\pwsh.exe"), "highest stable version wins");
        assert!(profiles.iter().any(|p| p.name == "Windows PowerShell" && p.auto_detected));
        assert!(profiles.iter().any(|p| p.name == "bash (MSYS2)" && p.auto_detected));
        let ubuntu = profiles.iter().find(|p| p.name == "Ubuntu (WSL)").unwrap();
        assert_eq!(ubuntu.path, PathBuf::from(r"C:\Win\System32\wsl.exe"));
        assert_eq!(ubuntu.args, ["-d", "Ubuntu"]);
        assert_eq!(ubuntu.icon, "terminal-ubuntu");

        // A configured name is no longer auto-detected; a null one is gone, WSL distros included.
        let user = serde_json::json!({
            "Windows PowerShell": { "source": "PowerShell" },
            "Command Prompt": { "args": ["/k"] },
            "Debian (WSL)": null,
        });
        let configured = windows_profiles(Some(&user), &env, &exists, &distros);
        assert_eq!(listed(&configured), ["PowerShell", "Windows PowerShell", "Git Bash", "Command Prompt", "Ubuntu (WSL)", "Arch (WSL)"]);
        let cmd = configured.iter().find(|p| p.name == "Command Prompt").unwrap();
        assert_eq!(cmd.args, ["/k"]);
        assert_eq!(cmd.path, PathBuf::from(r"C:\Win\System32\cmd.exe"));
    }

    #[test]
    fn user_profile_overrides() {
        let env = make_env(&[
            ("SystemRoot", r"C:\Win"),
            ("ProgramFiles", r"C:\PF"),
        ]);
        let exists = make_exists(&[
            r"C:\PF\Git\bin\bash.exe",
            r"C:\PF\PowerShell\7\pwsh.exe",
            r"C:\y\alt.exe",
        ]);
        let user = serde_json::json!({
            "Git Bash": null,
            "My Sh": {
                "path": r"C:\x\sh.exe",
                "args": ["-l"],
                "env": { "FOO": "bar", "OLD": null }
            },
            "Multi": {
                "path": [r"C:\missing\a.exe", r"C:\y\alt.exe"]
            },
            "From Source": {
                "source": "PowerShell"
            },
            "Skipped": {
                "path": [r"C:\nope\a.exe"]
            }
        });

        let profiles = windows_profiles(Some(&user), &env, &exists, &[]);
        assert!(profiles.iter().all(|p| p.name != "Git Bash"));
        assert!(profiles.iter().all(|p| p.name != "Skipped"));

        let my_sh = profiles.iter().find(|p| p.name == "My Sh").unwrap();
        assert_eq!(my_sh.path, PathBuf::from(r"C:\x\sh.exe"));
        assert_eq!(my_sh.args, vec!["-l"]);
        assert!(my_sh.env.contains(&("FOO".to_string(), Some("bar".to_string()))));
        assert!(my_sh.env.contains(&("OLD".to_string(), None)));

        let multi = profiles.iter().find(|p| p.name == "Multi").unwrap();
        assert_eq!(multi.path, PathBuf::from(r"C:\y\alt.exe"));

        let from_src = profiles.iter().find(|p| p.name == "From Source").unwrap();
        assert_eq!(from_src.path, PathBuf::from(r"C:\PF\PowerShell\7\pwsh.exe"));
    }

    #[test]
    fn default_is_git_bash_then_first() {
        let env = make_env(&[
            ("SystemRoot", r"C:\Win"),
            ("ProgramFiles", r"C:\PF"),
        ]);
        let exists = make_exists(&[r"C:\PF\Git\bin\bash.exe"]);
        let with_bash = windows_profiles(None, &env, &exists, &[]);

        assert_eq!(default_profile(&with_bash, None).unwrap().name, "Git Bash");
        assert_eq!(
            default_profile(&with_bash, Some("Command Prompt")).unwrap().name,
            "Command Prompt"
        );
        assert_eq!(
            default_profile(&with_bash, Some("No Such Profile")).unwrap().name,
            "Git Bash"
        );

        let no_bash = windows_profiles(None, &env, &make_exists(&[]), &[]);
        assert_eq!(
            default_profile(&no_bash, None).unwrap().name,
            "Windows PowerShell"
        );
        assert_eq!(
            default_profile(&no_bash, Some("Unknown")).unwrap().name,
            "Windows PowerShell"
        );
        assert!(default_profile(&[], None).is_none());
    }

    #[test]
    fn profile_icons_match_code_oss() {
        let env = make_env(&[("SystemRoot", r"C:\Win"), ("ProgramFiles", r"C:\PF")]);
        let exists = make_exists(&[r"C:\PF\PowerShell\7\pwsh.exe", r"C:\PF\Git\bin\bash.exe"]);
        let user = serde_json::json!({
            "Custom": { "path": r"C:\x\sh.exe" },
            "With Icon": { "path": r"C:\x\sh.exe", "icon": "terminal-bash" }
        });
        let profiles = windows_profiles(Some(&user), &env, &exists, &[]);
        let icon_of = |name: &str| profiles.iter().find(|p| p.name == name).unwrap().icon.as_str();
        assert_eq!(icon_of("PowerShell"), "terminal-powershell");
        assert_eq!(icon_of("Windows PowerShell"), "terminal-powershell");
        assert_eq!(icon_of("Git Bash"), "terminal-git-bash");
        assert_eq!(icon_of("Command Prompt"), "terminal-cmd");
        assert_eq!(icon_of("Custom"), "terminal");
        assert_eq!(icon_of("With Icon"), "terminal-bash");
    }
}
