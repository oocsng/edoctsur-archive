//! Pop-up context menu at a window point or dropped from a toolbar button.
use crate::app::{ContributionsGlobal, Workbench};
use crate::colors::{color, color_or};
use crate::commands::COMMANDS;
use crate::icons::icon;
use crate::keymap::resolved_keybinding_label;
use crate::scale::ui_scale;
use crate::when::{ContextKeys, Expr};
use edoctsur_extensions::Contributions;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Bounds, Context, Font, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point, Size, StatefulInteractiveElement, Styled,
    TextRun, Window, div, px, relative,
};
use std::collections::BTreeMap;
use std::rc::Rc;

pub type MenuAction = Rc<dyn Fn(&mut Workbench, &mut Window, &mut Context<Workbench>)>;

pub enum MenuEntry {
    Action { label: String, keys: Option<String>, enabled: bool, run: MenuAction },
    /// An action with Code-OSS's check mark in the left gutter while it is on.
    Toggle { label: String, keys: Option<String>, checked: bool, enabled: bool, run: MenuAction },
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
            MenuEntry::Action { label, keys, .. } | MenuEntry::Toggle { label, keys, .. } => measure(label) + keys.as_deref().map_or(0.0, |k| GAP * s + measure(k)),
            MenuEntry::Submenu { label, .. } => measure(label) + (GAP + 14.0) * s,
            MenuEntry::Separator => 0.0,
        })
        .fold(0.0, f32::max);
    (widest + 2.0 * PAD_X * s + 2.0).max(MIN_WIDTH * s)
}

fn check_mark(s: f32, fg: gpui::Hsla) -> gpui::Div {
    div().absolute().left_0().top_0().h_full().w(px(26. * s)).flex().items_center().justify_center().child(icon("check", 13. * s, fg))
}

const MIN_WIDTH: f32 = 220.0;
const ROW_HEIGHT: f32 = 26.0;
const PAD_X: f32 = 26.0;
const PAD_Y: f32 = 4.0;
const SEP_MARGIN_Y: f32 = 4.0;
const GAP: f32 = 32.0;
const RADIUS: f32 = 5.0;

/// Splits a VS Code menu `group` string like `"navigation@2"` into `(group_name, Option<order>)`.
fn parse_menu_group(group: Option<&str>) -> (&str, Option<i64>) {
    let Some(g) = group.map(str::trim).filter(|s| !s.is_empty()) else {
        return ("", None);
    };
    if let Some(idx) = g.rfind('@')
        && idx > 0
    {
        let order = g[idx + 1..].trim().parse::<i64>().ok();
        return (&g[..idx], order);
    }
    (g, None)
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct GroupSortKey {
    rank: u8,
    lower: String,
    raw: String,
}

impl GroupSortKey {
    fn from_group(name: &str) -> Self {
        let rank = if name == "navigation" {
            0
        } else if !name.is_empty() {
            1
        } else {
            2
        };
        Self {
            rank,
            lower: name.to_ascii_lowercase(),
            raw: name.to_owned(),
        }
    }
}

struct PendingMenuItem {
    order: Option<i64>,
    seq: usize,
    label: String,
    command: String,
    enabled: bool,
}

/// Builds the `editor/context` menu entries (built-ins + contributed items), filtered by `when`
/// and sorted by `group@order` with `navigation` first and separators between groups.
pub(crate) fn editor_context_menu_entries(
    contribs: &Contributions,
    ctx: &ContextKeys,
    cx: &App,
) -> Vec<MenuEntry> {
    let mut groups: BTreeMap<GroupSortKey, Vec<PendingMenuItem>> = BTreeMap::new();
    let mut seq = 0usize;

    let builtins = [
        ("navigation", Some(1), "Go to Definition", "editor.action.revealDefinition"),
        ("navigation", Some(2), "Go to References", "editor.action.goToReferences"),
        ("1_modification", Some(1), "Rename Symbol", "editor.action.rename"),
        ("1_modification", Some(2), "Format Document", "editor.action.formatDocument"),
        ("9_cutcopypaste", Some(1), "Cut", "editor.action.clipboardCutAction"),
        ("9_cutcopypaste", Some(2), "Copy", "editor.action.clipboardCopyAction"),
        ("9_cutcopypaste", Some(3), "Paste", "editor.action.clipboardPasteAction"),
        ("z_commands", Some(1), "Command Palette...", "workbench.action.showCommands"),
    ];
    let format_selection = ctx
        .get_bool("editorHasSelection")
        .then_some(("1_modification", Some(3), "Format Selection", "editor.action.formatSelection"));
    for (group, order, label, cmd) in builtins.into_iter().chain(format_selection) {
        groups
            .entry(GroupSortKey::from_group(group))
            .or_default()
            .push(PendingMenuItem {
                order,
                seq,
                label: label.to_owned(),
                command: cmd.to_owned(),
                enabled: true,
            });
        seq += 1;
    }

    if let Some(items) = contribs.menus.get("editor/context") {
        for item in items {
            if let Some(w) = item.when.as_deref()
                && !Expr::parse(w).is_ok_and(|e| e.eval(ctx))
            {
                continue;
            }
            let (label, enabled) = if let Some(c) = contribs.commands.iter().find(|c| c.command == item.command) {
                let en = c
                    .enablement
                    .as_deref()
                    .is_none_or(|e| Expr::parse(e).is_ok_and(|ex| ex.eval(ctx)));
                (c.title.clone(), en)
            } else if let Some(c) = COMMANDS.iter().find(|c| c.id == item.command) {
                (c.title.to_owned(), true)
            } else {
                continue;
            };
            let (group_name, order) = parse_menu_group(item.group.as_deref());
            groups
                .entry(GroupSortKey::from_group(group_name))
                .or_default()
                .push(PendingMenuItem {
                    order,
                    seq,
                    label,
                    command: item.command.clone(),
                    enabled,
                });
            seq += 1;
        }
    }

    let mut out = Vec::new();
    for (_key, mut list) in groups {
        if list.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(MenuEntry::Separator);
        }
        list.sort_by_key(|it| (it.order.is_none(), it.order.unwrap_or(0), it.seq));
        for it in list {
            let cmd_id = it.command;
            let keys = resolved_keybinding_label(cx, &cmd_id);
            out.push(MenuEntry::Action {
                label: it.label,
                keys,
                enabled: it.enabled,
                run: Rc::new(move |wb, window, cx| {
                    wb.dispatch_command(&cmd_id, window, cx);
                }),
            });
        }
    }
    out
}

