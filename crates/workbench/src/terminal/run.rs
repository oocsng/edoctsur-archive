//! "Run Active File" and "Run Selected Text" (Code-OSS `terminalActions.ts:564-613`).

use super::TerminalView;
use crate::app::Workbench;
use crate::notifications::Severity;
use edoctsur_terminal::ShellType;
use edoctsur_text::Range;
use gpui::{Context, Entity, Window};

impl Workbench {
    pub(crate) fn run_selected_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.area.active_view().cloned() else { return };
        let state = &editor.read(cx).state;
        let selection = state.primary();
        let text = if selection.is_empty() {
            state.buffer.line(selection.anchor.line).trim().to_string()
        } else {
            state.buffer.text_in(Range { start: selection.start(), end: selection.end() })
        };
        if let Some(terminal) = self.terminal_for_input(window, cx) {
            terminal.update(cx, |t, cx| t.execute_text(&text, true, cx));
        }
    }

    pub(crate) fn run_active_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.area.active_view().cloned() else { return };
        let path = editor.read(cx).path.clone();
        let Some(terminal) = self.terminal_for_input(window, cx) else { return };
        let Some(path) = path else {
            self.notify(Severity::Warning, "Only files on disk can be run in the terminal", Vec::new(), window, cx);
            return;
        };
        terminal.update(cx, |t, cx| {
            let (executable, shell) = t.shell_for_paths();
            let text = prepare_path_for_shell(&path.to_string_lossy(), executable.as_deref(), t.title(), shell);
            t.execute_text(&text, false, cx);
        });
    }

    /// The active terminal, created if there is none, shown without taking focus from the editor
    /// (`terminalService.ts:578-593`).
    fn terminal_for_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<TerminalView>> {
        if self.terminals.active_view().is_none() {
            let focused = window.focused(cx);
            self.new_terminal(window, cx);
            if let Some(focused) = focused {
                window.focus(&focused, cx);
            }
        }
        let terminal = self.terminals.active_view().cloned()?;
        self.layout.panel_visible = true;
        self.panel_tab = 3;
        cx.notify();
        Some(terminal)
    }
}

impl TerminalView {
    /// Sends `text` and presses Enter (`terminalInstance.ts:1404-1426`, `sendText`).
    fn execute_text(&mut self, text: &str, bracketed: bool, cx: &mut Context<Self>) {
        let mut text = if bracketed && self.instance.screen.modes().bracketed_paste {
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text.to_string()
        };
        text = text.replace("\r\n", "\r").replace('\n', "\r");
        if !text.ends_with('\r') {
            text.push('\r');
        }
        self.write_bytes(text.as_bytes(), cx);
    }
}

/// Quotes a Windows path for the shell (Code-OSS `terminalEnvironment.ts:320-380`, `preparePathForShell`).
fn prepare_path_for_shell(path: &str, executable: Option<&str>, title: &str, shell: Option<ShellType>) -> String {
    // Control characters such as a carriage return would submit the line early.
    let path: String = path.chars().filter(|c| !c.is_control()).collect();
    let Some(executable) = executable else { return path };
    let basename = executable.rsplit(['\\', '/']).next().unwrap_or(executable);
    let basename = basename.strip_suffix(".exe").unwrap_or(basename);
    let has_space = path.contains(' ');
    if matches!(basename, "pwsh" | "powershell") || matches!(title, "pwsh" | "powershell") {
        if has_space || path.contains('\'') {
            return format!("& '{}'", path.replace('\'', "''"));
        }
        if path.contains(['(', ')']) {
            return format!("& '{path}'");
        }
    }
    let lower = executable.to_lowercase();
    match shell {
        Some(ShellType::GitBash) => escape_bash_path(&path.replace('\\', "/")),
        Some(ShellType::Wsl) => wsl_path(&path),
        None if lower.contains("wsl") || (lower.contains("bash.exe") && !lower.contains("git")) => wsl_path(&path),
        _ if has_space => format!("\"{path}\""),
        _ => path,
    }
}

/// Code-OSS `terminalEnvironment.ts:14-82` (`escapeNonWindowsPath`, bash rules).
fn escape_bash_path(path: &str) -> String {
    let path: String = path.chars().filter(|c| !"`$|&>~#!^*;<".contains(*c)).collect();
    match (path.contains('\''), path.contains('"')) {
        (true, true) => format!("$'{}'", path.replace('\'', "\\'")),
        (true, false) => format!("'{}'", path.replace('\'', "'\\''")),
        _ => format!("'{path}'"),
    }
}

// shortcut: assumes WSL's default `/mnt/<drive>` mount instead of asking `wslpath`.
fn wsl_path(path: &str) -> String {
    match path.split_once(":\\") {
        Some((drive, rest)) if drive.len() == 1 => format!("/mnt/{}/{}", drive.to_ascii_lowercase(), rest.replace('\\', "/")),
        _ => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_quoted_per_shell() {
        let quote = |path, exe, shell| prepare_path_for_shell(path, Some(exe), "", shell);
        let pwsh = r"C:\PF\PowerShell\7\pwsh.exe";
        assert_eq!(quote(r"C:\a b\it's.ps1", pwsh, Some(ShellType::PowerShell)), r"& 'C:\a b\it''s.ps1'");
        assert_eq!(quote(r"C:\a(1)\x.ps1", pwsh, Some(ShellType::PowerShell)), r"& 'C:\a(1)\x.ps1'");
        assert_eq!(quote(r"C:\a\x.ps1", pwsh, Some(ShellType::PowerShell)), r"C:\a\x.ps1");
        let bash = r"C:\PF\Git\bin\bash.exe";
        assert_eq!(quote(r"C:\a b\$x.sh", bash, Some(ShellType::GitBash)), "'C:/a b/x.sh'");
        assert_eq!(quote(r"C:\it's.sh", bash, Some(ShellType::GitBash)), r"'C:/it'\''s.sh'");
        assert_eq!(quote(r"C:\a b\x.bat", "cmd.exe", Some(ShellType::CommandPrompt)), r#""C:\a b\x.bat""#);
        assert_eq!(quote(r"D:\a\x.sh", r"C:\Windows\System32\wsl.exe", Some(ShellType::Wsl)), "/mnt/d/a/x.sh");
        assert_eq!(prepare_path_for_shell("C:\\a\r\n.sh", None, "", None), r"C:\a.sh");
    }
}
