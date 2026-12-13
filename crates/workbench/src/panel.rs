use crate::app::{DraggingTerminalTab, Sash, Workbench, at};
use crate::colors::{color, color_or};
use crate::context_menu::{ContextMenu, MenuAnchor, MenuEntry};
use crate::editor_view::EditorFont;
use crate::exthost::output::{EXTENSION_HOST_CHANNEL, OutputChannelsGlobal, notify_visible_channel};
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
    AnyElement, App, Bounds, Context, Font, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Pixels, ScrollStrategy, StatefulInteractiveElement, Styled, TextRun, Window, canvas, div,
    prelude::*, px, uniform_list,
};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

const TABS: &[&str] = &["Problems", "Output", "Debug Console", "Terminal", "Ports"];
const PILL_HEIGHT: f32 = 24.0;
const PILL_INSET_X: f32 = 2.0;
const PILL_PADDING_X: f32 = 8.0;
const PILL_RADIUS: f32 = 4.0;
const ACTION_SIZE: f32 = 22.0;
/// Horizontal margin between toolbar action items (`paneCompositePart.css:10-14`, `paneCompositePart.ts:725-727`).
const ACTION_GAP: f32 = 4.0;
/// Trailing toolbar separator (`actionbar.css:89-97`: 1px wide, 4px horizontal margin each side).
const SEPARATOR_WIDTH: f32 = 1.0 + 2.0 * 4.0;
/// Rendered width of the "..." ("Additional Views") button.
const TAB_OVERFLOW_BUTTON_WIDTH: f32 = ACTION_SIZE + 2.0 * PILL_INSET_X;
/// Overflow action size reserved by `CompositeBar` (`panelPart.ts:152`: `overflowActionSize: 44`).
const TAB_OVERFLOW_ACTION_SIZE: f32 = 44.0;
/// Composite bar horizontal padding in title position (`paneCompositePart.ts:699`).
const COMPOSITE_BAR_PADDING: f32 = 16.0;
/// Minimum space between composite tabs and title actions (`paneCompositePart.ts:728`).
const HEADER_GAP: f32 = 8.0;
/// Minimum composite bar width (`paneCompositePart.ts:111`).
const MIN_COMPOSITE_BAR_WIDTH: f32 = 50.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanelAction {
    OutputChannelPicker,
    TerminalLabel,
    NewTerminalSplit,
    SplitTerminal,
    KillTerminal,
    Maximize,
    Hide,
}

/// Selects which view tabs stay visible in the panel header, keeping the active tab visible.
/// Source: Code-OSS `src/vs/workbench/browser/parts/compositeBar.ts:533-580` (`updateCompositeSwitcher`).
pub(crate) fn visible_panel_tabs(
    tab_widths: &[f32],
    active: usize,
    limit: f32,
    overflow_width: f32,
) -> Vec<usize> {
    let mut visible: Vec<usize> = Vec::with_capacity(tab_widths.len());
    let mut size = 0.0_f32;
    for (i, &w) in tab_widths.iter().enumerate() {
        if size + w > limit {
            break;
        }
        visible.push(i);
        size += w;
    }

    // Always try to show the active composite, re-adding it if it was sliced out.
    if active < tab_widths.len() && !visible.contains(&active) {
        size += tab_widths[active];
        visible.push(active);
    }

    // Keep popping the composite before the active one until it fits.
    while size > limit && !visible.is_empty() {
        let removed = if visible.len() > 1 {
            visible.remove(visible.len() - 2)
        } else {
            visible.pop().unwrap()
        };
        size -= tab_widths[removed];
    }

    // Reserve room for the "..." overflow button when any tab is hidden.
    if visible.len() < tab_widths.len() {
        size += overflow_width;
    }
    while size > limit && !visible.is_empty() {
        let removed = if visible.len() > 1 && visible.last() == Some(&active) {
            visible.remove(visible.len() - 2)
        } else {
            visible.pop().unwrap()
        };
        size -= tab_widths[removed];
    }

    visible
}

/// Builds the "Additional Views" overflow menu entries for hidden panel tabs in original order.
/// Source: Code-OSS `src/vs/workbench/browser/parts/compositeBar.ts:642-652`,
/// `src/vs/workbench/browser/parts/compositeBarActions.ts:449-513`.
pub(crate) fn build_hidden_panel_tab_entries(hidden_tabs: &[usize]) -> Vec<MenuEntry> {
    hidden_tabs
        .iter()
        .filter_map(|&i| {
            let name = TABS.get(i)?;
            Some(MenuEntry::Action {
                label: (*name).to_string(),
                keys: None,
                enabled: true,
                run: Rc::new(move |wb, window, cx| {
                    wb.panel_tab = i;
                    if i == 3 {
                        wb.focus_terminal(window, cx);
                    }
                    cx.notify();
                }),
            })
        })
        .collect()
}

