use crate::app::{Workbench, at};
use crate::colors::{color, color_or};
use crate::editor_view::EditorFont;
use crate::find_widget::tooltip;
use crate::icons::icon;
use crate::layout::*;
use crate::lsp::LanguageServersGlobal;
use crate::scale::ui_scale;
use gpui::{AnyElement, Context, InteractiveElement, IntoElement, ParentElement, ScrollStrategy, StatefulInteractiveElement, Styled, div, prelude::*, px, uniform_list};
use std::ops::Range;

const TABS: &[&str] = &["Problems", "Output", "Debug Console", "Terminal", "Ports"];
const PILL_HEIGHT: f32 = 24.0;
const PILL_INSET_X: f32 = 2.0;
const PILL_PADDING_X: f32 = 8.0;
const PILL_RADIUS: f32 = 4.0;
/// Code-OSS `TerminalTabsListSizes`: default width and row height.
const TERMINAL_TABS_WIDTH: f32 = 120.0;
const TERMINAL_TAB_HEIGHT: f32 = 22.0;
const ACTION_SIZE: f32 = 22.0;

impl Workbench {
    pub(crate) fn render_panel(&mut self, r: Rect, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let active_bg = color(cx, "modernTab.activeBackground");
        let active_fg = color_or(cx, &["modernTab.activeForeground", "panelTitle.activeForeground"]);
        let hover_bg = color(cx, "modernTab.hoverBackground");
        let hover_fg = color_or(cx, &["modernTab.hoverForeground", "panelTitle.activeForeground"]);
        let inactive_fg = color(cx, "panelTitle.inactiveForeground");
        let tabs = TABS.iter().enumerate().map(|(i, name)| {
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
        });
        let tabs: Vec<_> = tabs.collect();
        let terminal_actions = (self.panel_tab == 3).then(|| {
            let fg = color_or(cx, &["surface.foreground", "foreground"]);
            let hover = color(cx, "toolbar.hoverBackground");
            let action = |label: &'static str, glyph: &'static str, command: &'static str, cx: &mut Context<Self>| {
                div()
                    .id(label)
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
            div()
                .ml_auto()
                .flex()
                .items_center()
                .gap(px(4. * s))
                .child(action("New Terminal", "add", "workbench.action.terminal.new", cx))
                .child(action("Kill Terminal", "trash", "workbench.action.terminal.kill", cx))
        });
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
                    .children(terminal_actions),
            )
            .when(self.panel_tab == 0, |d| d.child(self.render_problems_tab(cx)))
            .when(self.panel_tab == 1, |d| d.child(self.render_output_tab(cx)))
            .when(self.panel_tab == 3, |d| d.child(self.render_terminal_tab(cx)))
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
        let active = self.terminals.list.get(self.terminals.active).cloned();
        div()
            .debug_selector(|| "panel-terminal".into())
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .child(div().flex_1().min_w_0().h_full().flex().flex_col().children(active))
            // Code-OSS `terminal.integrated.tabs.hideCondition`: "singleTerminal".
            .children((self.terminals.list.len() > 1).then(|| self.render_terminal_tabs(cx)))
            .into_any_element()
    }

    fn render_terminal_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let fg = color_or(cx, &["surface.foreground", "foreground"]);
        let active_bg = color(cx, "list.inactiveSelectionBackground");
        let hover_bg = color(cx, "list.hoverBackground");
        let rows: Vec<_> = self
            .terminals
            .list
            .iter()
            .enumerate()
            .map(|(i, view)| {
                let active = self.terminals.active == i;
                let title = view.read(cx).title().to_string();
                div()
                    .id(("terminal-tab", i))
                    .debug_selector(move || format!("terminal-tab:{i}"))
                    .group("terminal-tab")
                    .relative()
                    .h(px(TERMINAL_TAB_HEIGHT * s))
                    .flex_none()
                    .px(px(8. * s))
                    .flex()
                    .items_center()
                    .gap(px(4. * s))
                    .cursor_pointer()
                    .text_size(px(13. * s))
                    .when(active, |d| d.bg(active_bg))
                    .when(!active, |d| d.hover(move |d| d.bg(hover_bg)))
                    .when(active, |d| d.child(div().debug_selector(|| "terminal-tab-active".into()).absolute().inset_0()))
                    .child(icon("terminal", 16. * s, fg))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(
                        div()
                            .id(("terminal-tab-kill", i))
                            .debug_selector(move || format!("terminal-tab-kill:{i}"))
                            .flex_none()
                            .opacity(0.)
                            .group_hover("terminal-tab", |d| d.opacity(1.))
                            .tooltip(tooltip("Kill Terminal"))
                            .child(icon("trash", 16. * s, fg))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_terminal(i, true, window, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.terminals.active = i;
                        this.focus_terminal(window, cx);
                    }))
            })
            .collect();
        div()
            .id("terminal-tabs")
            .debug_selector(|| "terminal-tabs".into())
            .w(px(TERMINAL_TABS_WIDTH * s))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(color_or(cx, &["panel.border", "surface.border", "widget.border"]))
            .flex()
            .flex_col()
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
                while !wb.terminals.list.is_empty() {
                    wb.kill_terminal(0, cx);
                }
            });
            vcx.run_until_parked();
        }
    }
}
