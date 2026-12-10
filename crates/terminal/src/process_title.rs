//! Windows process-tree title tracking, matching Code-OSS `windowsShellHelper.ts`.

/// Code-OSS `src/vs/platform/terminal/node/windowsShellHelper.ts:21-38`.
const SHELL_EXECUTABLES: &[&str] = &[
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "bash.exe",
    "git-cmd.exe",
    "wsl.exe",
    "ubuntu.exe",
    "ubuntu1804.exe",
    "kali.exe",
    "debian.exe",
    "opensuse-42.exe",
    "sles-12.exe",
    "julia.exe",
    "nu.exe",
    "node.exe",
    "xonsh.exe",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessNode {
    pub pid: u32,
    pub name: String,
    pub children: Vec<ProcessNode>,
}

/// Code-OSS `GeneralShellType` / `WindowsShellType` subset used by `WindowsShellHelper.getShellType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellType {
    CommandPrompt,
    PowerShell,
    GitBash,
    Wsl,
    Julia,
    Node,
    NuShell,
    Xonsh,
    Python,
}

/// Matches `^python(\d(\.\d{0,2})?)?\.exe$` (Code-OSS `windowsShellHelper.ts:41`).
fn is_python_exe(lower: &str) -> bool {
    let Some(rest) = lower.strip_prefix("python").and_then(|s| s.strip_suffix(".exe")) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let bytes = rest.as_bytes();
    if !bytes[0].is_ascii_digit() {
        return false;
    }
    match &bytes[1..] {
        [] | [b'.'] => true,
        [b'.', a] => a.is_ascii_digit(),
        [b'.', a, b] => a.is_ascii_digit() && b.is_ascii_digit(),
        _ => false,
    }
}

/// Walks a process tree from the shell root to the innermost active executable.
/// Source: Code-OSS `src/vs/platform/terminal/node/windowsShellHelper.ts:107-145`.
pub fn traverse_tree(tree: &ProcessNode) -> &str {
    let lower = tree.name.to_ascii_lowercase();
    if !SHELL_EXECUTABLES.contains(&lower.as_str()) {
        return &tree.name;
    }
    if is_python_exe(&lower) || tree.children.is_empty() {
        return &tree.name;
    }
    let favourite = tree.children.iter().find(|child| {
        child
            .children
            .first()
            .is_none_or(|grand| !grand.name.eq_ignore_ascii_case("conhost.exe"))
    });
    match favourite {
        Some(child) => traverse_tree(child),
        None => &tree.name,
    }
}

/// Removes a trailing `.exe` suffix (case-insensitive) for display in the tab/header title.
pub fn strip_exe(name: &str) -> &str {
    if name.len() >= 4 && name[name.len() - 4..].eq_ignore_ascii_case(".exe") {
        &name[..name.len() - 4]
    } else {
        name
    }
}

/// Maps a process executable name to its Code-OSS shell type, or `None` for non-shell commands.
/// Source: Code-OSS `src/vs/platform/terminal/node/windowsShellHelper.ts:171-213`.
pub fn shell_type(executable: &str) -> Option<ShellType> {
    let lower = executable.to_ascii_lowercase();
    match lower.as_str() {
        "cmd.exe" => Some(ShellType::CommandPrompt),
        "powershell.exe" | "pwsh.exe" => Some(ShellType::PowerShell),
        "bash.exe" | "git-cmd.exe" => Some(ShellType::GitBash),
        "julia.exe" => Some(ShellType::Julia),
        "node.exe" => Some(ShellType::Node),
        "nu.exe" => Some(ShellType::NuShell),
        "xonsh.exe" => Some(ShellType::Xonsh),
        "wsl.exe" | "ubuntu.exe" | "ubuntu1804.exe" | "kali.exe" | "debian.exe"
        | "opensuse-42.exe" | "sles-12.exe" => Some(ShellType::Wsl),
        _ if is_python_exe(&lower) => Some(ShellType::Python),
        _ => None,
    }
}

/// Tracks shell type transitions and emits a new display title only when the shell type changes.
/// Source: Code-OSS `src/vs/platform/terminal/node/windowsShellHelper.ts:96-102`.
#[derive(Clone, Debug)]
pub struct ShellTitleTracker {
    shell_type: Option<ShellType>,
}

impl ShellTitleTracker {
    pub fn new(initial_executable: &str) -> Self {
        Self { shell_type: shell_type(initial_executable) }
    }

    pub fn shell_type(&self) -> Option<ShellType> {
        self.shell_type
    }

    pub fn update(&mut self, executable: &str) -> Option<String> {
        if executable.is_empty() {
            return None;
        }
        let next_type = shell_type(executable);
        if next_type != self.shell_type {
            self.shell_type = next_type;
            Some(strip_exe(executable).to_string())
        } else {
            None
        }
    }
}

