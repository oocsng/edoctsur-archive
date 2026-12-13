//! The tab strip and the area under it (Modern UI "connected" editor tabs).
use super::TabContent;
use super::model::TabInfo;
use crate::app::{Workbench, at};
use crate::colors::{color, color_or, hsla, mix_srgb, rgba_or};
use crate::file_icons;
use crate::icons::icon;
use crate::layout::*;
use crate::scale::ui_scale;
use edoctsur_theme::Rgba;
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, PathBuilder, Pixels, StatefulInteractiveElement, Styled, Window, canvas, div,
    point, prelude::*, px, transparent_black,
};
use std::cell::Cell;
use std::rc::Rc;

/// Connected tab strip geometry in logical pixels at a given UI scale.
/// Every paint path and layout/hit-test box reads its sizes from here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TabGeometry {
    /// Total strip height: 31px (`--modern-ui-connected-tab-row-height`) + 1px (`padding-bottom`).
    pub height: f32,
    /// Left horizontal padding (`--vscode-spacing-size60`, file icons enabled).
    pub padding_left: f32,
    /// Right inset from close button to tab edge (`--modern-ui-connected-tab-action-inset`: `(31 - (-1) + 1 - 20) / 2`).
    pub padding_right: f32,
    /// Gap between tab label and 20px close button (`--modern-ui-tab-action-padding` 30.5 - 20 - 6.5).
    pub label_action_gap: f32,
    /// Gap between file icon and tab label.
    pub icon_label_gap: f32,
    /// Action button square size (`--vscode-spacing-size200`).
    pub action_size: f32,
    /// Action button hover corner radius (`--vscode-cornerRadius-small`).
    pub action_radius: f32,
    /// Active tab top corner radius (`--modern-ui-connected-tab-cap-radius`: `6 + 1`).
    pub cap_radius: f32,
    /// Concave shoulder radius (`--modern-ui-connected-tab-shoulder-radius`: `6 + 1`).
    pub shoulder_radius: f32,
    /// Connected stroke and strip separator thickness (`--vscode-strokeThickness`).
    pub stroke: f32,
    /// Horizontal inset on hovered inactive tab fill (`--vscode-spacing-size20`).
    pub inactive_hover_inset_x: f32,
    /// Corner radius on hovered inactive tab fill (`--vscode-cornerRadius-small`).
    pub inactive_hover_radius: f32,
    /// Height of divider between adjacent inactive tabs (`--vscode-spacing-size160`).
    pub divider_height: f32,
    /// Trailing space reserved after the last tab for its right shoulder (`shoulder_radius + stroke`).
    pub trailing_margin: f32,
    /// Tab label font size (`--vscode-fontSize-body1`).
    pub font_size: f32,
}

impl TabGeometry {
    pub(crate) fn at(scale: f32) -> Self {
        Self {
            height: TAB_HEIGHT * scale,
            padding_left: 6.0 * scale,
            padding_right: 6.5 * scale,
            label_action_gap: 4.0 * scale,
            icon_label_gap: 6.0 * scale,
            action_size: 20.0 * scale,
            action_radius: 4.0 * scale,
            cap_radius: 7.0 * scale,
            shoulder_radius: 7.0 * scale,
            // A hairline stays one device pixel at every scale, like the card borders.
            stroke: 1.0,
            inactive_hover_inset_x: 2.0 * scale,
            inactive_hover_radius: 4.0 * scale,
            divider_height: 16.0 * scale,
            trailing_margin: 8.0 * scale,
            font_size: 13.0 * scale,
        }
    }

    /// Total reserved right padding from label end to tab right edge (`--modern-ui-tab-action-padding`).
    #[cfg(test)]
    pub(crate) fn action_padding(&self) -> f32 {
        self.label_action_gap + self.action_size + self.padding_right
    }
}

/// Theme colours for the connected tab strip, resolved with the CSS `var()` fallback chain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TabPalette {
    pub strip_bg: Hsla,
    pub active_bg: Hsla,
    pub active_border_top: Option<Hsla>,
    pub border: Hsla,
    pub divider: Hsla,
    pub inactive_hover_bg: Hsla,
    pub active_fg: Hsla,
    pub inactive_fg: Hsla,
    pub inactive_hover_fg: Hsla,
    pub action_hover_bg: Hsla,
}

