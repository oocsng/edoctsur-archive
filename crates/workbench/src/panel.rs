use crate::app::{Sash, Workbench, at};
use crate::colors::{color, color_or};
use crate::context_menu::{ContextMenu, MenuEntry};
use crate::editor_view::EditorFont;
use crate::find_widget::tooltip;
use crate::icons::icon;
use crate::layout::*;
use crate::lsp::LanguageServersGlobal;
use crate::scale::ui_scale;
use crate::terminal::{
    SPLIT_PANE_MIN_SIZE, TERMINAL_TABS_ACTIONBAR_MIN_WIDTH, TERMINAL_TABS_MIDPOINT_WIDTH,
    TERMINAL_TABS_TAB_HEIGHT,
};
use edoctsur_terminal::Profile;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, ScrollStrategy, StatefulInteractiveElement, Styled, div, prelude::*, px,
    uniform_list,
};
use std::ops::Range;
use std::rc::Rc;

const TABS: &[&str] = &["Problems", "Output", "Debug Console", "Terminal", "Ports"];
const PILL_HEIGHT: f32 = 24.0;
const PILL_INSET_X: f32 = 2.0;
const PILL_PADDING_X: f32 = 8.0;
const PILL_RADIUS: f32 = 4.0;
const ACTION_SIZE: f32 = 22.0;

/// Whether the terminal panel header shows the inline active-terminal label, Split, and Kill buttons.
/// Source: Code-OSS `terminalMenus.ts:435-499` (`singleTerminalOrNarrow` default + `shouldShowViewInlineActions`).
pub(crate) fn terminal_header_shows_inline_actions(
    group_count: usize,
    instance_count: usize,
    tabs_width: f32,
) -> bool {
    if group_count == 0 {
        return false;
    }
    group_count == 1 || (instance_count > 1 && tabs_width < TERMINAL_TABS_MIDPOINT_WIDTH)
}

/// Tree-connector prefix for panes in a multi-pane terminal group.
/// Source: Code-OSS `terminalTabsList.ts` split group row decoration.
pub(crate) fn terminal_tab_prefix(pane_idx: usize, group_len: usize) -> &'static str {
    if group_len <= 1 {
        ""
    } else if pane_idx == 0 {
        "┌ "
    } else if pane_idx + 1 == group_len {
        "└ "
    } else {
        "├ "
    }
}

/// Builds the `+` dropdown menu entries for the terminal header.
/// Source: Code-OSS `terminalMenus.ts:820-875` (`getTerminalActionBarArgs`).
/// Skips "New Terminal Window" and Tasks entries (no such features in edoctsur).
pub(crate) fn build_terminal_dropdown_entries(
    profiles: &[Profile],
    default_profile_name: Option<&str>,
) -> Vec<MenuEntry> {
    let default_name = edoctsur_terminal::default_profile(profiles, default_profile_name)
        .map(|p| p.name.as_str());

    let mut entries: Vec<MenuEntry> = vec![
        MenuEntry::Action {
            label: "New Terminal".to_string(),
            keys: None,
            enabled: true,
            run: Rc::new(|wb, window, cx| {
                wb.run_command("workbench.action.terminal.new", window, cx);
            }),
        },
        MenuEntry::Action {
            label: "Split Terminal".to_string(),
            keys: None,
            enabled: true,
            run: Rc::new(|wb, window, cx| {
                wb.run_command("workbench.action.terminal.split", window, cx);
            }),
        },
        MenuEntry::Separator,
    ];

    let mut split_submenu_entries = Vec::with_capacity(profiles.len());
    for profile in profiles {
        let label = if default_name == Some(profile.name.as_str()) {
            format!("{} (Default)", profile.name)
        } else {
            profile.name.clone()
        };
        let p_new = profile.clone();
        entries.push(MenuEntry::Action {
            label: label.clone(),
            keys: None,
            enabled: true,
            run: Rc::new(move |wb, window, cx| {
                wb.layout.panel_visible = true;
                wb.panel_tab = 3;
                wb.new_terminal_with_profile(Some(p_new.clone()), window, cx);
            }),
        });
        let p_split = profile.clone();
        split_submenu_entries.push(MenuEntry::Action {
            label,
            keys: None,
            enabled: true,
            run: Rc::new(move |wb, window, cx| {
                wb.layout.panel_visible = true;
                wb.panel_tab = 3;
                wb.split_terminal_with_profile(Some(p_split.clone()), None, window, cx);
            }),
        });
    }

    entries.push(MenuEntry::Submenu {
        label: "Split Terminal with Profile".to_string(),
        entries: split_submenu_entries,
    });
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::Action {
        label: "Configure Terminal Settings".to_string(),
        keys: None,
        enabled: true,
        run: Rc::new(|wb, window, cx| {
            wb.open_settings_filtered("terminal.integrated", window, cx);
        }),
    });
    entries.push(MenuEntry::Action {
        label: "Select Default Profile".to_string(),
        keys: None,
        enabled: true,
        run: Rc::new(|wb, window, cx| {
            wb.run_command("workbench.action.terminal.selectDefaultShell", window, cx);
        }),
    });
    entries
}

