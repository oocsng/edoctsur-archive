//! Shell profile detection and user profile overrides.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub path: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, Option<String>)>,
    /// Codicon name (Code-OSS `terminalPlatformConfiguration.ts:226-248`, default `terminal`).
    pub icon: String,
}

/// Detect Windows shell profiles and merge `terminal.integrated.profiles.windows`.
pub fn windows_profiles(
    user: Option<&Value>,
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Vec<Profile> {
    let pwsh_path = detect_powershell(env, exists);
    let git_bash_path = detect_git_bash(env, exists);
    let system_root = non_empty(env("SystemRoot"))
        .or_else(|| non_empty(env("windir")))
        .unwrap_or_else(|| r"C:\Windows".to_string());

    let mut profiles = Vec::new();
    if let Some(path) = &pwsh_path {
        profiles.push(Profile {
            name: "PowerShell".to_string(),
            path: path.clone(),
            args: Vec::new(),
            env: Vec::new(),
            // Code-OSS `terminalPlatformConfiguration.ts:235`.
            icon: "terminal-powershell".to_string(),
        });
    }
    profiles.push(Profile {
        name: "Windows PowerShell".to_string(),
        path: Path::new(&system_root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
        args: Vec::new(),
        env: Vec::new(),
        // Code-OSS `terminalPlatformConfiguration.ts:235`.
        icon: "terminal-powershell".to_string(),
    });
    if let Some(path) = &git_bash_path {
        profiles.push(Profile {
            name: "Git Bash".to_string(),
            path: path.clone(),
            args: vec!["--login".to_string(), "-i".to_string()],
            env: Vec::new(),
            // Code-OSS `terminalPlatformConfiguration.ts:247`.
            icon: "terminal-git-bash".to_string(),
        });
    }
    profiles.push(Profile {
        name: "Command Prompt".to_string(),
        path: Path::new(&system_root).join(r"System32\cmd.exe"),
        args: Vec::new(),
        env: Vec::new(),
        // Code-OSS `terminalPlatformConfiguration.ts:243`.
        icon: "terminal-cmd".to_string(),
    });

    if let Some(Value::Object(map)) = user {
        for (name, val) in map {
            if val.is_null() {
                profiles.retain(|p| p.name != *name);
                continue;
            }
            let Some(obj) = val.as_object() else {
                continue;
            };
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

            let profile = Profile {
                name: name.clone(),
                path,
                args,
                env: env_vars,
                icon,
            };
            if let Some(existing) = profiles.iter_mut().find(|p| p.name == *name) {
                *existing = profile;
            } else {
                profiles.push(profile);
            }
        }
    }

    profiles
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

// shortcut: only the 7 and 7-preview install folders are checked, not every version folder Code-OSS enumerates; upgrade if a user's pwsh isn't found.
fn detect_powershell(
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    for rel in [r"PowerShell\7\pwsh.exe", r"PowerShell\7-preview\pwsh.exe"] {
        for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(X86)"] {
            if let Some(dir) = non_empty(env(var)) {
                let candidate = Path::new(&dir).join(rel);
                if exists(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }

    if let Some(local) = non_empty(env("LocalAppData")) {
        let candidate = Path::new(&local).join(r"Microsoft\WindowsApps\pwsh.exe");
        if exists(&candidate) {
            return Some(candidate);
        }
    }

    if let Some(profile) = non_empty(env("UserProfile")) {
        for rel in [
            r".dotnet\tools\pwsh.exe",
            r"scoop\apps\pwsh\current\pwsh.exe",
        ] {
            let candidate = Path::new(&profile).join(rel);
            if exists(&candidate) {
                return Some(candidate);
            }
        }
    }

    None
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

        let profiles = windows_profiles(None, &env, &exists);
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

        // Without pwsh or Git Bash, Windows PowerShell and Command Prompt are still listed.
        let none_exist = make_exists(&[]);
        let minimal = windows_profiles(None, &env, &none_exist);
        let minimal_names: Vec<&str> = minimal.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(minimal_names, vec!["Windows PowerShell", "Command Prompt"]);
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

        let profiles = windows_profiles(Some(&user), &env, &exists);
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
        let with_bash = windows_profiles(None, &env, &exists);

        assert_eq!(default_profile(&with_bash, None).unwrap().name, "Git Bash");
        assert_eq!(
            default_profile(&with_bash, Some("Command Prompt")).unwrap().name,
            "Command Prompt"
        );
        assert_eq!(
            default_profile(&with_bash, Some("No Such Profile")).unwrap().name,
            "Git Bash"
        );

        let no_bash = windows_profiles(None, &env, &make_exists(&[]));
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
        let profiles = windows_profiles(Some(&user), &env, &exists);
        let icon_of = |name: &str| profiles.iter().find(|p| p.name == name).unwrap().icon.as_str();
        assert_eq!(icon_of("PowerShell"), "terminal-powershell");
        assert_eq!(icon_of("Windows PowerShell"), "terminal-powershell");
        assert_eq!(icon_of("Git Bash"), "terminal-git-bash");
        assert_eq!(icon_of("Command Prompt"), "terminal-cmd");
        assert_eq!(icon_of("Custom"), "terminal");
        assert_eq!(icon_of("With Icon"), "terminal-bash");
    }
}