impl TabPalette {
    pub(crate) fn resolve(cx: &App) -> Self {
        let editor_rgba = rgba_or(cx, &["editor.background"]).unwrap_or(Rgba { r: 0x1e, g: 0x1e, b: 0x1e, a: 255 });
        let raw_strip = rgba_or(cx, &["editorGroupHeader.connectedTabsBackground", "editorGroupHeader.tabsBackground", "editor.background"]).unwrap_or(editor_rgba);
        // Flatten any translucent strip colour over editor.background, matching VS Code's connected strip derivation.
        let strip_rgba = mix_srgb(raw_strip, editor_rgba, 1.0);
        let fg_rgba = rgba_or(cx, &["foreground"]).unwrap_or(Rgba { r: 0xcc, g: 0xcc, b: 0xcc, a: 255 });
        let inactive_hover_bg = hsla(mix_srgb(fg_rgba, strip_rgba, 0.06));
        Self {
            strip_bg: hsla(strip_rgba),
            active_bg: color(cx, "editor.background"),
            active_border_top: None,
            border: color_or(cx, &["editorGroupHeader.tabsBorder", "tab.border", "editor.background"]),
            divider: rgba_or(cx, &["tab.divider"]).map_or_else(transparent_black, hsla),
            inactive_hover_bg,
            active_fg: color_or(cx, &["modernEditorTab.activeForeground", "tab.activeForeground"]),
            inactive_fg: color_or(cx, &["tab.inactiveForeground", "foreground"]),
            inactive_hover_fg: color_or(cx, &["modernEditorTab.hoverForeground", "tab.activeForeground"]),
            action_hover_bg: rgba_or(cx, &["toolbar.hoverBackground"]).map_or_else(transparent_black, hsla),
        }
    }
}

/// Paints the active connected tab fill (extending to the strip bottom over the separator), its left concave
/// shoulder (unless first), and the side/cap strokes without a top border line.
fn paint_active_tab_body(bounds: Bounds<Pixels>, is_first: bool, geom: TabGeometry, palette: TabPalette, window: &mut Window) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let stroke = geom.stroke;
    let hw = stroke * 0.5;
    let shoulder_r = geom.shoulder_radius.min(h * 0.5).min(w * 0.5);
    let cap_r = geom.cap_radius.min(h * 0.5).min(w * 0.5);
    let r_arc = (shoulder_r - hw).max(0.0);
    let cap_arc = (cap_r - hw).max(0.0);
    let inner_r = (shoulder_r - stroke).max(0.0);
    let cap_inner = (cap_r - stroke).max(0.0);

    let left = f32::from(bounds.origin.x);
    let right = f32::from(bounds.right());
    let top = f32::from(bounds.origin.y);
    let bottom = f32::from(bounds.bottom());
    let x_l = left + hw;
    let x_r = right - hw;
    let y_bot = bottom - hw;

    // 1. Active tab fill (+ left shoulder when not first) as one closed path so there is no hairline seam.
    let mut fill = PathBuilder::fill();
    if is_first {
        fill.move_to(point(px(left), px(bottom)));
        fill.line_to(point(px(left), px(top)));
        fill.line_to(point(px(right - cap_r), px(top)));
        fill.line_to(point(px(right - cap_r), px(top - hw)));
    } else {
        fill.move_to(point(px(left - inner_r), px(bottom)));
        fill.line_to(point(px(left - inner_r), px(y_bot)));
        fill.arc_to(point(px(r_arc), px(r_arc)), px(0.0), false, false, point(px(x_l), px(bottom - shoulder_r)));
        fill.line_to(point(px(x_l), px(top + cap_inner)));
        fill.arc_to(point(px(cap_arc), px(cap_arc)), px(0.0), false, true, point(px(left + cap_r), px(top - hw)));
        fill.line_to(point(px(right - cap_r), px(top - hw)));
    }
    fill.arc_to(point(px(cap_arc), px(cap_arc)), px(0.0), false, true, point(px(x_r), px(top + cap_inner)));
    fill.line_to(point(px(x_r), px(bottom)));
    fill.close();
    if let Ok(path) = fill.build() {
        window.paint_path(path, palette.active_bg);
    }

    // 2. Left shoulder + left edge + top-left cap stroke (omitted for the first tab, which hugs the card frame).
    if !is_first {
        let mut left_edge = PathBuilder::stroke(px(stroke));
        left_edge.move_to(point(px(left - inner_r), px(y_bot)));
        left_edge.arc_to(point(px(r_arc), px(r_arc)), px(0.0), false, false, point(px(x_l), px(bottom - shoulder_r)));
        left_edge.line_to(point(px(x_l), px(top + cap_inner)));
        left_edge.arc_to(point(px(cap_arc), px(cap_arc)), px(0.0), false, true, point(px(left + cap_r), px(top - hw)));
        if let Ok(path) = left_edge.build() {
            window.paint_path(path, palette.border);
        }
    }

    // 3. Top-right cap + right edge down to the right shoulder tangent (right shoulder paints after sibling tabs).
    let mut right_edge = PathBuilder::stroke(px(stroke));
    right_edge.move_to(point(px(right - cap_r), px(top - hw)));
    right_edge.arc_to(point(px(cap_arc), px(cap_arc)), px(0.0), false, true, point(px(x_r), px(top + cap_inner)));
    right_edge.line_to(point(px(x_r), px(bottom - shoulder_r)));
    if let Ok(path) = right_edge.build() {
        window.paint_path(path, palette.border);
    }
}

