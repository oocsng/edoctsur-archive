//! Pop-up context menu at a window point or dropped from a toolbar button.
use crate::app::Workbench;
use crate::colors::{color, color_or};
use crate::icons::icon;
use crate::scale::ui_scale;
use gpui::{
    AnyElement, Bounds, Context, Font, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point, Size, StatefulInteractiveElement, Styled,
    TextRun, Window, div, px, relative,
};
use std::rc::Rc;

pub type MenuAction = Rc<dyn Fn(&mut Workbench, &mut Window, &mut Context<Workbench>)>;

pub enum MenuEntry {
    Action { label: String, keys: Option<String>, enabled: bool, run: MenuAction },
    Submenu { label: String, entries: Vec<MenuEntry> },
    Separator,
}

/// Whether a context menu is open, for views that hide tooltips under it: gpui keeps showing
/// a tooltip whose element gets covered after it shows (its TODO in div.rs).
pub struct MenuOpen(pub bool);
impl gpui::Global for MenuOpen {}

pub fn menu_open(cx: &gpui::App) -> bool {
    cx.try_global::<MenuOpen>().is_some_and(|m| m.0)
}

pub struct ContextMenu {
    pub at: Point<Pixels>,
    pub entries: Vec<MenuEntry>,
    pub above: bool,
    pub open_submenu: Option<usize>,
    /// The button the menu drops from; overrides `at` and `above`.
    pub anchor: Option<MenuAnchor>,
}

#[derive(Clone, Copy)]
pub struct MenuAnchor {
    /// Id of the button, which shows its active background while the menu is open.
    pub owner: &'static str,
    pub bounds: Bounds<Pixels>,
    /// Code-OSS `AnchorAlignment.RIGHT`: the menu's right edge lines up with the button's.
    pub align_right: bool,
}

/// One axis of Code-OSS `layout.ts:57-85`. `align` is `LayoutAnchorMode.ALIGN` (else `AVOID`),
/// `before` is `LayoutAnchorPosition.Before`.
fn layout_axis(viewport: f32, view: f32, offset: f32, size: f32, align: bool, before: bool) -> f32 {
    let after_edge = if align { offset } else { offset + size };
    let before_edge = if align { offset + size } else { offset };
    if before {
        if view <= viewport - after_edge {
            after_edge
        } else if view <= before_edge {
            before_edge - view
        } else {
            (viewport - view).max(0.0)
        }
    } else if view <= before_edge {
        before_edge - view
    } else if view <= viewport - after_edge && before_edge < view / 2.0 {
        after_edge
    } else {
        0.0
    }
}

/// Top-left of a menu dropped below `anchor` (Code-OSS `layout.ts:101-130`, vertical axis).
/// `viewport`, `view` are (width, height); `anchor` is (left, top, width, height).
fn anchored_origin(viewport: (f32, f32), view: (f32, f32), anchor: (f32, f32, f32, f32), align_right: bool) -> (f32, f32) {
    let (x, y, w, h) = anchor;
    let top = layout_axis(viewport.1, view.1, y, h, false, true);
    // A menu that overlaps the button vertically has to sit beside it.
    let overlaps = top < y + h && y < top + view.1;
    let left = layout_axis(viewport.0, view.0, x, w, !overlaps, !align_right);
    (left, top)
}

fn menu_width(entries: &[MenuEntry], s: f32, window: &Window) -> f32 {
    let mut font: Font = window.text_style().font();
    font.family = "Segoe UI".into();
    let measure = |text: &str| {
        let run = TextRun { len: text.len(), font: font.clone(), color: gpui::Hsla::default(), background_color: None, underline: None, strikethrough: None };
        f32::from(window.text_system().shape_line(text.to_string().into(), px(13. * s), &[run], None).width).ceil()
    };
    let widest = entries
        .iter()
        .map(|e| match e {
            MenuEntry::Action { label, keys, .. } => measure(label) + keys.as_deref().map_or(0.0, |k| GAP * s + measure(k)),
            MenuEntry::Submenu { label, .. } => measure(label) + (GAP + 14.0) * s,
            MenuEntry::Separator => 0.0,
        })
        .fold(0.0, f32::max);
    (widest + 2.0 * PAD_X * s + 2.0).max(MIN_WIDTH * s)
}

const MIN_WIDTH: f32 = 220.0;
const ROW_HEIGHT: f32 = 26.0;
const PAD_X: f32 = 26.0;
const PAD_Y: f32 = 4.0;
const SEP_MARGIN_Y: f32 = 4.0;
const GAP: f32 = 32.0;
const RADIUS: f32 = 5.0;

impl Workbench {
    pub fn show_context_menu(&mut self, menu: ContextMenu, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.context_menu = Some(menu);
        cx.notify();
    }