/// Selects how many right-side view actions and global panel actions fit within `limit`.
/// Hides view actions from the end first, then global actions, creating `More Actions...` as needed.
/// Accounts for the trailing toolbar separator (`panelPart.ts:88`, `toolbar.ts:318-320,350`) when both
/// view/more actions and global actions are visible.
/// Source: Code-OSS `src/vs/base/browser/ui/toolbar/toolbar.ts:648-728`.
fn fit_panel_actions(
    view_widths: &[f32],
    global_widths: &[f32],
    has_secondary: bool,
    limit: f32,
    more_width: f32,
    separator_width: f32,
    gap: f32,
) -> (usize, usize, bool, f32) {
    let total_w = |v: usize, g: usize, more: bool| -> f32 {
        let has_sep = (v > 0 || more) && g > 0 && separator_width > 0.0;
        let count = v + g + usize::from(more) + usize::from(has_sep);
        if count == 0 {
            return 0.0;
        }
        let sum: f32 = view_widths[..v].iter().sum::<f32>()
            + global_widths[..g].iter().sum::<f32>()
            + if more { more_width } else { 0.0 }
            + if has_sep { separator_width } else { 0.0 };
        sum + gap * (count - 1) as f32
    };

    let mut v = view_widths.len();
    let mut g = global_widths.len();
    let mut more = has_secondary;
    while total_w(v, g, more) > limit {
        if v > 0 {
            v -= 1;
            more = true;
        } else if g > 0 {
            g -= 1;
            more = true;
        } else {
            more = false;
            break;
        }
    }
    (v, g, more, total_w(v, g, more))
}

fn measure_text_width(window: &mut Window, font: &Font, text: &str, size: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color: gpui::Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(window.text_system().shape_line(text.to_string().into(), px(size), &[run], None).width).ceil()
}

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

/// A menu row that runs `command`, labelled with its keybinding.
fn command_entry(label: &str, command: &'static str, cx: &App) -> MenuEntry {
    MenuEntry::Action {
        label: label.to_string(),
        keys: crate::keymap::resolved_keybinding_label(cx, command),
        enabled: true,
        run: Rc::new(move |wb, window, cx| {
            wb.run_command(command, window, cx);
        }),
    }
}