/// Paints the active tab's right concave shoulder above sibling tabs so it overlaps any hovered neighbour cleanly.
fn paint_right_shoulder(bounds: Bounds<Pixels>, geom: TabGeometry, palette: TabPalette, window: &mut Window) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let stroke = geom.stroke;
    let hw = stroke * 0.5;
    let shoulder_r = geom.shoulder_radius.min(h * 0.5).min(w * 0.5);
    let r_arc = (shoulder_r - hw).max(0.0);
    let inner_r = (shoulder_r - stroke).max(0.0);

    let right = f32::from(bounds.right());
    let bottom = f32::from(bounds.bottom());
    let x_r = right - hw;
    let y_bot = bottom - hw;

    let mut fill = PathBuilder::fill();
    fill.move_to(point(px(x_r - hw), px(bottom - shoulder_r)));
    fill.line_to(point(px(x_r), px(bottom - shoulder_r)));
    fill.arc_to(point(px(r_arc), px(r_arc)), px(0.0), false, false, point(px(right + inner_r), px(y_bot)));
    fill.line_to(point(px(right + inner_r), px(bottom)));
    fill.line_to(point(px(x_r - hw), px(bottom)));
    fill.close();
    if let Ok(path) = fill.build() {
        window.paint_path(path, palette.active_bg);
    }

    let mut edge = PathBuilder::stroke(px(stroke));
    edge.move_to(point(px(x_r), px(bottom - shoulder_r)));
    edge.arc_to(point(px(r_arc), px(r_arc)), px(0.0), false, false, point(px(right + inner_r), px(y_bot)));
    if let Ok(path) = edge.build() {
        window.paint_path(path, palette.border);
    }
}

fn tab_codicon(content: &TabContent, cx: &App) -> Option<String> {
    match content {
        // codicons.json lacks `settings-editor-label-icon`, so fall back to `settings`.
        TabContent::Settings(_) => Some("settings".to_string()),
        TabContent::Keybindings(_) => Some("keyboard".to_string()),
        TabContent::Extension(_) | TabContent::RunningExtensions => Some("extensions".to_string()),
        // Code-OSS `terminalEditorInput.ts:198-203`: terminal editor tab uses the instance's icon.
        TabContent::Terminal(v) => {
            let name = v.read(cx).icon();
            Some(if name.is_empty() { "terminal".to_string() } else { name.to_string() })
        }
        TabContent::Text(_) | TabContent::Notice { .. } => None,
    }
}