/// Snapshots Windows processes via Toolhelp32 and returns the innermost process executable name
/// under `root_pid`, matching Code-OSS `WindowsShellHelper.getShellName`.
#[cfg(windows)]
pub fn process_title_for_pid(root_pid: u32) -> Option<String> {
    use std::collections::{HashMap, HashSet};
    use std::mem::size_of;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: `CreateToolhelp32Snapshot` with `TH32CS_SNAPPROCESS` takes no pointer arguments.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    let mut entries: Vec<(u32, u32, String)> = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    // SAFETY: `snapshot` is a valid Toolhelp32 handle and `entry.dwSize` is initialized.
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
        loop {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            entries.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
            // SAFETY: `snapshot` is valid and `entry.dwSize` remains set.
            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }
    // SAFETY: `snapshot` is owned here and closed once.
    unsafe {
        let _ = CloseHandle(snapshot);
    }

    let mut names: HashMap<u32, String> = HashMap::with_capacity(entries.len());
    let mut children_map: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, ppid, name) in entries {
        names.insert(pid, name);
        if pid != ppid {
            children_map.entry(ppid).or_default().push(pid);
        }
    }

    fn build(
        pid: u32,
        names: &HashMap<u32, String>,
        children_map: &HashMap<u32, Vec<u32>>,
        visited: &mut HashSet<u32>,
    ) -> Option<ProcessNode> {
        if !visited.insert(pid) {
            return None;
        }
        let name = names.get(&pid)?.clone();
        let children = children_map
            .get(&pid)
            .map(|pids| {
                pids.iter()
                    .filter_map(|&cpid| build(cpid, names, children_map, visited))
                    .collect()
            })
            .unwrap_or_default();
        Some(ProcessNode { pid, name, children })
    }

    let mut visited = HashSet::new();
    let tree = build(root_pid, &names, &children_map, &mut visited)?;
    Some(traverse_tree(&tree).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(pid: u32, name: &str, children: Vec<ProcessNode>) -> ProcessNode {
        ProcessNode { pid, name: name.to_string(), children }
    }

    #[test]
    fn traverse_descends_through_known_shells_and_skips_conhost() {
        let bare = node(1, "bash.exe", vec![]);
        assert_eq!(traverse_tree(&bare), "bash.exe");

        let running_less = node(1, "bash.exe", vec![node(2, "less.exe", vec![])]);
        assert_eq!(traverse_tree(&running_less), "less.exe");

        let nested = node(
            1,
            "cmd.exe",
            vec![node(2, "powershell.exe", vec![node(3, "less.exe", vec![node(4, "other.exe", vec![])])])],
        );
        assert_eq!(traverse_tree(&nested), "less.exe");

        // Skip child whose first child is conhost.exe, pick the next child instead.
        let with_conhost = node(
            1,
            "bash.exe",
            vec![
                node(2, "helper.exe", vec![node(3, "conhost.exe", vec![])]),
                node(4, "less.exe", vec![]),
            ],
        );
        assert_eq!(traverse_tree(&with_conhost), "less.exe");

        // If every child has conhost.exe as its first child, stay on the shell itself.
        let only_conhost = node(
            1,
            "cmd.exe",
            vec![node(2, "helper.exe", vec![node(3, "conhost.exe", vec![])])],
        );
        assert_eq!(traverse_tree(&only_conhost), "cmd.exe");

        // Python is recognized and does not descend into children.
        let python = node(1, "bash.exe", vec![node(2, "python3.11.exe", vec![node(3, "sub.exe", vec![])])]);
        assert_eq!(traverse_tree(&python), "python3.11.exe");
    }

    #[test]
    fn strip_exe_removes_suffix_case_insensitively() {
        assert_eq!(strip_exe("bash.exe"), "bash");
        assert_eq!(strip_exe("CMD.EXE"), "CMD");
        assert_eq!(strip_exe("less"), "less");
    }

    #[test]
    fn tracker_emits_only_on_shell_type_change() {
        let mut tracker = ShellTitleTracker::new("bash.exe");
        assert_eq!(shell_type("bash.exe"), Some(ShellType::GitBash));
        assert_eq!(shell_type("git-cmd.exe"), Some(ShellType::GitBash));
        assert_eq!(shell_type("less.exe"), None);

        // Same shell type: no emission.
        assert_eq!(tracker.update("bash.exe"), None);
        assert_eq!(tracker.update("git-cmd.exe"), None);

        // Entering a non-shell process changes type (Some(GitBash) -> None): emits "less".
        assert_eq!(tracker.update("less.exe"), Some("less".to_string()));
        // Another non-shell process (None -> None): does not emit.
        assert_eq!(tracker.update("git.exe"), None);
        // Exiting back to bash.exe (None -> Some(GitBash)): emits "bash".
        assert_eq!(tracker.update("bash.exe"), Some("bash".to_string()));

        // Switching to another known shell type (GitBash -> PowerShell): emits "pwsh".
        assert_eq!(tracker.update("pwsh.exe"), Some("pwsh".to_string()));
    }
}