/// Builds the `...` overflow menu entries for the terminal header.
/// Source: Code-OSS `terminalActions.ts:871-925`, `terminalMenus.ts:522-534`,
/// `terminal.history.contribution.ts:116-182` (`navigation` orders 4, 5, 6 then `shellIntegration` 0, 1).
pub(crate) fn build_terminal_overflow_entries() -> Vec<MenuEntry> {
    vec![
        MenuEntry::Action {
            label: "Scroll to Previous Command".to_string(),
            keys: None,
            enabled: true,
            run: Rc::new(|wb, window, cx| {
                wb.run_command("workbench.action.terminal.scrollToPreviousCommand", window, cx);
            }),
        },
        MenuEntry::Action {
            label: "Scroll to Next Command".to_string(),
            keys: None,
            enabled: true,
            run: Rc::new(|wb, window, cx| {
                wb.run_command("workbench.action.terminal.scrollToNextCommand", window, cx);
            }),
        },
        MenuEntry::Action {
            label: "Clear Terminal".to_string(),
            keys: None,
            enabled: true,
            run: Rc::new(|wb, window, cx| {
                wb.run_command("workbench.action.terminal.clear", window, cx);
            }),
        },
        MenuEntry::Separator,
        MenuEntry::Action {
            label: "Go to Recent Directory...".to_string(),
            keys: None,
            enabled: true,
            run: Rc::new(|wb, window, cx| {
                wb.run_command("workbench.action.terminal.goToRecentDirectory", window, cx);
            }),
        },
        MenuEntry::Action {
            label: "Run Recent Command...".to_string(),
            keys: None,
            enabled: true,
            run: Rc::new(|wb, window, cx| {
                wb.run_command("workbench.action.terminal.runRecentCommand", window, cx);
            }),
        },
    ]
}

