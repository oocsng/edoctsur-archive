//! Integrated terminal instances and view in the bottom panel.
mod element;
mod skip_shell;
#[cfg(test)]
mod tests;
mod view;

pub use element::resolve_color;
use skip_shell::should_skip_shell;
pub use view::{
    RESIZE_PANE_CELL_COUNT, SPLIT_PANE_MIN_SIZE, TERMINAL_TABS_ACTIONBAR_MIN_WIDTH,
    TERMINAL_TABS_DEFAULT_WIDTH, TERMINAL_TABS_MAX_WIDTH, TERMINAL_TABS_MIDPOINT_WIDTH,
    TERMINAL_TABS_MIN_WIDE_WIDTH, TERMINAL_TABS_NARROW_WIDTH, TERMINAL_TABS_TAB_HEIGHT,
    TerminalEvent, TerminalGroup, TerminalInstance, TerminalView, Terminals,
};

use crate::app::Workbench;
use gpui::{Context, Focusable, Window};

impl Workbench {
    /// Shows the Terminal tab and focuses the active terminal, creating the first one.
    pub(crate) fn focus_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.layout.panel_visible = true;
        self.panel_tab = 3;
        match self.terminals.active_view() {
            Some(v) => window.focus(&v.focus_handle(cx), cx),
            None => self.new_terminal(window, cx),
        }
        cx.notify();
    }

    /// Kills a terminal pane; if it had the keyboard, the next one (else the editor) gets it.
    /// A user kill (Code-OSS killInstance) focuses the next one even when it didn't.
    pub(crate) fn close_terminal_pane(
        &mut self,
        group_idx: usize,
        pane_idx: usize,
        user_kill: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_focus = self
            .terminals
            .groups
            .get(group_idx)
            .and_then(|g| g.panes.get(pane_idx))
            .is_some_and(|v| v.focus_handle(cx).is_focused(window));
        self.kill_terminal_pane(group_idx, pane_idx, cx);
        // shortcut: Code-OSS hideOnLastClosed is fixed at its default (true); add the setting when someone needs it off.
        if self.terminals.is_empty() && self.panel_tab == 3 {
            self.layout.panel_visible = false;
        }
        match self.terminals.active_view() {
            Some(next) if had_focus || user_kill => window.focus(&next.focus_handle(cx), cx),
            None if had_focus => self.focus_active_editor(window, cx),
            _ => {}
        }
    }

    pub(crate) fn run_terminal_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(name) = id.strip_prefix("workbench.action.terminal.") else { return false };
        match name {
            "toggleTerminal" if self.focused_terminal(window, cx).is_some() => self.layout.panel_visible = false,
            "toggleTerminal" | "focus" => self.focus_terminal(window, cx),
            "new" => {
                self.layout.panel_visible = true;
                self.panel_tab = 3;
                self.new_terminal(window, cx);
            }
            "split" => {
                self.layout.panel_visible = true;
                self.panel_tab = 3;
                self.split_terminal_with_profile(None, None, window, cx);
            }
            "kill" => {
                let gi = self.terminals.active_group;
                if let Some(pi) = self.terminals.groups.get(gi).map(|g| g.active_pane) {
                    self.close_terminal_pane(gi, pi, true, window, cx);
                }
            }
            "focusNext" | "focusPrevious" => {
                let count = self.terminals.group_count();
                if count > 1 {
                    let step = if name == "focusNext" { 1 } else { count - 1 };
                    self.terminals.active_group = (self.terminals.active_group + step) % count;
                    self.focus_terminal(window, cx);
                }
            }
            "focusNextPane" | "focusPreviousPane" => {
                if let Some(group) = self.terminals.active_group_mut()
                    && group.panes.len() > 1
                {
                    let n = group.panes.len();
                    let step = if name == "focusNextPane" { 1 } else { n - 1 };
                    group.active_pane = (group.active_pane + step) % n;
                    self.focus_terminal(window, cx);
                }
            }
            "resizePaneLeft" | "resizePaneRight" => {
                let left = name == "resizePaneLeft";
                let total_w = self.terminals.pane_area_width;
                if let Some(view) = self.terminals.active_view() {
                    let cell_w = view.read(cx).cell_w.max(1.0);
                    let amount = cell_w * RESIZE_PANE_CELL_COUNT;
                    if let Some(group) = self.terminals.active_group_mut() {
                        let idx = group.active_pane;
                        TerminalGroup::resize_pane_px(&mut group.sizes, idx, total_w, amount, left);
                        cx.notify();
                    }
                }
            }
            "selectDefaultShell" => {
                self.open_select_default_profile(window, cx);
            }
            _ => {
                return match self.terminals.active_view() {
                    Some(v) => v.clone().update(cx, |v, cx| v.run_command(name, cx)),
                    None => false,
                };
            }
        }
        true
    }
}