    pub(crate) fn render_context_menu(&self, view: Size<Pixels>, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let menu = self.context_menu.as_ref()?;
        let s = ui_scale(cx);
        let bg = color(cx, "menu.background");
        let fg = color(cx, "menu.foreground");
        let sel_bg = color(cx, "menu.selectionBackground");
        let sel_fg = color(cx, "menu.selectionForeground");
        let border = color(cx, "menu.border");
        let sep_bg = color_or(cx, &["menu.separatorBackground", "menu.border"]);

        let render_entries = |entries: &[MenuEntry], prefix: &'static str, allow_sub: bool, cx: &mut Context<Self>| -> Vec<AnyElement> {
            entries
                .iter()
                .enumerate()
                .map(|(i, entry)| match entry {
                    MenuEntry::Separator => div().h(px(1.0)).my(px(SEP_MARGIN_Y * s)).bg(sep_bg).into_any_element(),
                    MenuEntry::Action { label, keys, enabled, run } => {
                        let row = div()
                            .id((prefix, i))
                            .debug_selector(move || format!("{prefix}-{i}"))
                            .h(px(ROW_HEIGHT * s))
                            .px(px(PAD_X * s))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(GAP * s))
                            .child(label.clone())
                            .children(keys.clone().map(|k| div().opacity(0.8).child(k)));
                        if *enabled {
                            let run = run.clone();
                            row.cursor_pointer()
                                .hover(move |st| st.bg(sel_bg).text_color(sel_fg))
                                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                                    if *over && allow_sub && let Some(m) = &mut this.context_menu && m.open_submenu.is_some() {
                                        m.open_submenu = None;
                                        cx.notify();
                                    }
                                }))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.context_menu = None;
                                    run(this, window, cx);
                                    cx.notify();
                                }))
                                .into_any_element()
                        } else {
                            row.opacity(0.4).into_any_element()
                        }
                    }
                    MenuEntry::Submenu { label, entries: sub_entries } => {
                        let is_open = allow_sub && menu.open_submenu == Some(i);
                        let sub_panel = is_open.then(|| {
                            let sub_rows = sub_entries
                                .iter()
                                .enumerate()
                                .map(|(si, se)| match se {
                                    MenuEntry::Separator => div().h(px(1.0)).my(px(SEP_MARGIN_Y * s)).bg(sep_bg).into_any_element(),
                                    MenuEntry::Action { label, keys, enabled, run } => {
                                        let r = div()
                                            .id(("context-submenu-item", si))
                                            .debug_selector(move || format!("context-submenu-item-{si}"))
                                            .h(px(ROW_HEIGHT * s))
                                            .px(px(PAD_X * s))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(GAP * s))
                                            .child(label.clone())
                                            .children(keys.clone().map(|k| div().opacity(0.8).child(k)));
                                        if *enabled {
                                            let run = run.clone();
                                            r.cursor_pointer()
                                                .hover(move |st| st.bg(sel_bg).text_color(sel_fg))
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.context_menu = None;
                                                    run(this, window, cx);
                                                    cx.notify();
                                                }))
                                                .into_any_element()
                                        } else {
                                            r.opacity(0.4).into_any_element()
                                        }
                                    }
                                    MenuEntry::Submenu { label, .. } => div().h(px(ROW_HEIGHT * s)).px(px(PAD_X * s)).child(label.clone()).into_any_element(),
                                })
                                .collect::<Vec<_>>();
                            div()
                                .id(("context-submenu", i))
                                .debug_selector(|| "context-submenu".into())
                                .absolute()
                                .top(px(-PAD_Y * s))
                                .right(relative(1.0))
                                .min_w(px(MIN_WIDTH * s))
                                .py(px(PAD_Y * s))
                                .bg(bg)
                                .text_color(fg)
                                .border_1()
                                .border_color(border)
                                .rounded(px(RADIUS * s))
                                .occlude()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .children(sub_rows)
                        });
                        div()
                            .id((prefix, i))
                            .debug_selector(move || format!("{prefix}-{i}"))
                            .relative()
                            .h(px(ROW_HEIGHT * s))
                            .px(px(PAD_X * s))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(GAP * s))
                            .cursor_pointer()
                            .hover(move |st| st.bg(sel_bg).text_color(sel_fg))
                            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                                if *over && let Some(m) = &mut this.context_menu && m.open_submenu != Some(i) {
                                    m.open_submenu = Some(i);
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(m) = &mut this.context_menu {
                                    m.open_submenu = Some(i);
                                    cx.notify();
                                }
                            }))
                            .child(label.clone())
                            .child(icon("chevron-right", 14. * s, fg))
                            .children(sub_panel)
                            .into_any_element()
                    }
                })
                .collect()
        };
        let rows = render_entries(&menu.entries, "context-menu-item", true, cx);

        let est_h: f32 = PAD_Y * 2.0 * s
            + 2.0
            + menu
                .entries
                .iter()
                .map(|e| match e {
                    MenuEntry::Action { .. } | MenuEntry::Submenu { .. } => ROW_HEIGHT * s,
                    MenuEntry::Separator => 1.0 + SEP_MARGIN_Y * 2.0 * s,
                })
                .sum::<f32>();

        let view_w = f32::from(view.width);
        let view_h = f32::from(view.height);
        let anchored = menu.anchor.map(|a| {
            let width = menu_width(&menu.entries, s, window);
            let b = a.bounds;
            let rect = (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
            (width, anchored_origin((view_w, view_h), (width, est_h), rect, a.align_right))
        });
        let left = f32::from(menu.at.x).min((view_w - MIN_WIDTH * s).max(0.0)).max(0.0);
        let open_above = menu.above || (f32::from(menu.at.y) + est_h > view_h && f32::from(menu.at.y) >= est_h);

        let mut container = div()
            .id("context-menu")
            .debug_selector(|| "context-menu".into())
            .absolute()
            .left(px(left))
            .min_w(px(MIN_WIDTH * s))
            .py(px(PAD_Y * s))
            .bg(bg)
            .text_color(fg)
            .border_1()
            .border_color(border)
            .rounded(px(RADIUS * s))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(rows);

        container = if let Some((width, (left, top))) = anchored {
            container.w(px(width)).left(px(left)).top(px(top))
        } else if open_above {
            container.bottom(px((view_h - f32::from(menu.at.y)).max(0.0)))
        } else {
            container.top(px(f32::from(menu.at.y).max(0.0)))
        };

        Some(container)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use edoctsur_theme::Theme;
    use gpui::{Modifiers, TestAppContext, point};
    use std::cell::Cell;

    #[test]
    fn anchored_menu_follows_code_oss_layout() {
        // "..." right-aligned and opening below its button.
        assert_eq!(anchored_origin((1000.0, 750.0), (440.0, 260.0), (878.0, 386.0, 28.0, 26.0), true), (466.0, 412.0));
        // The launch dropdown fits neither below nor above: it overlaps vertically, beside the chevron.
        assert_eq!(anchored_origin((1000.0, 750.0), (416.0, 475.0), (790.0, 386.0, 17.0, 26.0), false), (374.0, 275.0));
        // Left-aligned when there is room.
        assert_eq!(anchored_origin((1000.0, 750.0), (200.0, 100.0), (100.0, 100.0, 20.0, 20.0), false), (100.0, 120.0));
    }

    #[gpui::test]
    fn context_menu_runs_action_and_closes(cx: &mut TestAppContext) {
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));

        let enabled_hits = Rc::new(Cell::new(0u32));
        let disabled_hits = Rc::new(Cell::new(0u32));
        let make_menu = {
            let enabled_hits = enabled_hits.clone();
            let disabled_hits = disabled_hits.clone();
            move || ContextMenu {
                at: point(px(120.0), px(120.0)),
                above: false,
                open_submenu: None,
                anchor: None,
                entries: vec![
                    MenuEntry::Action {
                        label: "Reset Setting".into(),
                        keys: None,
                        enabled: true,
                        run: Rc::new({
                            let hits = enabled_hits.clone();
                            move |_, _, _| hits.set(hits.get() + 1)
                        }),
                    },
                    MenuEntry::Separator,
                    MenuEntry::Action {
                        label: "Disabled Action".into(),
                        keys: Some("Ctrl+X".into()),
                        enabled: false,
                        run: Rc::new({
                            let hits = disabled_hits.clone();
                            move |_, _, _| hits.set(hits.get() + 1)
                        }),
                    },
                ],
            }
        };

        wb.update(vcx, |wb, cx| wb.show_context_menu(make_menu(), cx));
        vcx.run_until_parked();

        // Clicking a disabled entry does not run it.
        let disabled_bounds = vcx.debug_bounds("context-menu-item-2").expect("disabled item should render");
        vcx.simulate_click(disabled_bounds.center(), Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(disabled_hits.get(), 0, "disabled entry must not run");
        assert!(wb.read_with(vcx, |wb, _| wb.context_menu.is_some()), "menu stays open on disabled click");

        // Clicking an enabled entry runs it once and closes the menu.
        let enabled_bounds = vcx.debug_bounds("context-menu-item-0").expect("enabled item should render");
        vcx.simulate_click(enabled_bounds.center(), Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(enabled_hits.get(), 1);
        assert!(wb.read_with(vcx, |wb, _| wb.context_menu.is_none()));

        // Re-open and click outside to close without running anything.
        wb.update(vcx, |wb, cx| wb.show_context_menu(make_menu(), cx));
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.context_menu.is_some()));
        vcx.simulate_click(point(px(10.0), px(10.0)), Modifiers::none());
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.context_menu.is_none()));
        assert_eq!(enabled_hits.get(), 1);
    }
}