/// Builds the `+` dropdown menu entries for the terminal header.
/// Source: Code-OSS `terminalMenus.ts:390-414,820-875` (`getTerminalActionBarArgs`, `4_tasks`).
pub(crate) fn build_terminal_dropdown_entries(
    profiles: &[Profile],
    default_profile_name: Option<&str>,
    cx: &App,
) -> Vec<MenuEntry> {
    let default_name = edoctsur_terminal::default_profile(profiles, default_profile_name)
        .map(|p| p.name.as_str());

    let mut entries: Vec<MenuEntry> = vec![
        command_entry("New Terminal", "workbench.action.terminal.new", cx),
        // Code-OSS `terminalMenus.ts:838-843`.
        command_entry("New Terminal Window", "workbench.action.terminal.newInNewWindow", cx),
        command_entry("Split Terminal", "workbench.action.terminal.split", cx),
        MenuEntry::Separator,
    ];

    let mut split_submenu_entries = Vec::with_capacity(profiles.len());
    // Code-OSS `terminalMenus.ts:826`: hide auto-detected profiles.
    for profile in profiles.iter().filter(|p| !p.auto_detected) {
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
    entries.push(command_entry("Select Default Profile", "workbench.action.terminal.selectDefaultShell", cx));
    // Code-OSS `terminalMenus.ts:390-414` (`4_tasks` group).
    entries.push(MenuEntry::Separator);
    entries.push(command_entry("Run Task...", "workbench.action.tasks.runTask", cx));
    entries.push(command_entry("Configure Tasks...", "workbench.action.tasks.configureTaskRunner", cx));
    entries
}

/// Builds the `...` overflow menu entries for the terminal header.
/// Source: Code-OSS `terminalActions.ts:871-925`, `terminalMenus.ts:536-588`,
/// `terminal.history.contribution.ts:116-182` (`navigation` orders 4-9 then `shellIntegration` 0, 1).
pub(crate) fn build_terminal_overflow_entries(cx: &App, dictation_in_progress: bool) -> Vec<MenuEntry> {
    let dictation = if dictation_in_progress {
        command_entry("Stop Dictation", "workbench.action.terminal.stopVoice", cx)
    } else {
        command_entry("Start Dictation", "workbench.action.terminal.startVoice", cx)
    };
    vec![
        command_entry("Scroll to Previous Command", "workbench.action.terminal.scrollToPreviousCommand", cx),
        command_entry("Scroll to Next Command", "workbench.action.terminal.scrollToNextCommand", cx),
        command_entry("Clear Terminal", "workbench.action.terminal.clear", cx),
        command_entry("Run Active File", "workbench.action.terminal.runActiveFile", cx),
        command_entry("Run Selected Text", "workbench.action.terminal.runSelectedText", cx),
        dictation,
        MenuEntry::Separator,
        command_entry("Go to Recent Directory...", "workbench.action.terminal.goToRecentDirectory", cx),
        command_entry("Run Recent Command...", "workbench.action.terminal.runRecentCommand", cx),
    ]
}

fn sync_lsp_output_channels(cx: &mut App) {
    let lsp_lines = cx
        .try_global::<LanguageServersGlobal>()
        .map(|g| g.0.read(cx).output_lines().to_vec());
    if let (Some(lines), Some(oc)) = (lsp_lines, cx.try_global::<OutputChannelsGlobal>()) {
        let entity = oc.0.clone();
        entity.update(cx, |channels, _| channels.sync_lsp(&lines));
    }
}

fn build_output_channel_entries(cx: &App) -> Vec<MenuEntry> {
    let list = cx
        .try_global::<OutputChannelsGlobal>()
        .map(|g| g.0.read(cx).channels())
        .unwrap_or_else(|| vec![(EXTENSION_HOST_CHANNEL.to_owned(), EXTENSION_HOST_CHANNEL.to_owned())]);
    list.into_iter()
        .map(|(id, name)| MenuEntry::Action {
            label: name,
            keys: None,
            enabled: true,
            run: Rc::new(move |wb, _window, cx| {
                if let Some(g) = cx.try_global::<OutputChannelsGlobal>() {
                    let entity = g.0.clone();
                    let id_clone = id.clone();
                    entity.update(cx, |channels, cx| {
                        channels.set_active(&id_clone);
                        cx.notify();
                    });
                }
                wb.last_output_rev = 0;
                notify_visible_channel(Some(&id), cx);
                cx.notify();
            }),
        })
        .collect()
}

/// Records where its parent was painted, for menus that drop from it.
pub(crate) fn bounds_probe(cell: Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
    canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

impl Workbench {
    pub(crate) fn render_panel(&mut self, r: Rect, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let active_bg = color(cx, "modernTab.activeBackground");
        let active_fg = color_or(cx, &["modernTab.activeForeground", "panelTitle.activeForeground"]);
        let hover_bg = color(cx, "modernTab.hoverBackground");
        let hover_fg = color_or(cx, &["modernTab.hoverForeground", "panelTitle.activeForeground"]);
        let inactive_fg = color(cx, "panelTitle.inactiveForeground");

        let mut font = window.text_style().font();
        font.family = "Segoe UI".into();
        let tab_widths: Vec<f32> = TABS
            .iter()
            .map(|name| measure_text_width(window, &font, name, 13. * s) + 2.0 * (PILL_INSET_X + PILL_PADDING_X) * s)
            .collect();

        // Collect right-side view actions and global panel actions with their widths.
        let mut view_actions: Vec<(PanelAction, f32)> = Vec::new();
        let mut terminal_label_info: Option<(String, String)> = None;
        let mut output_channel_info: Option<(String, f32)> = None;
        let has_secondary = self.panel_tab == 3;
        if self.panel_tab == 1 {
            sync_lsp_output_channels(cx);
            let active_name = cx
                .try_global::<OutputChannelsGlobal>()
                .map(|g| g.0.read(cx).active_name().to_owned())
                .unwrap_or_else(|| EXTENSION_HOST_CHANNEL.to_owned());
            // Code-OSS `selectBox.css:24-29`: min-width 100px, padding 2px 23px 2px 8px.
            let picker_w = (measure_text_width(window, &font, &active_name, 13. * s) + (8.0 + 23.0 + 2.0) * s)
                .clamp(100.0 * s, 220.0 * s);
            output_channel_info = Some((active_name, picker_w));
            view_actions.push((PanelAction::OutputChannelPicker, picker_w));
        }
        if self.panel_tab == 3 {
            let show_inline = terminal_header_shows_inline_actions(
                self.terminals.group_count(),
                self.terminals.instance_count(),
                self.terminals.tabs_width,
            );
            if show_inline && let Some(active) = self.terminals.active_view() {
                let view = active.read(cx);
                let title = view.title().to_string();
                let glyph = view.icon().to_string();
                let label_w = measure_text_width(window, &font, &title, 13. * s) + (12.0 + 16.0 + 4.0) * s;
                terminal_label_info = Some((glyph, title));
                view_actions.push((PanelAction::TerminalLabel, label_w));
            }
            view_actions.push((PanelAction::NewTerminalSplit, (ACTION_SIZE + 14.0) * s));
            if show_inline {
                view_actions.push((PanelAction::SplitTerminal, ACTION_SIZE * s));
                view_actions.push((PanelAction::KillTerminal, ACTION_SIZE * s));
            }
        }
        let global_actions = [(PanelAction::Maximize, ACTION_SIZE * s), (PanelAction::Hide, ACTION_SIZE * s)];

        // Panel has 1px border on left/right and pl(2*s) + pr(4*s) on panel-title.
        let content_w = (r.w - 2.0).max(0.0);
        let inner_w = (content_w - 6.0 * s).max(0.0);
        let view_widths: Vec<f32> = view_actions.iter().map(|(_, w)| *w).collect();
        let global_widths: Vec<f32> = global_actions.iter().map(|(_, w)| *w).collect();
        let (_, _, _, full_actions_w) = fit_panel_actions(
            &view_widths,
            &global_widths,
            has_secondary,
            f32::INFINITY,
            ACTION_SIZE * s,
            SEPARATOR_WIDTH * s,
            ACTION_GAP * s,
        );

        // Code-OSS `paneCompositePart.ts:111,695-729`: title actions keep priority over view tabs
        // down to `MIN_COMPOSITE_BAR_WIDTH` (50px); never reserve extra space for the active tab.
        let max_tabs_reserve = (inner_w - HEADER_GAP * s - ACTION_SIZE * s).max(0.0);
        let min_tabs_w = (MIN_COMPOSITE_BAR_WIDTH * s).min(max_tabs_reserve);
        let actions_budget = if full_actions_w + HEADER_GAP * s + min_tabs_w <= inner_w {
            full_actions_w
        } else {
            (inner_w - min_tabs_w - HEADER_GAP * s).max(0.0)
        };
        let (vis_view, vis_global, show_more, actions_w) = fit_panel_actions(
            &view_widths,
            &global_widths,
            has_secondary,
            actions_budget,
            ACTION_SIZE * s,
            SEPARATOR_WIDTH * s,
            ACTION_GAP * s,
        );

        let tabs_gap = if actions_w > 0.0 { HEADER_GAP * s } else { 0.0 };
        let max_tabs_w = (inner_w - actions_w - tabs_gap).max(0.0);
        let tabs_limit = (content_w - COMPOSITE_BAR_PADDING * s - actions_w - tabs_gap)
            .max(min_tabs_w)
            .min(max_tabs_w);
        let visible_tabs = visible_panel_tabs(&tab_widths, self.panel_tab, tabs_limit, TAB_OVERFLOW_ACTION_SIZE * s);
        let hidden_tabs: Vec<usize> = (0..TABS.len()).filter(|i| !visible_tabs.contains(i)).collect();

        let mut tabs: Vec<AnyElement> = visible_tabs
            .iter()
            .map(|&i| {
                let name = TABS[i];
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
                    .flex_none()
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
                            .whitespace_nowrap()
                            .text_size(px(13. * s))
                            .text_color(fg)
                            .when(active, |d| d.bg(active_bg))
                            .when(hovered, |d| d.bg(hover_bg))
                            .child(div().when(active, |d| d.debug_selector(|| "panel-tab-active-label".into())).child(name)),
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
                    .into_any_element()
            })
            .collect();

        // Code-OSS `compositeBar.ts:616-635`: show "..." ("Additional Views") right after visible tabs.
        if !hidden_tabs.is_empty() && max_tabs_w >= TAB_OVERFLOW_BUTTON_WIDTH * s {
            let overflow_tabs = hidden_tabs.clone();
            tabs.push(
                div()
                    .id("panel-tabs-overflow")
                    .debug_selector(|| "panel-tabs-overflow".into())
                    .h(px(PANEL_TITLE_HEIGHT * s))
                    .px(px(PILL_INSET_X * s))
                    .flex_none()
                    .flex()
                    .items_center()
                    .tooltip(tooltip("Additional Views"))
                    .child(
                        div()
                            .size(px(ACTION_SIZE * s))
                            .rounded(px(PILL_RADIUS * s))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |d| d.bg(hover_bg))
                            .child(icon("ellipsis", 16. * s, inactive_fg)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.show_context_menu(
                                ContextMenu {
                                    at: ev.position,
                                    entries: build_hidden_panel_tab_entries(&overflow_tabs),
                                    above: false,
                                    open_submenu: None,
                                    anchor: None,
                                },
                                cx,
                            );
                        }),
                    )
                    .into_any_element(),
            );
        }

        let visible_view: Vec<PanelAction> = view_actions[..vis_view].iter().map(|(a, _)| *a).collect();
        let hidden_actions: Vec<PanelAction> = view_actions[vis_view..]
            .iter()
            .chain(global_actions[vis_global..].iter())
            .map(|(a, _)| *a)
            .collect();
        let visible_global: Vec<PanelAction> = global_actions[..vis_global].iter().map(|(a, _)| *a).collect();
        let header_actions = self.render_panel_actions(
            &visible_view,
            &visible_global,
            &hidden_actions,
            show_more,
            terminal_label_info,
            output_channel_info,
            cx,
        );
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
                    .w_full()
                    .overflow_hidden()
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

    #[allow(clippy::too_many_arguments)]
    fn render_panel_actions(
        &self,
        visible_view: &[PanelAction],
        visible_global: &[PanelAction],
        hidden_actions: &[PanelAction],
        show_more: bool,
        terminal_label: Option<(String, String)>,
        output_channel: Option<(String, f32)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = ui_scale(cx);
        let fg = color_or(cx, &["surface.foreground", "foreground"]);
        let hover = color(cx, "toolbar.hoverBackground");
        let active = color(cx, "toolbar.activeBackground");
        let open_menu_owner = self.context_menu.as_ref().map(|m| m.anchor.map_or("", |a| a.owner));

        let icon_action = |id: &'static str, label: &'static str, glyph: &'static str, command: &'static str, cx: &mut Context<Self>| {
            div()
                .id(id)
                .debug_selector(move || format!("panel-action:{label}"))
                .size(px(ACTION_SIZE * s))
                .rounded(px(PILL_RADIUS * s))
                .flex_none()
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

        let mut bar = div().ml_auto().flex_none().flex().items_center().gap(px(ACTION_GAP * s));

        for &action in visible_view {
            match action {
                PanelAction::OutputChannelPicker => {
                    if let Some((ref label, width)) = output_channel {
                        let bounds = Rc::new(Cell::new(Bounds::default()));
                        let select_bg = color_or(cx, &["dropdown.background", "settings.dropdownBackground"]);
                        let select_fg = color_or(cx, &["dropdown.foreground", "settings.dropdownForeground", "foreground"]);
                        let select_border = color_or(cx, &["dropdown.border", "settings.dropdownBorder", "widget.border"]);
                        bar = bar.child(
                            div()
                                .id("panel-action-output-channel")
                                .debug_selector(|| "panel-action:output-channel".into())
                                .relative()
                                .w(px(width))
                                .min_w(px(100.0 * s))
                                .h(px(ACTION_SIZE * s))
                                .pl(px(8.0 * s))
                                .pr(px(23.0 * s))
                                .py(px(2.0 * s))
                                .rounded(px(PILL_RADIUS * s))
                                .border_1()
                                .border_color(select_border)
                                .bg(select_bg)
                                .text_color(select_fg)
                                .text_size(px(13. * s))
                                .flex_none()
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .when(open_menu_owner.is_none(), |d| d.tooltip(tooltip("Switch Output Channel")))
                                .child(bounds_probe(bounds.clone()))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(label.clone()),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .right(px(5.0 * s))
                                        .top_0()
                                        .bottom_0()
                                        .flex()
                                        .items_center()
                                        .child(icon("chevron-down", 14. * s, select_fg)),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        sync_lsp_output_channels(cx);
                                        let entries = build_output_channel_entries(cx);
                                        this.show_context_menu(
                                            ContextMenu {
                                                at: ev.position,
                                                entries,
                                                above: false,
                                                open_submenu: None,
                                                anchor: Some(MenuAnchor {
                                                    owner: "panel-action-output-channel",
                                                    bounds: bounds.get(),
                                                    align_right: false,
                                                }),
                                            },
                                            cx,
                                        );
                                    }),
                                ),
                        );
                    }
                }
                PanelAction::TerminalLabel => {
                    if let Some((ref glyph, ref title)) = terminal_label {
                        bar = bar.child(
                            div()
                                .id("panel-action-terminal-label")
                                .debug_selector(|| "panel-action:terminal-label".into())
                                .h(px(ACTION_SIZE * s))
                                .px(px(6. * s))
                                .rounded(px(PILL_RADIUS * s))
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(4. * s))
                                .whitespace_nowrap()
                                .cursor_pointer()
                                .text_size(px(13. * s))
                                .text_color(fg)
                                .hover(move |d| d.bg(hover))
                                .tooltip(tooltip("Focus Terminal"))
                                .child(icon(glyph, 16. * s, fg))
                                .child(title.clone())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.run_command("workbench.action.terminal.focus", window, cx);
                                })),
                        );
                    }
                }
                PanelAction::NewTerminalSplit => {
                    let bounds = Rc::new(Cell::new(Bounds::default()));
                    bar = bar.child(
                        div()
                            .flex_none()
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
                                    // `style.css:353-356`: the active background beats hover while the menu is open.
                                    .map(|d| match open_menu_owner {
                                        Some("panel-action-launch-profile") => d.bg(active),
                                        _ => d.hover(move |d| d.bg(hover)),
                                    })
                                    .when(open_menu_owner.is_none(), |d| d.tooltip(tooltip("Launch Profile...")))
                                    .child(bounds_probe(bounds.clone()))
                                    .child(icon("chevron-down", 12. * s, fg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            #[cfg(not(test))]
                                            if this.terminal_settings(cx).use_wsl_profiles {
                                                edoctsur_terminal::refresh_wsl_distros();
                                            }
                                            let (profiles, default_name) = this.terminal_profiles(cx);
                                            let resolved: Vec<_> = profiles.into_iter().filter(|p| p.path.exists()).collect();
                                            let entries = build_terminal_dropdown_entries(&resolved, default_name.as_deref(), cx);
                                            this.show_context_menu(
                                                ContextMenu {
                                                    at: ev.position,
                                                    entries,
                                                    above: false,
                                                    open_submenu: None,
                                                    // `dropdown.ts:238`: left-aligned.
                                                    anchor: Some(MenuAnchor { owner: "panel-action-launch-profile", bounds: bounds.get(), align_right: false }),
                                                },
                                                cx,
                                            );
                                        }),
                                    ),
                            ),
                    );
                }
                PanelAction::SplitTerminal => {
                    bar = bar.child(icon_action(
                        "panel-action-split-terminal",
                        "Split Terminal",
                        "split-horizontal",
                        "workbench.action.terminal.split",
                        cx,
                    ));
                }
                PanelAction::KillTerminal => {
                    bar = bar.child(icon_action(
                        "panel-action-kill-terminal",
                        "Kill Terminal",
                        "trash",
                        "workbench.action.terminal.kill",
                        cx,
                    ));
                }
                PanelAction::Maximize | PanelAction::Hide => {}
            }
        }

        // Code-OSS `toolbar.ts:719-727`: overflow "..." ("More Actions...") lists hidden primary
        // actions in original order, then a separator and any secondary actions.
        let (max_label, max_icon) = if self.layout.panel_maximized {
            ("Restore Panel", "screen-normal")
        } else {
            ("Maximize Panel", "screen-full")
        };
        if show_more {
            let hidden = hidden_actions.to_vec();
            let include_terminal_secondary = self.panel_tab == 3;
            let bounds = Rc::new(Cell::new(Bounds::default()));
            bar = bar.child(
                div()
                    .id("panel-action-more")
                    .debug_selector(|| "panel-action:More Actions...".into())
                    .size(px(ACTION_SIZE * s))
                    .rounded(px(PILL_RADIUS * s))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .map(|d| match open_menu_owner {
                        Some("panel-action-more") => d.bg(active),
                        _ => d.hover(move |d| d.bg(hover)),
                    })
                    // `compositePart.ts:426`.
                    .when(open_menu_owner.is_none(), |d| d.tooltip(tooltip("Views and More Actions...")))
                    .child(bounds_probe(bounds.clone()))
                    .child(icon("ellipsis", 16. * s, fg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if hidden.contains(&PanelAction::OutputChannelPicker) {
                                sync_lsp_output_channels(cx);
                            }
                            let mut entries: Vec<MenuEntry> = hidden
                                .iter()
                                .map(|a| {
                                    let (label, command) = match a {
                                        // Code-OSS's overflow shows the channel picker as its "Switch Output" submenu.
                                        PanelAction::OutputChannelPicker => {
                                            return MenuEntry::Submenu {
                                                label: "Switch Output".into(),
                                                entries: build_output_channel_entries(cx),
                                            };
                                        }
                                        PanelAction::TerminalLabel => ("Focus Terminal", "workbench.action.terminal.focus"),
                                        PanelAction::NewTerminalSplit => ("New Terminal", "workbench.action.terminal.new"),
                                        PanelAction::SplitTerminal => ("Split Terminal", "workbench.action.terminal.split"),
                                        PanelAction::KillTerminal => ("Kill Terminal", "workbench.action.terminal.kill"),
                                        PanelAction::Maximize => (max_label, "workbench.action.toggleMaximizedPanel"),
                                        PanelAction::Hide => ("Hide Panel", "workbench.action.togglePanel"),
                                    };
                                    command_entry(label, command, cx)
                                })
                                .collect();
                            if include_terminal_secondary {
                                if !entries.is_empty() {
                                    entries.push(MenuEntry::Separator);
                                }
                                entries.extend(build_terminal_overflow_entries(cx, this.terminal_dictation_in_progress()));
                            }
                            this.show_context_menu(
                                ContextMenu {
                                    at: ev.position,
                                    entries,
                                    above: false,
                                    open_submenu: None,
                                    // `compositePart.ts:516`: right-aligned.
                                    anchor: Some(MenuAnchor { owner: "panel-action-more", bounds: bounds.get(), align_right: true }),
                                },
                                cx,
                            );
                        }),
                    ),
            );
        }

        // Code-OSS `panelPart.ts:88` (`trailingSeparator: true`), `toolbar.ts:318-320`,
        // `actionbar.css:89-97` (`1px x 16px`, `margin: 5px 4px`, `disabledForeground`).
        if (!visible_view.is_empty() || show_more) && !visible_global.is_empty() {
            bar = bar.child(
                div()
                    .debug_selector(|| "panel-actions-separator".into())
                    .flex_none()
                    .w(px(1.0 * s))
                    .h(px(16.0 * s))
                    .mx(px(4.0 * s))
                    .bg(color(cx, "disabledForeground")),
            );
        }

        // Panel's own actions (Code-OSS `panelActions.ts`): Maximize/Restore Panel and Hide Panel.
        for &action in visible_global {
            match action {
                PanelAction::Maximize => {
                    bar = bar.child(icon_action(
                        "panel-action-maximize",
                        max_label,
                        max_icon,
                        "workbench.action.toggleMaximizedPanel",
                        cx,
                    ));
                }
                PanelAction::Hide => {
                    bar = bar.child(icon_action(
                        "panel-action-hide",
                        "Hide Panel",
                        "close",
                        "workbench.action.togglePanel",
                        cx,
                    ));
                }
                _ => {}
            }
        }

        bar.into_any_element()
    }

    fn render_output_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let font = cx.try_global::<EditorFont>().cloned().unwrap_or_default();
        sync_lsp_output_channels(cx);
        let has_channels = cx.try_global::<OutputChannelsGlobal>().is_some();
        let (count, rev) = if let Some(g) = cx.try_global::<OutputChannelsGlobal>() {
            let channels = g.0.read(cx);
            (channels.lines(channels.active_id()).len(), channels.rev())
        } else {
            cx.try_global::<LanguageServersGlobal>()
                .map(|g| {
                    let s = g.0.read(cx);
                    (s.output_lines().len(), s.output_rev())
                })
                .unwrap_or((0, 0))
        };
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
                        if has_channels {
                            let Some(g) = cx.try_global::<OutputChannelsGlobal>() else {
                                return Vec::new();
                            };
                            let channels = g.0.read(cx);
                            let lines = channels.lines(channels.active_id());
                            return range
                                .filter_map(|i| {
                                    let text = lines.get(i)?;
                                    Some(
                                        div()
                                            .h(px(font.line_height))
                                            .px(px(12. * s))
                                            .flex()
                                            .items_center()
                                            .font(font.font.clone())
                                            .text_size(px(font.size))
                                            .whitespace_nowrap()
                                            .child(text.clone())
                                            .into_any_element(),
                                    )
                                })
                                .collect::<Vec<_>>();
                        }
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
        let inactive_fg = color_or(cx, &["surface.foreground", "foreground"]);
        // Code-OSS `src/vs/base/browser/ui/list/listWidget.ts:953-968` & `style.css:206`.
        let active_fg = color_or(cx, &["list.inactiveSelectionForeground", "surface.foreground", "foreground"]);
        let inactive_icon_fg = color_or(cx, &["icon.foreground", "surface.foreground", "foreground"]);
        let active_icon_fg = color_or(
            cx,
            &["list.inactiveSelectionIconForeground", "icon.foreground", "surface.foreground", "foreground"],
        );
        let active_bg = color(cx, "list.inactiveSelectionBackground");
        let hover_bg = color(cx, "list.hoverBackground");
        let action_hover_bg = color_or(cx, &["toolbar.hoverBackground", "list.hoverBackground"]);
        // Code-OSS `terminalTabsList.ts` & `terminal.css:47,320-328`: active row left bar uses `terminal.tab.activeBorder`.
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
                let hovered = self.hover_terminal_tab == Some(row_idx);
                let row_fg = if active { active_fg } else { inactive_fg };
                let row_icon_fg = if active { active_icon_fg } else { inactive_icon_fg };
                let v = view.read(cx);
                let title = v.title().to_string();
                let glyph = v.icon().to_string();
                let prefix = terminal_tab_prefix(pi, group_len);

                // Code-OSS Modern UI `padding.css:42-47` (4px inset), `roundedCorners.css:48-50` (4px radius),
                // `tabs.css:1155-1158` (8px horizontal padding when text is shown).
                let mut row = div()
                    .id(("terminal-tab", row_idx))
                    .debug_selector(move || format!("terminal-tab:{row_idx}"))
                    .relative()
                    .h(px(TERMINAL_TABS_TAB_HEIGHT * s))
                    .mx(px(4.0 * s))
                    .rounded(px(4.0 * s))
                    .overflow_hidden()
                    .flex_none()
                    .when(!narrow, |d| d.px(px(8.0 * s)))
                    .when(narrow, |d| d.justify_center())
                    .flex()
                    .items_center()
                    .gap(px(4. * s))
                    .cursor_pointer()
                    .text_size(px(13. * s))
                    .text_color(row_fg)
                    .when(active, |d| d.bg(active_bg))
                    .when(!active && hovered, |d| d.bg(hover_bg))
                    .when(active, |d| {
                        d.child(
                            div()
                                .debug_selector(|| "terminal-tab-active".into())
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(px(1.0 * s))
                                .bg(active_border),
                        )
                    })
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        if *over {
                            this.hover_terminal_tab = Some(row_idx);
                        } else if this.hover_terminal_tab == Some(row_idx) {
                            this.hover_terminal_tab = None;
                        }
                        cx.notify();
                    }));

                if !narrow && !prefix.is_empty() {
                    row = row.child(
                        div()
                            .debug_selector(move || format!("terminal-tab-prefix:{row_idx}"))
                            .flex_none()
                            .child(prefix),
                    );
                }

                row = row.child(icon(&glyph, 16. * s, row_icon_fg));

                if !narrow {
                    row = row.child(div().flex_1().min_w_0().truncate().child(title));
                }

                // Code-OSS `src/vs/workbench/contrib/terminal/browser/media/terminal.css:445-488`:
                // inline actions stay hidden (even on the active row) until hovered.
                if show_actions && hovered {
                    row = row
                        .child(
                            div()
                                .id(("terminal-tab-split", row_idx))
                                .debug_selector(move || format!("terminal-tab-split:{row_idx}"))
                                .flex_none()
                                .p(px(2.0 * s))
                                .rounded(px(4.0 * s))
                                .hover(move |d| d.bg(action_hover_bg))
                                .tooltip(tooltip("Split Terminal"))
                                .child(icon("split-horizontal", 16. * s, inactive_icon_fg))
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
                                .p(px(2.0 * s))
                                .rounded(px(4.0 * s))
                                .hover(move |d| d.bg(action_hover_bg))
                                .tooltip(tooltip("Kill Terminal"))
                                .child(icon("trash", 16. * s, inactive_icon_fg))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.hover_terminal_tab = None;
                                    this.close_terminal_pane(gi, pi, true, window, cx);
                                })),
                        );
                }

                row = row
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, _| {
                            // Code-OSS `terminalTabsList.ts`: dragging a terminal tab into the editor area moves it there.
                            this.dragging_terminal_tab = Some(DraggingTerminalTab {
                                group_idx: gi,
                                pane_idx: pi,
                                start: ev.position,
                                current: ev.position,
                                active: false,
                            });
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            // Code-OSS `terminalMenus.ts:595-698` (`MenuId.TerminalTabContext`).
                            let entries = vec![
                                MenuEntry::Action {
                                    label: "Split Terminal".to_string(),
                                    keys: crate::keymap::resolved_keybinding_label(cx, "workbench.action.terminal.split"),
                                    enabled: true,
                                    run: Rc::new(move |wb, window, cx| {
                                        wb.split_terminal_with_profile(None, Some((gi, pi)), window, cx);
                                    }),
                                },
                                MenuEntry::Action {
                                    label: "Move Terminal into Editor Area".to_string(),
                                    keys: crate::keymap::resolved_keybinding_label(cx, "workbench.action.terminal.moveToEditor"),
                                    enabled: true,
                                    run: Rc::new(move |wb, window, cx| {
                                        wb.move_terminal_to_editor(gi, pi, window, cx);
                                    }),
                                },
                                MenuEntry::Separator,
                                MenuEntry::Action {
                                    label: "Kill Terminal".to_string(),
                                    keys: crate::keymap::resolved_keybinding_label(cx, "workbench.action.terminal.kill"),
                                    enabled: true,
                                    run: Rc::new(move |wb, window, cx| {
                                        wb.close_terminal_pane(gi, pi, true, window, cx);
                                    }),
                                },
                            ];
                            this.show_context_menu(
                                ContextMenu {
                                    at: ev.position,
                                    entries,
                                    above: false,
                                    open_submenu: None,
                                    anchor: None,
                                },
                                cx,
                            );
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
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
    fn ctrl_shift_u_toggles_the_output_panel(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(load_dark_2026()));
            cx.set_global(UiScale(1.0));
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("ctrl-shift-u");
        assert!(wb.read_with(vcx, |w, _| w.layout.panel_visible && w.panel_tab == 1), "opens Output");
        vcx.simulate_keystrokes("ctrl-shift-u");
        assert!(wb.read_with(vcx, |w, _| !w.layout.panel_visible), "second press hides the panel");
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

    #[gpui::test]
    fn sash_grips_render_on_top_level_part_sashes(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(load_dark_2026()));
            cx.set_global(UiScale(1.0));
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();

        // Default layout: side bar visible, panel hidden (.nopanel -> no panel sash/grip).
        let side_sash = vcx.debug_bounds("side-sash").expect("side-sash should render");
        let side_grip = vcx.debug_bounds("side-sash-grip").expect("side-sash-grip should render");
        assert!(vcx.debug_bounds("panel-sash").is_none(), "panel-sash absent when panel hidden");
        assert!(vcx.debug_bounds("panel-sash-grip").is_none(), "panel-sash-grip absent when panel hidden");
        // Vertical 3-dot grip: 2px wide, 3*2 + 2*3 = 12px tall, centred in side-sash.
        assert_eq!((f32::from(side_grip.size.width), f32::from(side_grip.size.height)), (2.0, 12.0));
        assert!((f32::from(side_grip.center().x - side_sash.center().x)).abs() < 0.5);
        assert!((f32::from(side_grip.center().y - side_sash.center().y)).abs() < 0.5);

        // Hide side bar, show panel: reveal side-sash stays in the gap beside activity bar,
        // and horizontal panel-sash gets its 3-dot grip (`sashHandles.css:81-86`).
        wb.update_in(vcx, |wb, window, cx| {
            wb.run_command("workbench.action.toggleSidebarVisibility", window, cx);
            wb.run_command("workbench.action.togglePanel", window, cx);
        });
        vcx.run_until_parked();

        let hidden_side_sash = vcx.debug_bounds("side-sash").expect("reveal side-sash stays visible beside activity bar");
        let hidden_side_grip = vcx.debug_bounds("side-sash-grip").expect("reveal side-sash keeps grip");
        assert!(f32::from(hidden_side_sash.origin.x) < f32::from(side_sash.origin.x), "side-sash moves next to activity bar");
        assert_eq!((f32::from(hidden_side_grip.size.width), f32::from(hidden_side_grip.size.height)), (2.0, 12.0));

        let panel_sash = vcx.debug_bounds("panel-sash").expect("panel-sash should render");
        let panel_grip = vcx.debug_bounds("panel-sash-grip").expect("panel-sash-grip should render");
        // Horizontal 3-dot grip: 12px wide, 2px tall, centred in panel-sash.
        assert_eq!((f32::from(panel_grip.size.width), f32::from(panel_grip.size.height)), (12.0, 2.0));
        assert!((f32::from(panel_grip.center().x - panel_sash.center().x)).abs() < 0.5);
        assert!((f32::from(panel_grip.center().y - panel_sash.center().y)).abs() < 0.5);
    }

    #[test]
    fn visible_panel_tabs_keeps_active_and_hides_tail_first() {
        let widths = [80.0, 60.0, 110.0, 70.0, 50.0];
        // Wide enough for all 5 tabs (370): no overflow.
        assert_eq!(visible_panel_tabs(&widths, 0, 400.0, TAB_OVERFLOW_ACTION_SIZE), vec![0, 1, 2, 3, 4]);
        // Active tab 0, limit 190: fits 0 (80) + 1 (60) + overflow (44) = 184 <= 190; hides 2, 3, 4.
        assert_eq!(visible_panel_tabs(&widths, 0, 190.0, TAB_OVERFLOW_ACTION_SIZE), vec![0, 1]);
        // Active tab 3 ("Terminal"), limit 260: 0 (80) + 1 (60) + 3 (70) + overflow (44) = 254 <= 260.
        assert_eq!(visible_panel_tabs(&widths, 3, 260.0, TAB_OVERFLOW_ACTION_SIZE), vec![0, 1, 3]);
        // Active tab 3 ("Terminal"), limit 120: only active tab (70) + overflow (44) = 114 <= 120.
        assert_eq!(visible_panel_tabs(&widths, 3, 120.0, TAB_OVERFLOW_ACTION_SIZE), vec![3]);
        // Narrow (~100px, e.g. ~430px panel at 1.25x): active tab (70) + overflow (44) = 114 > 100 ->
        // pops even the active tab so only "..." remains (`compositeBar.ts:575-579`).
        assert_eq!(visible_panel_tabs(&widths, 3, 100.0, TAB_OVERFLOW_ACTION_SIZE), Vec::<usize>::new());
        // At MIN_COMPOSITE_BAR_WIDTH (50): hides all tabs so only "..." remains.
        assert_eq!(visible_panel_tabs(&widths, 3, MIN_COMPOSITE_BAR_WIDTH, TAB_OVERFLOW_ACTION_SIZE), Vec::<usize>::new());
    }

    #[test]
    fn fit_panel_actions_hides_view_actions_from_end_before_global() {
        let view = [60.0, 36.0, 22.0, 22.0];
        let global = [22.0, 22.0];
        // Wide: 4 view + more + sep (9) + 2 global = 60+36+22+22+22+9+22+22 + 7*4 = 243.
        assert_eq!(
            fit_panel_actions(&view, &global, true, 300.0, ACTION_SIZE, SEPARATOR_WIDTH, ACTION_GAP),
            (4, 2, true, 243.0)
        );
        // Narrow to 200: drops Kill (22+4) and Split (22+4) from view actions, keeps label + New + More + sep + Max + Hide (191).
        assert_eq!(
            fit_panel_actions(&view, &global, true, 200.0, ACTION_SIZE, SEPARATOR_WIDTH, ACTION_GAP),
            (2, 2, true, 191.0)
        );
        // Non-terminal tab wide: no More button and no separator (22 + 4 + 22 = 48).
        assert_eq!(
            fit_panel_actions(&[], &global, false, 100.0, ACTION_SIZE, SEPARATOR_WIDTH, ACTION_GAP),
            (0, 2, false, 48.0)
        );
        // Non-terminal tab ultra-narrow (40): hides Hide and Max into More (no separator when vis_global == 0).
        assert_eq!(
            fit_panel_actions(&[], &global, false, 40.0, ACTION_SIZE, SEPARATOR_WIDTH, ACTION_GAP),
            (0, 0, true, 22.0)
        );
    }
}