impl Workbench {
    pub(crate) fn render_panel(&mut self, r: Rect, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let active_bg = color(cx, "modernTab.activeBackground");
        let active_fg = color_or(cx, &["modernTab.activeForeground", "panelTitle.activeForeground"]);
        let hover_bg = color(cx, "modernTab.hoverBackground");
        let hover_fg = color_or(cx, &["modernTab.hoverForeground", "panelTitle.activeForeground"]);
        let inactive_fg = color(cx, "panelTitle.inactiveForeground");
        let tabs: Vec<_> = TABS
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let active = self.panel_tab == i;
                let hovered = !active && self.hover_panel_tab == Some(i);
                let fg = if active {
                    active_fg
                } else if hovered {
                    hover_fg
                } else {
                    inactive_fg
                };
                div()
                    .id(("panel-tab", i))
                    .debug_selector(move || format!("panel-tab:{name}"))
                    .h(px(PANEL_TITLE_HEIGHT * s))
                    .px(px(PILL_INSET_X * s))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .when(active, |d| d.debug_selector(|| "panel-tab-active-pill".into()))
                            .h(px(PILL_HEIGHT * s))
                            .px(px(PILL_PADDING_X * s))
                            .rounded(px(PILL_RADIUS * s))
                            .flex()
                            .items_center()
                            .text_size(px(13. * s))
                            .text_color(fg)
                            .when(active, |d| d.bg(active_bg))
                            .when(hovered, |d| d.bg(hover_bg))
                            .child(div().when(active, |d| d.debug_selector(|| "panel-tab-active-label".into())).child(*name)),
                    )
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        if *over {
                            this.hover_panel_tab = Some(i);
                        } else if this.hover_panel_tab == Some(i) {
                            this.hover_panel_tab = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.panel_tab = i;
                        if i == 3 {
                            this.focus_terminal(window, cx);
                        }
                        cx.notify();
                    }))
            })
            .collect();

        let header_actions = self.render_panel_actions(cx);
        let tabs_shown = self.terminals.instance_count() > 1;
        let logical_w = (r.w / s).max(0.0);
        self.terminals.pane_area_width = if tabs_shown {
            (logical_w - self.terminals.tabs_width).max(SPLIT_PANE_MIN_SIZE)
        } else {
            logical_w.max(SPLIT_PANE_MIN_SIZE)
        };

        at(r)
            .debug_selector(|| "panel".into())
            .overflow_hidden()
            .rounded(px(CARD_RADIUS * s))
            .border_1()
            .border_color(color_or(cx, &["modernPanel.border", "surface.border", "widget.border"]))
            .bg(color(cx, "panel.background"))
            .text_color(color_or(cx, &["surface.foreground", "foreground"]))
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(|| "panel-title".into())
                    .h(px(PANEL_TITLE_HEIGHT * s))
                    .flex_none()
                    .flex()
                    .items_stretch()
                    .pl(px(2. * s))
                    .pr(px(4. * s))
                    .children(tabs)
                    .child(header_actions),
            )
            .when(self.panel_tab == 0, |d| d.child(self.render_problems_tab(cx)))
            .when(self.panel_tab == 1, |d| d.child(self.render_output_tab(cx)))
            .when(self.panel_tab == 3, |d| d.child(self.render_terminal_tab(cx)))
    }

    fn render_panel_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let fg = color_or(cx, &["surface.foreground", "foreground"]);
        let hover = color(cx, "toolbar.hoverBackground");

        let icon_action = |id: &'static str, label: &'static str, glyph: &'static str, command: &'static str, cx: &mut Context<Self>| {
            div()
                .id(id)
                .debug_selector(move || format!("panel-action:{label}"))
                .size(px(ACTION_SIZE * s))
                .rounded(px(PILL_RADIUS * s))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .tooltip(tooltip(label))
                .child(icon(glyph, 16. * s, fg))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run_command(command, window, cx);
                }))
        };

        let mut bar = div().ml_auto().flex().items_center().gap(px(2. * s));

        if self.panel_tab == 3 {
            let show_inline = terminal_header_shows_inline_actions(
                self.terminals.group_count(),
                self.terminals.instance_count(),
                self.terminals.tabs_width,
            );

            // Order 0: active terminal label "$(icon) title" (when 1 group or narrow tabs list).
            if show_inline && let Some(active) = self.terminals.active_view() {
                let view = active.read(cx);
                let title = view.title().to_string();
                let glyph = view.icon().to_string();
                bar = bar.child(
                    div()
                        .id("panel-action-terminal-label")
                        .debug_selector(|| "panel-action:terminal-label".into())
                        .h(px(ACTION_SIZE * s))
                        .px(px(6. * s))
                        .rounded(px(PILL_RADIUS * s))
                        .flex()
                        .items_center()
                        .gap(px(4. * s))
                        .cursor_pointer()
                        .text_size(px(13. * s))
                        .text_color(fg)
                        .hover(move |d| d.bg(hover))
                        .tooltip(tooltip("Focus Terminal"))
                        .child(icon(&glyph, 16. * s, fg))
                        .child(title)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.run_command("workbench.action.terminal.focus", window, cx);
                        })),
                );
            }

            // Order 0: "+" with chevron dropdown ("New Terminal" / "Launch Profile...").
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .child(icon_action("panel-action-new-terminal", "New Terminal", "add", "workbench.action.terminal.new", cx))
                    .child(
                        div()
                            .id("panel-action-launch-profile")
                            .debug_selector(|| "panel-action:Launch Profile...".into())
                            .h(px(ACTION_SIZE * s))
                            .w(px(14. * s))
                            .rounded(px(PILL_RADIUS * s))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |d| d.bg(hover))
                            .tooltip(tooltip("Launch Profile..."))
                            .child(icon("chevron-down", 12. * s, fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    let (profiles, default_name) = this.terminal_profiles(cx);
                                    let resolved: Vec<_> = profiles.into_iter().filter(|p| p.path.exists()).collect();
                                    let entries = build_terminal_dropdown_entries(&resolved, default_name.as_deref());
                                    this.show_context_menu(
                                        ContextMenu {
                                            at: ev.position,
                                            entries,
                                            above: false,
                                            open_submenu: None,
                                        },
                                        cx,
                                    );
                                }),
                            ),
                    ),
            );

            // Order 2 & 3: Split Terminal and Kill Terminal (only when inline actions are shown).
            if show_inline {
                bar = bar
                    .child(icon_action(
                        "panel-action-split-terminal",
                        "Split Terminal",
                        "split-horizontal",
                        "workbench.action.terminal.split",
                        cx,
                    ))
                    .child(icon_action(
                        "panel-action-kill-terminal",
                        "Kill Terminal",
                        "trash",
                        "workbench.action.terminal.kill",
                        cx,
                    ));
            }

            // Overflow "..." ("More Actions...").
            bar = bar.child(
                div()
                    .id("panel-action-more")
                    .debug_selector(|| "panel-action:More Actions...".into())
                    .size(px(ACTION_SIZE * s))
                    .rounded(px(PILL_RADIUS * s))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .tooltip(tooltip("More Actions..."))
                    .child(icon("ellipsis", 16. * s, fg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.show_context_menu(
                                ContextMenu {
                                    at: ev.position,
                                    entries: build_terminal_overflow_entries(),
                                    above: false,
                                    open_submenu: None,
                                },
                                cx,
                            );
                        }),
                    ),
            );
        }

        // Panel's own actions (Code-OSS `panelActions.ts`): Maximize/Restore Panel and Hide Panel.
        let (max_label, max_icon) = if self.layout.panel_maximized {
            ("Restore Panel", "screen-normal")
        } else {
            ("Maximize Panel", "screen-full")
        };
        bar = bar
            .child(icon_action(
                "panel-action-maximize",
                max_label,
                max_icon,
                "workbench.action.toggleMaximizedPanel",
                cx,
            ))
            .child(icon_action(
                "panel-action-hide",
                "Hide Panel",
                "close",
                "workbench.action.togglePanel",
                cx,
            ));

        bar.into_any_element()
    }

    fn render_output_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let font = cx.try_global::<EditorFont>().cloned().unwrap_or_default();
        let (count, rev) = cx
            .try_global::<LanguageServersGlobal>()
            .map(|g| {
                let s = g.0.read(cx);
                (s.output_lines().len(), s.output_rev())
            })
            .unwrap_or((0, 0));
        if rev != self.last_output_rev && count > 0 {
            self.output_scroll.scroll_to_item(count - 1, ScrollStrategy::Bottom);
        }
        self.last_output_rev = rev;
        let scroll = self.output_scroll.clone();
        div()
            .debug_selector(|| "panel-output".into())
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                uniform_list(
                    "panel-output-rows",
                    count,
                    cx.processor(move |_this, range: Range<usize>, _window, cx| {
                        let Some(g) = cx.try_global::<LanguageServersGlobal>() else {
                            return Vec::new();
                        };
                        let lines = g.0.read(cx).output_lines();
                        range
                            .filter_map(|i| {
                                let (server, text) = lines.get(i)?;
                                Some(
                                    div()
                                        .h(px(font.line_height))
                                        .px(px(12. * s))
                                        .flex()
                                        .items_center()
                                        .font(font.font.clone())
                                        .text_size(px(font.size))
                                        .whitespace_nowrap()
                                        .child(format!("[{server}] {text}"))
                                        .into_any_element(),
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&scroll)
                .size_full(),
            )
            .into_any_element()
    }

    fn render_terminal_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        // Code-OSS `terminalGroup.ts`: pane border uses `terminal.border`, defaulting to `panel.border`.
        let pane_border = color_or(cx, &["terminal.border", "panel.border", "surface.border", "widget.border"]);
        let sash_hover = color(cx, "sash.hoverBorder");

        let pane_area = if let Some(group) = self.terminals.active_group() {
            let n = group.panes.len();
            let total_w = self.terminals.pane_area_width;
            let panes: Vec<AnyElement> = group
                .panes
                .iter()
                .enumerate()
                .map(|(pi, view)| {
                    let frac = group.sizes.get(pi).copied().unwrap_or(1.0 / n.max(1) as f32);
                    let mut pane = div()
                        .id(("terminal-pane", pi))
                        .debug_selector(move || format!("terminal-pane:{pi}"))
                        .relative()
                        .h_full()
                        .min_w(px(SPLIT_PANE_MIN_SIZE * s))
                        .flex()
                        .flex_col()
                        .overflow_hidden();
                    pane = if pi + 1 == n {
                        pane.flex_1()
                    } else {
                        let w = (total_w * frac).max(SPLIT_PANE_MIN_SIZE);
                        pane.w(px(w * s)).flex_none()
                    };
                    if pi > 0 {
                        let sash_idx = pi - 1;
                        pane = pane
                            .border_l_1()
                            .border_color(pane_border)
                            .child(
                                div()
                                    .id(("terminal-pane-sash", sash_idx))
                                    .debug_selector(move || format!("terminal-pane-sash:{sash_idx}"))
                                    .absolute()
                                    .left(px(-2.0 * s))
                                    .top_0()
                                    .bottom_0()
                                    .w(px(4.0 * s))
                                    .cursor_col_resize()
                                    .hover(move |d| d.bg(sash_hover))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                            window.prevent_default();
                                            cx.stop_propagation();
                                            if ev.click_count >= 2 {
                                                if let Some(g) = this.terminals.active_group_mut() {
                                                    g.equalize();
                                                    cx.notify();
                                                }
                                            } else {
                                                this.sash = Some(Sash::TerminalPane {
                                                    sash_idx,
                                                    last_x: f32::from(ev.position.x),
                                                });
                                            }
                                        }),
                                    ),
                            );
                    }
                    pane.child(view.clone()).into_any_element()
                })
                .collect();
            div().flex_1().min_w_0().h_full().flex().flex_row().children(panes)
        } else {
            div().flex_1().min_w_0().h_full().flex().flex_col()
        };

        div()
            .debug_selector(|| "panel-terminal".into())
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .child(pane_area)
            // Code-OSS `terminal.integrated.tabs.hideCondition`: "singleTerminal" (2+ instances).
            .children((self.terminals.instance_count() > 1).then(|| self.render_terminal_tabs(cx)))
            .into_any_element()
    }

    fn render_terminal_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let fg = color_or(cx, &["surface.foreground", "foreground"]);
        let active_bg = color(cx, "list.inactiveSelectionBackground");
        let hover_bg = color(cx, "list.hoverBackground");
        // Code-OSS `terminalTabsList.ts`: active row left bar uses `terminal.tab.activeBorder`, defaulting to `tab.activeBorder`.
        let active_border = color_or(cx, &["terminal.tab.activeBorder", "tab.activeBorder", "focusBorder"]);
        let sash_hover = color(cx, "sash.hoverBorder");

        let narrow = self.terminals.tabs_narrow();
        let show_actions = self.terminals.tabs_width > TERMINAL_TABS_ACTIONBAR_MIN_WIDTH;

        let mut rows: Vec<AnyElement> = Vec::new();
        let mut flat_idx = 0usize;
        for (gi, group) in self.terminals.groups.iter().enumerate() {
            let group_len = group.panes.len();
            for (pi, view) in group.panes.iter().enumerate() {
                let row_idx = flat_idx;
                flat_idx += 1;
                let active = self.terminals.active_group == gi && group.active_pane == pi;
                let v = view.read(cx);
                let title = v.title().to_string();
                let glyph = v.icon().to_string();
                let prefix = terminal_tab_prefix(pi, group_len);

                let mut row = div()
                    .id(("terminal-tab", row_idx))
                    .debug_selector(move || format!("terminal-tab:{row_idx}"))
                    .group("terminal-tab")
                    .relative()
                    .h(px(TERMINAL_TABS_TAB_HEIGHT * s))
                    .flex_none()
                    .px(px(8. * s))
                    .flex()
                    .items_center()
                    .gap(px(4. * s))
                    .cursor_pointer()
                    .text_size(px(13. * s))
                    .when(active, |d| d.bg(active_bg))
                    .when(!active, |d| d.hover(move |d| d.bg(hover_bg)))
                    .when(active, |d| {
                        d.child(
                            div()
                                .debug_selector(|| "terminal-tab-active".into())
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(px(2.0 * s))
                                .bg(active_border),
                        )
                    });

                if !narrow && !prefix.is_empty() {
                    row = row.child(
                        div()
                            .debug_selector(move || format!("terminal-tab-prefix:{row_idx}"))
                            .flex_none()
                            .child(prefix),
                    );
                }

                row = row.child(icon(&glyph, 16. * s, fg));

                if !narrow {
                    row = row.child(div().flex_1().min_w_0().truncate().child(title));
                }

                if show_actions {
                    let action_opacity = if active { 1.0 } else { 0.0 };
                    row = row
                        .child(
                            div()
                                .id(("terminal-tab-split", row_idx))
                                .debug_selector(move || format!("terminal-tab-split:{row_idx}"))
                                .flex_none()
                                .opacity(action_opacity)
                                .group_hover("terminal-tab", |d| d.opacity(1.))
                                .tooltip(tooltip("Split Terminal"))
                                .child(icon("split-horizontal", 16. * s, fg))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.split_terminal_with_profile(None, Some((gi, pi)), window, cx);
                                })),
                        )
                        .child(
                            div()
                                .id(("terminal-tab-kill", row_idx))
                                .debug_selector(move || format!("terminal-tab-kill:{row_idx}"))
                                .flex_none()
                                .opacity(action_opacity)
                                .group_hover("terminal-tab", |d| d.opacity(1.))
                                .tooltip(tooltip("Kill Terminal"))
                                .child(icon("trash", 16. * s, fg))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_terminal_pane(gi, pi, true, window, cx);
                                })),
                        );
                }

                row = row.on_click(cx.listener(move |this, _, window, cx| {
                    this.terminals.active_group = gi;
                    if let Some(g) = this.terminals.groups.get_mut(gi) {
                        g.active_pane = pi;
                    }
                    this.focus_terminal(window, cx);
                }));
                rows.push(row.into_any_element());
            }
        }

        div()
            .id("terminal-tabs")
            .debug_selector(|| "terminal-tabs".into())
            .relative()
            .w(px(self.terminals.tabs_width * s))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(color_or(cx, &["panel.border", "surface.border", "widget.border"]))
            .flex()
            .flex_col()
            .child(
                div()
                    .id("terminal-tabs-sash")
                    .debug_selector(|| "terminal-tabs-sash".into())
                    .absolute()
                    .left(px(-2.0 * s))
                    .top_0()
                    .bottom_0()
                    .w(px(4.0 * s))
                    .cursor_col_resize()
                    .hover(move |d| d.bg(sash_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            this.sash = Some(Sash::TerminalTabs { last_x: f32::from(ev.position.x) });
                        }),
                    ),
            )
            .children(rows)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::scale::UiScale;
    use edoctsur_theme::Theme;
    use gpui::{Modifiers, TestAppContext};

    fn load_dark_2026() -> Theme {
        Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap()
    }

    #[gpui::test]
    fn panel_has_no_top_border_and_active_tab_renders_as_pill(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        for s in [1.0_f32, 1.5_f32] {
            cx.update(|cx| {
                cx.set_global(ThemeGlobal(load_dark_2026()));
                cx.set_global(UiScale(s));
            });
            let (wb, vcx) = cx.add_window_view(|window, cx| {
                let mut wb = Workbench::new(None, window, cx);
                wb.run_command("workbench.action.togglePanel", window, cx);
                wb
            });
            vcx.run_until_parked();

            assert!(vcx.debug_bounds("panel-top-border").is_none(), "panel must not render a classic top border element");
            assert!(vcx.debug_bounds("panel-tab:PROBLEMS").is_none(), "panel tabs must use title case, not uppercase");

            let tab = vcx.debug_bounds("panel-tab:Problems").expect("active panel tab should render in title case");
            let pill = vcx.debug_bounds("panel-tab-active-pill").expect("active panel tab should render a pill");
            let label = vcx.debug_bounds("panel-tab-active-label").expect("active panel tab should render a label");

            // --vscode-spacing-size320 hit target height, --vscode-spacing-size240 pill height
            assert_eq!(f32::from(tab.size.height), 32.0 * s);
            assert_eq!(f32::from(pill.size.height), 24.0 * s);
            // --vscode-spacing-size20 pill left/right inset, --vscode-spacing-size100 tab horizontal padding
            assert!((f32::from(pill.origin.x - tab.origin.x) - 2.0 * s).abs() < 0.5);
            assert!((f32::from(tab.right() - pill.right()) - 2.0 * s).abs() < 0.5);
            assert!((f32::from(label.origin.x - tab.origin.x) - 10.0 * s).abs() < 0.5);
            assert!((f32::from(tab.right() - label.right()) - 10.0 * s).abs() < 0.5);
            assert!((f32::from(label.origin.x - pill.origin.x) - 8.0 * s).abs() < 0.5);
            assert!((f32::from(pill.right() - label.right()) - 8.0 * s).abs() < 0.5);

            // Clicking another tab moves the active tab index and pill
            let terminal = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
            vcx.simulate_click(terminal.center(), Modifiers::none());
            vcx.run_until_parked();
            assert_eq!(wb.read_with(vcx, |wb, _| wb.panel_tab), 3);
            wb.update(vcx, |wb, cx| {
                while !wb.terminals.is_empty() {
                    wb.kill_terminal_pane(0, 0, cx);
                }
            });
            vcx.run_until_parked();
        }
    }
}
