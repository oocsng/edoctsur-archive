//! Integrated terminal instances and view in the bottom panel.
mod element;
mod skip_shell;
#[cfg(test)]
mod tests;
mod view;

pub use element::resolve_color;
use skip_shell::should_skip_shell;
pub use view::{TerminalEvent, TerminalInstance, TerminalView, Terminals};

use crate::app::Workbench;
use gpui::{Context, Focusable, Window};

impl Workbench {
    /// Shows the Terminal tab and focuses the active terminal, creating the first one.
    pub(crate) fn focus_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.layout.panel_visible = true;
        self.panel_tab = 3;
        match self.terminals.list.get(self.terminals.active) {
            Some(v) => window.focus(&v.focus_handle(cx), cx),
            None => self.new_terminal(window, cx),
        }
        cx.notify();
    }

    /// Kills a terminal; if it had the keyboard, the next one (else the editor) gets it.
    /// A user kill (Code-OSS killInstance) focuses the next one even when it didn't.
    pub(crate) fn close_terminal(&mut self, index: usize, user_kill: bool, window: &mut Window, cx: &mut Context<Self>) {
        let had_focus = self.terminals.list.get(index).is_some_and(|v| v.focus_handle(cx).is_focused(window));
        self.kill_terminal(index, cx);
        // shortcut: Code-OSS hideOnLastClosed is fixed at its default (true); add the setting when someone needs it off.
        if self.terminals.list.is_empty() && self.panel_tab == 3 {
            self.layout.panel_visible = false;
        }
        match self.terminals.list.get(self.terminals.active) {
            Some(next) if had_focus || user_kill => window.focus(&next.focus_handle(cx), cx),
            None if had_focus => self.focus_active_editor(window, cx),
            _ => {}
        }
    }

    pub(crate) fn run_terminal_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(name) = id.strip_prefix("workbench.action.terminal.") else { return false };
        let count = self.terminals.list.len();
        match name {
            "toggleTerminal" if self.focused_terminal(window, cx).is_some() => self.layout.panel_visible = false,
            "toggleTerminal" | "focus" => self.focus_terminal(window, cx),
            "new" => {
                self.layout.panel_visible = true;
                self.panel_tab = 3;
                self.new_terminal(window, cx);
            }
            "kill" => self.close_terminal(self.terminals.active, true, window, cx),
            "focusNext" | "focusPrevious" => {
                if count > 0 {
                    let step = if name == "focusNext" { 1 } else { count - 1 };
                    self.terminals.active = (self.terminals.active + step) % count;
                    self.focus_terminal(window, cx);
                }
            }
            _ => {
                return match self.terminals.list.get(self.terminals.active) {
                    Some(v) => v.clone().update(cx, |v, cx| v.run_command(name, cx)),
                    None => false,
                };
            }
        }
        true
    }
}