impl Workbench {
    pub(crate) fn render_editor_area(&mut self, r: Rect, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let geom = TabGeometry::at(s);
        let palette = TabPalette::resolve(cx);
        let tabs: Vec<TabInfo> = self.area.model.tabs().to_vec();
        let active_id = self.area.model.active();
        let active_content = active_id.and_then(|id| self.area.content.get(&id));
        let is_running_tab = matches!(active_content, Some(TabContent::RunningExtensions));
        let open_json_cmd = match active_content {
            Some(TabContent::Settings(_)) => Some(("editor-action-open-settings-json", "workbench.action.openSettingsJson")),
            Some(TabContent::Keybindings(_)) => Some(("editor-action-open-keybindings-json", "workbench.action.openGlobalKeybindingsFile")),
            _ => None,
        };
        let body = match active_content {
            Some(TabContent::Text(v)) => div()
                .size_full()
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                        this.open_editor_context_menu(ev.position, window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(v.clone())
                .into_any_element(),
            Some(TabContent::Settings(ed)) => div().size_full().child(ed.clone()).into_any_element(),
            Some(TabContent::Keybindings(ed)) => div().size_full().child(ed.clone()).into_any_element(),
            Some(TabContent::Terminal(v)) => div().size_full().child(v.clone()).into_any_element(),
            Some(TabContent::Extension(id)) => {
                let id = id.clone();
                self.render_extension_editor(&id, r.w / s, cx)
            }
            Some(TabContent::RunningExtensions) => self.render_running_extensions(cx),
            Some(TabContent::Notice { message, .. }) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .px(px(20. * s))
                .text_color(color(cx, "editor.foreground"))
                .child(message.clone())
                .into_any_element(),
            None => div().into_any_element(),
        };
        let inner_r = (CARD_RADIUS * s - 1.0).max(0.0);
        let active_bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::new(Cell::new(None));
        let mut tab_els = Vec::with_capacity(tabs.len());
        for (i, t) in tabs.iter().enumerate() {
            let prev_active = i > 0 && active_id == Some(tabs[i - 1].id);
            let is_last = i + 1 == tabs.len();
            tab_els.push(self.render_tab(t, i, prev_active, is_last, geom, palette, active_bounds.clone(), cx));
        }
        // Code-OSS `auxiliaryEditorPart.ts:378-382`: compact auxiliary windows enforce `showTabs: 'none'`.
        let show_tabs = !tabs.is_empty() && !(self.auxiliary && self.auxiliary_compact);
        let strip = show_tabs.then(|| {
            let shoulder_overlay = {
                let active_bounds = active_bounds.clone();
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        if let Some(bounds) = active_bounds.get() {
                            paint_right_shoulder(bounds, geom, palette, window);
                        }
                    },
                )
                .absolute()
                .inset_0()
            };
            let open_json_action = open_json_cmd.map(|(sel, cmd)| {
                let hover_bg = palette.action_hover_bg;
                let fg = palette.active_fg;
                div()
                    .id(sel)
                    .debug_selector(move || sel.into())
                    .ml_auto()
                    .mr(px(6.0 * s))
                    .my_auto()
                    .w(px(22.0 * s))
                    .h(px(22.0 * s))
                    .rounded(px(geom.action_radius))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |st| st.bg(hover_bg))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_command(cmd, window, cx);
                    }))
                    .child(icon("go-to-file", 16.0 * s, fg))
            });
            let running_actions = is_running_tab.then(|| {
                div()
                    .ml_auto()
                    .mr(px(6.0 * s))
                    .my_auto()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(2.0 * s))
                    .children(self.render_running_extensions_title_actions(
                        s,
                        palette.active_fg,
                        palette.action_hover_bg,
                        cx,
                    ))
            });
            div()
                .id("tabs")
                .debug_selector(|| "tab-strip".into())
                .relative()
                .h(px(geom.height))
                .flex_none()
                .flex()
                .overflow_hidden()
                .rounded_t(px(inner_r))
                .bg(palette.strip_bg)
                // Paint the strip separator before tabs so the active tab and its shoulders paint cleanly over it.
                .child(div().absolute().left_0().right_0().bottom_0().h(px(geom.stroke)).bg(palette.border))
                .children(tab_els)
                .child(shoulder_overlay)
                .children(open_json_action)
                .children(running_actions)
        });
        at(r)
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(!self.auxiliary, |d| d.rounded(px(CARD_RADIUS * s)).border_1().border_color(color(cx, "editor.border")))
            .bg(color(cx, "editor.background"))
            .children(strip)
            .child(div().flex_1().min_h_0().child(body))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tab(
        &self,
        t: &TabInfo,
        index: usize,
        prev_active: bool,
        is_last: bool,
        geom: TabGeometry,
        palette: TabPalette,
        active_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = ui_scale(cx);
        let id = t.id;
        let is_first = index == 0;
        let active = self.area.model.active() == Some(id);
        let hovered = self.area.hover_tab == Some(id);
        let fg = if active {
            palette.active_fg
        } else if hovered {
            palette.inactive_hover_fg
        } else {
            palette.inactive_fg
        };
        // The close button: shown on the active tab and under the pointer; a dirty tab shows a dot until hovered.
        let glyph = match (t.dirty, hovered) {
            (true, false) => Some("circle-filled"),
            _ if active || hovered => Some("close"),
            _ => None,
        };
        let tab_icon = self
            .area
            .content
            .get(&id)
            .and_then(|c| tab_codicon(c, cx))
            .map(|name| icon(&name, file_icons::ICON_SLOT * s, fg).flex_none().into_any_element())
            .or_else(|| t.path.is_some().then(|| file_icons::file_icon(cx, &t.title, fg)).flatten());
        let is_terminal_tab = matches!(self.area.content.get(&id), Some(TabContent::Terminal(_)));
        let show_divider = !is_first && !active && !prev_active;
        let action_hover_bg = palette.action_hover_bg;

        let active_bg_layer = active.then(|| {
            canvas(
                move |bounds, _, _| {
                    active_bounds.set(Some(bounds));
                },
                move |bounds, _, window, _| {
                    paint_active_tab_body(bounds, is_first, geom, palette, window);
                },
            )
            .absolute()
            .inset_0()
        });

        let inactive_hover_layer = (!active && hovered).then(|| {
            div()
                .absolute()
                .top_0()
                .bottom(px(geom.stroke))
                .left(px(geom.inactive_hover_inset_x))
                .right(px(geom.inactive_hover_inset_x))
                .rounded(px(geom.inactive_hover_radius))
                .bg(palette.inactive_hover_bg)
        });

        let divider_layer = show_divider.then(|| {
            let y = ((geom.height - geom.stroke - geom.divider_height) * 0.5).max(0.0);
            div().absolute().left_0().top(px(y)).w(px(geom.stroke)).h(px(geom.divider_height)).bg(palette.divider)
        });

        div()
            .id(("tab", id as usize))
            .relative()
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .pl(px(geom.padding_left))
            .pr(px(geom.padding_right))
            .pb(px(geom.stroke))
            .when(is_last, |d| d.mr(px(geom.trailing_margin)))
            .text_color(fg)
            .text_size(px(geom.font_size))
            .children(active_bg_layer)
            .children(inactive_hover_layer)
            .children(divider_layer)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(geom.icon_label_gap))
                    .children(tab_icon)
                    .child(div().when(t.preview, |d| d.italic()).child(t.title.clone())),
            )
            .child(
                div()
                    .id(("tab-close", id as usize))
                    .debug_selector(move || format!("tab-close:{index}"))
                    .ml(px(geom.label_action_gap))
                    .w(px(geom.action_size))
                    .h(px(geom.action_size))
                    .rounded(px(geom.action_radius))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(glyph.is_some(), |d| d.hover(move |style| style.bg(action_hover_bg)))
                    .children(glyph.map(|g| icon(g, 16. * s, fg)))
                    // keep the tab itself from also seeing this press as the start of a click
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| this.close_tab(id, window, cx))),
            )
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over {
                    this.area.hover_tab = Some(id);
                } else if this.area.hover_tab == Some(id) {
                    this.area.hover_tab = None;
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, window, cx| this.close_tab(id, window, cx)))
            .when(is_terminal_tab, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        // Code-OSS `terminalMenus.ts:702-709` (`MenuId.EditorTitleContext`).
                        let entries = vec![
                            crate::context_menu::MenuEntry::Action {
                                label: "Move Terminal into Panel".to_string(),
                                keys: crate::keymap::resolved_keybinding_label(cx, "workbench.action.terminal.moveToTerminalPanel"),
                                enabled: true,
                                run: Rc::new(move |wb, window, cx| {
                                    wb.move_terminal_tab_to_panel(id, window, cx);
                                }),
                            },
                            crate::context_menu::MenuEntry::Separator,
                            crate::context_menu::MenuEntry::Action {
                                label: "Close".to_string(),
                                keys: crate::keymap::resolved_keybinding_label(cx, "workbench.action.closeActiveEditor"),
                                enabled: true,
                                run: Rc::new(move |wb, window, cx| {
                                    wb.close_tab(id, window, cx);
                                }),
                            },
                        ];
                        this.show_context_menu(
                            crate::context_menu::ContextMenu {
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
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.area.model.activate(id);
                if ev.click_count() >= 2 {
                    this.area.model.pin(id);
                }
                this.tabs_changed(true, window, cx);
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::scale::UiScale;
    use edoctsur_theme::Theme;
    use gpui::{Modifiers, TestAppContext, point};

    fn load_dark_2026() -> Theme {
        Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap()
    }

    #[gpui::test]
    fn active_tab_has_no_top_border_uses_editor_bg_and_strip_uses_connected_tint(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "two\n").unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(load_dark_2026())));

        let (palette, editor_bg, connected_strip_bg, classic_strip_bg) = cx.update(|cx| {
            (
                TabPalette::resolve(cx),
                color(cx, "editor.background"),
                color(cx, "editorGroupHeader.connectedTabsBackground"),
                color(cx, "editorGroupHeader.tabsBackground"),
            )
        });
        assert_eq!(palette.active_border_top, None, "connected active tab must not have a top border");
        assert_eq!(palette.active_bg, editor_bg, "connected active tab must use editor.background");
        assert_eq!(palette.strip_bg, connected_strip_bg, "strip must use editorGroupHeader.connectedTabsBackground");
        assert_ne!(palette.strip_bg, editor_bg, "strip tint must differ from editor.background");
        assert_ne!(palette.strip_bg, classic_strip_bg, "Dark 2026 connected strip tint must differ from classic tabsBackground");

        let (_wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(None, window, cx);
            wb.open_path(dir.path().join("a.txt"), false, window, cx);
            wb.open_path(dir.path().join("b.txt"), false, window, cx);
            wb
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("tab-strip").is_some(), "tab strip should render when tabs are open");
        assert!(vcx.debug_bounds("tab-top-border").is_none(), "active tab must not render a top border element");
    }

    #[test]
    fn connected_tab_geometry_scales_at_1_and_1_5() {
        for s in [1.0_f32, 1.5_f32] {
            let g = TabGeometry::at(s);
            assert_eq!(g.height, 32.0 * s);
            assert_eq!(g.padding_left, 6.0 * s);
            assert_eq!(g.padding_right, 6.5 * s);
            assert_eq!(g.action_padding(), 30.5 * s);
            assert_eq!(g.shoulder_radius, 7.0 * s);
            assert_eq!(g.cap_radius, 7.0 * s);
            assert_eq!(g.stroke, 1.0);
            assert_eq!(g.trailing_margin, 8.0 * s);
        }
    }

    #[gpui::test]
    fn tab_strip_height_and_hit_testing_work_at_scale_1_and_1_5(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("first.txt"), "one\n").unwrap();
        std::fs::write(dir.path().join("second.txt"), "two\n").unwrap();
        for s in [1.0_f32, 1.5_f32] {
            cx.update(|cx| {
                cx.set_global(ThemeGlobal(load_dark_2026()));
                cx.set_global(UiScale(s));
            });
            let (wb, vcx) = cx.add_window_view(|window, cx| {
                let mut wb = Workbench::new(None, window, cx);
                wb.open_path(dir.path().join("first.txt"), false, window, cx);
                wb.open_path(dir.path().join("second.txt"), false, window, cx);
                wb
            });
            vcx.run_until_parked();
            let first_id = wb.read_with(vcx, |wb, _| wb.area.model.tabs()[0].id);

            let strip = vcx.debug_bounds("tab-strip").expect("tab strip should be laid out");
            assert_eq!(f32::from(strip.size.height), 32.0 * s);

            // Click the first (inactive) tab near its left side to activate it.
            let click_first = point(strip.origin.x + px(20.0 * s), strip.origin.y + px(16.0 * s));
            vcx.simulate_click(click_first, Modifiers::none());
            vcx.run_until_parked();
            assert_eq!(wb.read_with(vcx, |wb, _| wb.area.model.active()), Some(first_id));

            // Click the second tab's close button to verify close hit testing.
            let second_bounds = vcx.debug_bounds("tab-close:1").expect("close button should be laid out");
            let close_center = second_bounds.center();
            vcx.simulate_click(close_center, Modifiers::none());
            vcx.run_until_parked();
            assert_eq!(wb.read_with(vcx, |wb, _| wb.area.model.tabs().len()), 1);
        }
    }

    #[gpui::test]
    fn settings_and_keybindings_tab_icons(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(ThemeGlobal(load_dark_2026())));
        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(None, window, cx);
            wb.run_command("workbench.action.openSettings", window, cx);
            wb.run_command("workbench.action.openGlobalKeybindings", window, cx);
            wb
        });
        vcx.run_until_parked();
        wb.read_with(vcx, |wb, cx| {
            let tabs = wb.area.model.tabs();
            assert_eq!(tabs.len(), 2);
            let settings_icon = tab_codicon(&wb.area.content[&tabs[0].id], cx);
            let kb_icon = tab_codicon(&wb.area.content[&tabs[1].id], cx);
            assert_eq!(settings_icon.as_deref(), Some("settings"));
            assert_eq!(kb_icon.as_deref(), Some("keyboard"));
            assert!(crate::icons::codepoint(settings_icon.as_deref().unwrap()).is_some());
            assert!(crate::icons::codepoint(kb_icon.as_deref().unwrap()).is_some());
        });
    }
}
