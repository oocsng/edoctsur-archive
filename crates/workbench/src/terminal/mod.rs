//! Integrated terminal instances and view in the bottom panel.
mod element;
mod run;
pub(crate) mod find;
pub(crate) mod shell_ui;
mod skip_shell;
pub(crate) mod suggest;
#[cfg(test)]
mod tests;
mod view;
pub mod voice;

pub use element::resolve_color;
pub use find::{TerminalFindState, TerminalMatch};
use skip_shell::should_skip_shell;
pub use view::{
    RESIZE_PANE_CELL_COUNT, SPLIT_PANE_MIN_SIZE, TERMINAL_TABS_ACTIONBAR_MIN_WIDTH,
    TERMINAL_TABS_DEFAULT_WIDTH, TERMINAL_TABS_MAX_WIDTH, TERMINAL_TABS_MIDPOINT_WIDTH,
    TERMINAL_TABS_MIN_WIDE_WIDTH, TERMINAL_TABS_NARROW_WIDTH, TERMINAL_TABS_TAB_HEIGHT,
    TaskTerminalLaunch, TerminalEvent, TerminalGroup, TerminalInstance, TerminalView, Terminals,
    format_task_message,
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
        match id {
            // Code-OSS `terminalActions.ts:315-354`.
            // shortcut: edoctsur has a single editor group, so createTerminalEditorSide opens in the active group.
            "workbench.action.createTerminalEditor" | "workbench.action.createTerminalEditorSide" => {
                self.create_terminal_editor(window, cx);
                return true;
            }
            _ => {}
        }
        let Some(name) = id.strip_prefix("workbench.action.terminal.") else { return false };
        match name {
            "toggleTerminal" if self.focused_panel_terminal(window, cx).is_some() => self.layout.panel_visible = false,
            "toggleTerminal" | "focus" => self.focus_terminal(window, cx),
            "new" => {
                // Code-OSS `terminalActions.ts:302`, `terminalConfigurationService.ts:30-35`.
                if self.auxiliary || self.terminal_settings(cx).default_location == crate::settings::TerminalLocation::Editor {
                    self.create_terminal_editor(window, cx);
                } else {
                    self.layout.panel_visible = true;
                    self.panel_tab = 3;
                    self.new_terminal(window, cx);
                }
            }
            "newInNewWindow" => {
                // Code-OSS `terminalActions.ts:356-374`.
                self.open_new_terminal_window(window, cx);
            }
            "moveToEditor" => {
                // Code-OSS `terminalActions.ts:376-383`, `terminalService.ts:800-811`.
                let gi = self.terminals.active_group;
                if let Some(pi) = self.terminals.groups.get(gi).map(|g| g.active_pane) {
                    self.move_terminal_to_editor(gi, pi, window, cx);
                }
            }
            "moveToTerminalPanel" => {
                // Code-OSS `terminalActions.ts:393-403`, `terminalService.ts:817-855`.
                if let Some((tab_id, _)) = self.area.active_terminal() {
                    self.move_terminal_tab_to_panel(tab_id, window, cx);
                }
            }
            "split" => {
                self.layout.panel_visible = true;
                self.panel_tab = 3;
                self.split_terminal_with_profile(None, None, window, cx);
            }
            "kill" => {
                if let Some((tab_id, v)) = self.area.active_terminal()
                    && (v.focus_handle(cx).is_focused(window) || self.terminals.is_empty())
                {
                    self.close_tab(tab_id, window, cx);
                } else {
                    let gi = self.terminals.active_group;
                    if let Some(pi) = self.terminals.groups.get(gi).map(|g| g.active_pane) {
                        self.close_terminal_pane(gi, pi, true, window, cx);
                    }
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
            "goToRecentDirectory" => {
                self.open_go_to_recent_directory(window, cx);
            }
            "runActiveFile" => self.run_active_file(window, cx),
            "runSelectedText" => self.run_selected_text(window, cx),
            "runRecentCommand" => {
                self.open_run_recent_command(window, cx);
            }
            "focusFind" => {
                if let Some(v) = self.active_terminal(window, cx).cloned() {
                    v.update(cx, |v, cx| v.find_reveal(window, cx));
                }
            }
            "hideFind" => {
                if let Some(v) = self.active_terminal(window, cx).cloned() {
                    v.update(cx, |v, cx| {
                        v.find_hide(window, cx);
                    });
                }
            }
            "findNext" => {
                if let Some(v) = self.active_terminal(window, cx).cloned() {
                    v.update(cx, |v, cx| v.find_next(window, cx));
                }
            }
            "findPrevious" => {
                if let Some(v) = self.active_terminal(window, cx).cloned() {
                    v.update(cx, |v, cx| v.find_previous(window, cx));
                }
            }
            "toggleFindCaseSensitive" => {
                if let Some(v) = self.active_terminal(window, cx).cloned() {
                    v.update(cx, |v, cx| {
                        v.find_toggle_case(cx);
                    });
                }
            }
            "toggleFindWholeWord" => {
                if let Some(v) = self.active_terminal(window, cx).cloned() {
                    v.update(cx, |v, cx| {
                        v.find_toggle_whole_word(cx);
                    });
                }
            }
            "toggleFindRegex" => {
                if let Some(v) = self.active_terminal(window, cx).cloned() {
                    v.update(cx, |v, cx| {
                        v.find_toggle_regex(cx);
                    });
                }
            }
            "startVoice" => self.start_terminal_voice(window, cx),
            "stopVoice" => self.stop_terminal_voice(true, cx),
            _ => {
                return match self.active_terminal(window, cx) {
                    Some(v) => v.clone().update(cx, |v, cx| v.run_command(name, cx)),
                    None => false,
                };
            }
        }
        true
    }

    pub(crate) fn open_go_to_recent_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dirs: Vec<String> = self
            .active_terminal(window, cx)
            .map(|v| {
                let screen = &v.read(cx).instance.screen;
                screen.command_detection().recent_cwds.iter().rev().cloned().collect()
            })
            .unwrap_or_default();
        let items: Vec<crate::quick_input::QuickItem> = dirs
            .into_iter()
            .map(|dir| {
                let quoted = dir.replace('"', "\\\"");
                crate::quick_input::QuickItem {
                    label: dir,
                    label_hits: Vec::new(),
                    description: None,
                    description_hits: Vec::new(),
                    keybinding: None,
                    icon: Some("folder".into()),
                    action: crate::quick_input::QuickAction::TerminalSendText(format!("cd \"{quoted}\"")),
                    separator: None,
                }
            })
            .collect();
        self.open_quick_pick("Select a directory to go to", items, window, cx);
    }

    pub(crate) fn open_run_recent_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut seen = std::collections::HashSet::new();
        let cmds: Vec<String> = self
            .active_terminal(window, cx)
            .map(|v| {
                let screen = &v.read(cx).instance.screen;
                screen
                    .command_detection()
                    .commands
                    .iter()
                    .rev()
                    .filter(|c| !c.command_line.is_empty())
                    .filter(|c| seen.insert(c.command_line.clone()))
                    .map(|c| c.command_line.clone())
                    .collect()
            })
            .unwrap_or_default();
        let items: Vec<crate::quick_input::QuickItem> = cmds
            .into_iter()
            .map(|cmd| crate::quick_input::QuickItem {
                label: cmd.clone(),
                label_hits: Vec::new(),
                description: None,
                description_hits: Vec::new(),
                keybinding: None,
                icon: None,
                action: crate::quick_input::QuickAction::TerminalSendText(cmd),
                separator: None,
            })
            .collect();
        self.open_quick_pick("Select a command to run", items, window, cx);
    }

    pub(crate) fn open_toggle_decorations_visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = [
            ("Both", "Show decorations in the gutter and overview ruler", "both"),
            ("Gutter", "Show gutter decorations to the left of the terminal", "gutter"),
            ("Overview Ruler", "Show overview ruler decorations to the right of the terminal", "overviewRuler"),
            ("Never", "Do not show decorations", "never"),
        ];
        let items = options
            .into_iter()
            .map(|(label, desc, val)| crate::quick_input::QuickItem {
                label: label.to_string(),
                label_hits: Vec::new(),
                description: Some(desc.to_string()),
                description_hits: Vec::new(),
                keybinding: None,
                icon: None,
                action: crate::quick_input::QuickAction::SetDecorationsEnabled(val.to_string()),
                separator: None,
            })
            .collect();
        self.open_quick_pick("Toggle command decoration visibility", items, window, cx);
    }

    /// Builds the left-click / right-click command decoration menu (`decorationAddon.ts:418-525`).
    pub(crate) fn show_terminal_command_menu(
        &mut self,
        view: gpui::Entity<TerminalView>,
        command_index: usize,
        right_click: bool,
        at: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        use crate::context_menu::{ContextMenu, MenuEntry};
        use std::rc::Rc;

        let (cmd_text, has_output, output_text, output_html) = {
            let v = view.read(cx);
            let Some(cmd) = v.instance.screen.command_detection().commands.get(command_index) else {
                return;
            };
            let theme = &cx.global::<crate::colors::ThemeGlobal>().0;
            let has_out = v.instance.screen.command_has_output(cmd);
            let out_txt = if has_out { v.instance.screen.command_output(cmd) } else { None };
            let out_html = if has_out {
                shell_ui::command_output_as_html(&v.instance.screen, cmd, theme)
            } else {
                None
            };
            (cmd.command_line.clone(), has_out, out_txt, out_html)
        };

        let mut entries = Vec::new();
        if right_click {
            entries.push(MenuEntry::Action {
                label: "Toggle Visibility".to_string(),
                keys: None,
                enabled: true,
                run: Rc::new(|wb, window, cx| {
                    wb.open_toggle_decorations_visibility(window, cx);
                }),
            });
            entries.push(MenuEntry::Separator);
        }

        if !cmd_text.is_empty() {
            let rerun_cmd = cmd_text.clone();
            let rerun_view = view.clone();
            entries.push(MenuEntry::Action {
                label: "Rerun Command".to_string(),
                keys: None,
                enabled: true,
                run: Rc::new(move |_wb, window, cx| {
                    window.focus(&rerun_view.focus_handle(cx), cx);
                    rerun_view.update(cx, |v, cx| v.send_text(&rerun_cmd, true, cx));
                }),
            });
            entries.push(MenuEntry::Separator);

            let copy_cmd = cmd_text.clone();
            entries.push(MenuEntry::Action {
                label: "Copy Command".to_string(),
                keys: None,
                enabled: true,
                run: Rc::new(move |_wb, _window, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_cmd.clone()));
                }),
            });
        }

        if has_output && let Some(out) = output_text {
            let cmd_and_out = if cmd_text.is_empty() {
                out.clone()
            } else {
                format!("{cmd_text}\n{out}")
            };
            entries.push(MenuEntry::Action {
                label: "Copy Command and Output".to_string(),
                keys: None,
                enabled: true,
                run: Rc::new(move |_wb, _window, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(cmd_and_out.clone()));
                }),
            });
            let copy_out = out.clone();
            entries.push(MenuEntry::Action {
                label: "Copy Output".to_string(),
                keys: None,
                enabled: true,
                run: Rc::new(move |_wb, _window, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_out.clone()));
                }),
            });
            if let Some(html) = output_html {
                entries.push(MenuEntry::Action {
                    label: "Copy Output as HTML".to_string(),
                    keys: None,
                    enabled: true,
                    run: Rc::new(move |_wb, _window, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(html.clone()));
                    }),
                });
            }
        }

        if !entries.is_empty() && !matches!(entries.last(), Some(MenuEntry::Separator)) {
            entries.push(MenuEntry::Separator);
        }

        entries.push(MenuEntry::Action {
            label: "Run Recent Command".to_string(),
            keys: None,
            enabled: true,
            run: Rc::new(|wb, window, cx| {
                wb.run_command("workbench.action.terminal.runRecentCommand", window, cx);
            }),
        });
        entries.push(MenuEntry::Action {
            label: "Go To Recent Directory".to_string(),
            keys: None,
            enabled: true,
            run: Rc::new(|wb, window, cx| {
                wb.run_command("workbench.action.terminal.goToRecentDirectory", window, cx);
            }),
        });
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Action {
            label: "Learn About Shell Integration".to_string(),
            keys: None,
            enabled: true,
            run: Rc::new(|_wb, _window, cx| {
                cx.open_url("https://code.visualstudio.com/docs/terminal/shell-integration");
            }),
        });

        self.show_context_menu(
            ContextMenu { at, entries, above: false, open_submenu: None, anchor: None },
            cx,
        );
    }

    /// Context menu on right-clicking the initial hint (`terminal.initialHint.contribution.ts:378-393`).
    pub(crate) fn show_initial_hint_menu(&mut self, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        use crate::context_menu::{ContextMenu, MenuEntry};
        use std::rc::Rc;
        let entries = vec![MenuEntry::Action {
            label: "Disable Initial Hint".to_string(),
            keys: None,
            enabled: true,
            run: Rc::new(|wb, window, cx| {
                wb.write_setting(
                    None,
                    "terminal.integrated.initialHint",
                    Some(&serde_json::Value::Bool(false)),
                    window,
                    cx,
                );
            }),
        }];
        self.show_context_menu(
            ContextMenu { at, entries, above: false, open_submenu: None, anchor: None },
            cx,
        );
    }
}