impl Workbench {
    pub fn show_context_menu(&mut self, menu: ContextMenu, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.context_menu = Some(menu);
        cx.notify();
    }

    pub(crate) fn open_editor_context_menu(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ctx = self.context_keys(window, cx);
        let contribs = cx
            .try_global::<ContributionsGlobal>()
            .map(|g| g.0.clone())
            .unwrap_or_default();
        let entries = editor_context_menu_entries(&contribs, &ctx, cx);
        self.show_context_menu(
            ContextMenu {
                at,
                entries,
                above: false,
                open_submenu: None,
                anchor: None,
            },
            cx,
        );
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
                    MenuEntry::Action { label, keys, enabled, run } | MenuEntry::Toggle { label, keys, enabled, run, .. } => {
                        let checked = matches!(entry, MenuEntry::Toggle { checked: true, .. });
                        let row = div()
                            .relative()
                            .when(checked, |d| d.child(check_mark(s, fg)))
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
                                    MenuEntry::Action { label, keys, enabled, run } | MenuEntry::Toggle { label, keys, enabled, run, .. } => {
                                        let checked = matches!(se, MenuEntry::Toggle { checked: true, .. });
                                        let r = div()
                                            .relative()
                                            .when(checked, |d| d.child(check_mark(s, fg)))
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
                    MenuEntry::Action { .. } | MenuEntry::Toggle { .. } | MenuEntry::Submenu { .. } => ROW_HEIGHT * s,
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
        } else if menu.above {
            container.bottom(px((view_h - f32::from(menu.at.y)).max(0.0)))
        } else {
            // Code-OSS contextview: below the point, else above it, else slid up until it fits.
            container.top(px(layout_axis(view_h, est_h, f32::from(menu.at.y).max(0.0), 0.0, false, true)))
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

    #[test]
    fn point_menu_slides_up_when_it_fits_neither_way() {
        // Below the point when it fits, above it when that fits.
        assert_eq!(layout_axis(760.0, 300.0, 200.0, 0.0, false, true), 200.0);
        assert_eq!(layout_axis(760.0, 300.0, 600.0, 0.0, false, true), 300.0);
        // The extension gear menu: 520 high from y 412 in a 760 window ends at the bottom edge.
        assert_eq!(layout_axis(760.0, 520.0, 412.0, 0.0, false, true), 240.0);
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

    #[gpui::test]
    fn editor_context_menu_groups(cx: &mut TestAppContext) {
        use edoctsur_extensions::{CommandContribution, MenuItem};
        use std::collections::HashMap;

        let mut menus = HashMap::new();
        menus.insert(
            "editor/context".to_owned(),
            vec![
                MenuItem {
                    command: "acme.later".into(),
                    when: None,
                    group: Some("2_custom@2".into()),
                },
                MenuItem {
                    command: "acme.first".into(),
                    when: None,
                    group: Some("2_custom@1".into()),
                },
                MenuItem {
                    command: "acme.nav".into(),
                    when: Some("editorTextFocus".into()),
                    group: Some("navigation@0".into()),
                },
                MenuItem {
                    command: "acme.hidden".into(),
                    when: Some("neverTrueKey".into()),
                    group: Some("navigation@1".into()),
                },
            ],
        );
        let contribs = Contributions {
            commands: vec![
                CommandContribution {
                    ext_id: "acme.ext".into(),
                    command: "acme.later".into(),
                    title: "Custom Second".into(),
                    category: None,
                    enablement: None,
                    icon: None,
                },
                CommandContribution {
                    ext_id: "acme.ext".into(),
                    command: "acme.first".into(),
                    title: "Custom First".into(),
                    category: None,
                    enablement: None,
                    icon: None,
                },
                CommandContribution {
                    ext_id: "acme.ext".into(),
                    command: "acme.nav".into(),
                    title: "Nav Top".into(),
                    category: None,
                    enablement: None,
                    icon: None,
                },
                CommandContribution {
                    ext_id: "acme.ext".into(),
                    command: "acme.hidden".into(),
                    title: "Should Hide".into(),
                    category: None,
                    enablement: None,
                    icon: None,
                },
            ],
            menus,
            ..Default::default()
        };

        let mut ctx = ContextKeys::new();
        ctx.set_bool("editorTextFocus", true);

        let labels: Vec<&str> = cx.read(|cx| {
            editor_context_menu_entries(&contribs, &ctx, cx)
                .into_iter()
                .map(|e| match e {
                    MenuEntry::Action { label, .. } | MenuEntry::Toggle { label, .. } => Box::leak(label.into_boxed_str()) as &str,
                    MenuEntry::Submenu { label, .. } => Box::leak(label.into_boxed_str()) as &str,
                    MenuEntry::Separator => "---",
                })
                .collect()
        });

        // `navigation@0` comes first in the `navigation` group, before built-in navigation@1.
        assert_eq!(labels[0], "Nav Top");
        assert_eq!(labels[1], "Go to Definition");
        // Hidden item with failing `when` is excluded.
        assert!(!labels.contains(&"Should Hide"));
        // `2_custom@1` comes before `2_custom@2`, after `1_modification` and before `9_cutcopypaste`.
        let pos_first = labels.iter().position(|&l| l == "Custom First").unwrap();
        let pos_second = labels.iter().position(|&l| l == "Custom Second").unwrap();
        let pos_format = labels.iter().position(|&l| l == "Format Document").unwrap();
        let pos_cut = labels.iter().position(|&l| l == "Cut").unwrap();
        assert!(pos_format < pos_first);
        assert_eq!(pos_first + 1, pos_second);
        assert!(pos_second < pos_cut);
    }

    #[gpui::test]
    fn context_menu_offers_format_selection_only_with_a_selection(cx: &mut gpui::TestAppContext) {
        let contribs = Contributions::default();
        let labels = |ctx: &ContextKeys, cx: &mut gpui::TestAppContext| -> Vec<String> {
            cx.read(|cx| {
                editor_context_menu_entries(&contribs, ctx, cx)
                    .into_iter()
                    .filter_map(|e| match e {
                        MenuEntry::Action { label, .. } => Some(label.to_string()),
                        _ => None,
                    })
                    .collect()
            })
        };
        let mut ctx = ContextKeys::new();
        assert!(!labels(&ctx, cx).iter().any(|l| l == "Format Selection"));
        ctx.set_bool("editorHasSelection", true);
        let shown = labels(&ctx, cx);
        let at = shown.iter().position(|l| l == "Format Document").unwrap();
        assert_eq!(shown[at + 1], "Format Selection");
    }
}
