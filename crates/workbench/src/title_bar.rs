use crate::app::{Workbench, at};
use crate::colors::{color, color_or};
use crate::context_menu::{ContextMenu, MenuAnchor};
use crate::icons::icon;
use crate::keybinding_rows::effective_keys;
use crate::keymap::{Keymap, key_label};
use crate::layout::*;
use crate::panel::{build_terminal_dropdown_entries, build_terminal_overflow_entries};
use crate::scale::ui_scale;
use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Stateful,
    StatefulInteractiveElement, Styled, Window, WindowControlArea, canvas, div, prelude::*, px, rgba,
};
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone, Copy)]
enum Item {
    Cmd(&'static str, &'static str),
    Heading(&'static str),
    /// A hidden menu in the overflow list: clicking shows that menu's entries in its place.
    Sub(&'static str, usize),
    Sep,
}
use Item::*;

const MENUS: &[(&str, &[Item])] = &[
    (
        "File",
        &[
            Cmd("New Text File", "workbench.action.files.newUntitledFile"),
            Sep,
            Cmd("Open File...", "workbench.action.files.openFile"),
            Cmd("Open Folder...", "workbench.action.files.openFolder"),
            Sep,
            Cmd("Save", "workbench.action.files.save"),
            Cmd("Save As...", "workbench.action.files.saveAs"),
            Sep,
            Cmd("Close Editor", "workbench.action.closeActiveEditor"),
            Sep,
            // shortcut: Preferences is a flat heading with its two entries below, not a fly-out submenu.
            Heading("Preferences"),
            Cmd("Settings", "workbench.action.openSettings"),
            Cmd("Keyboard Shortcuts", "workbench.action.openGlobalKeybindings"),
            Sep,
            Cmd("Exit", "workbench.action.quit"),
        ],
    ),
    (
        "Edit",
        &[
            Cmd("Undo", "undo"),
            Cmd("Redo", "redo"),
            Sep,
            Cmd("Cut", "editor.action.clipboardCutAction"),
            Cmd("Copy", "editor.action.clipboardCopyAction"),
            Cmd("Paste", "editor.action.clipboardPasteAction"),
        ],
    ),
    ("Selection", &[]),
    (
        "View",
        &[
            Cmd("Explorer", "workbench.view.explorer"),
            Sep,
            // shortcut: Appearance is a flat heading with its two entries below, not a fly-out submenu.
            Heading("Appearance"),
            Cmd("Primary Side Bar", "workbench.action.toggleSidebarVisibility"),
            Cmd("Panel", "workbench.action.togglePanel"),
        ],
    ),
    (
        "Go",
        &[Cmd("Next Problem", "editor.action.marker.nextInFiles"), Cmd("Previous Problem", "editor.action.marker.prevInFiles")],
    ),
    ("Run", &[]),
    ("Terminal", &[Cmd("New Terminal", "workbench.action.terminal.new")]),
    ("Help", &[]),
];

/// Code-OSS `.command-center-center`: 38vw, at most 600px; the centre region keeps 10px + 6px margins.
const COMMAND_CENTER_VW: f32 = 0.38;
const COMMAND_CENTER_MAX: f32 = 600.0;
const CENTER_MARGIN: f32 = 16.0;
const CONTROL_WIDTH: f32 = 46.0;
const MENU_PAD_X: f32 = 8.0;
/// Code-OSS `.menubar.overflow-menu-only` width, also the "…" button's.
const MORE_WIDTH: f32 = 38.0;
/// `open_menu` value for the overflow ("…" or ☰) menu.
const OVERFLOW: usize = usize::MAX;

/// How many menus fit in `avail` before the overflow button, after Code-OSS menubar
/// `updateOverflowAction`: when a quarter or fewer would fit, none show and the button becomes ☰.
fn menus_shown(widths: &[f32], avail: f32, more_w: f32) -> usize {
    let (mut used, mut n) = (0.0, 0);
    while n < widths.len() && used + widths[n] <= avail {
        used += widths[n];
        n += 1;
    }
    let full = n < widths.len();
    if (n as f32) - 1.0 <= widths.len() as f32 / 4.0 {
        return 0;
    }
    if full {
        while n > 0 && used + more_w > avail {
            n -= 1;
            used -= widths[n];
        }
    }
    n
}

#[cfg(test)]
pub(crate) fn menu_command_ids() -> Vec<&'static str> {
    MENUS
        .iter()
        .flat_map(|(_, items)| items.iter())
        .filter_map(|item| match item {
            Cmd(_, id) => Some(*id),
            Heading(_) | Sub(..) | Sep => None,
        })
        .collect()
}

pub(crate) fn shortcut_text(command: &str, cx: &gpui::App) -> String {
    let default = Keymap::default();
    let km = cx.try_global::<Keymap>().unwrap_or(&default);
    effective_keys(km, command).map(|keys| key_label(&keys)).unwrap_or_default()
}

fn control(id: &'static str, area: WindowControlArea, glyph: &'static str, fg: gpui::Hsla, hover: gpui::Hsla, s: f32) -> impl IntoElement {
    div()
        .id(id)
        .window_control_area(area)
        .w(px(46. * s))
        .h(px(TITLE_BAR_HEIGHT * s))
        .flex()
        .items_center()
        .justify_center()
        .hover(move |s| s.bg(hover))
        .child(icon(glyph, 16. * s, fg))
}

impl Workbench {
    pub(crate) fn render_title_bar(&self, r: Rect, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let hover = color(cx, "menubar.selectionBackground");
        // Code-OSS title bar: the command center takes 38vw (at most 600px) between the menus and the
        // window buttons, and the menus keep what is left of it.
        let controls_w = 3.0 * CONTROL_WIDTH * s;
        let cc_w = (COMMAND_CENTER_VW * r.w).min(COMMAND_CENTER_MAX * s).min(r.w - 2.0 * (controls_w + CENTER_MARGIN * s)).max(0.0);
        let cc_left = (r.w - cc_w) / 2.0;
        let font = window.text_style().font();
        let widths: Vec<f32> = MENUS
            .iter()
            .map(|(name, _)| {
                let run = gpui::TextRun { len: name.len(), font: font.clone(), color: gpui::Hsla::default(), background_color: None, underline: None, strikethrough: None };
                f32::from(window.text_system().shape_line((*name).into(), px(13. * s), &[run], None).width) + 2.0 * MENU_PAD_X * s
            })
            .collect();
        let shown = menus_shown(&widths, cc_left - CENTER_MARGIN * s - MENU_PAD_X * s, MORE_WIDTH * s);
        let menu_button = |i: usize, label: gpui::AnyElement, cx: &mut Context<Self>| -> Stateful<gpui::Div> {
            // the overflow button also owns the hidden menus it opens
            let owns = move |open: Option<usize>| open.is_some_and(|j| j == i || (i == OVERFLOW && j >= shown));
            let open = owns(self.open_menu);
            div()
                .id(("menu", i))
                .h_full()
                .px(px(MENU_PAD_X * s))
                .flex()
                .items_center()
                .when(open, |d| d.bg(hover))
                .hover(move |s| s.bg(hover))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_menu = (!owns(this.open_menu)).then_some(i);
                    cx.notify();
                }))
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    if *over && this.open_menu.is_some() && !owns(this.open_menu) {
                        this.open_menu = Some(i);
                        cx.notify();
                    }
                }))
        };
        let mut menus: Vec<_> = MENUS[..shown]
            .iter()
            .enumerate()
            .map(|(i, (name, items))| {
                let open = self.open_menu == Some(i);
                let button = menu_button(i, (*name).into_any_element(), cx);
                div().relative().h_full().child(button).when(open && !items.is_empty(), |d| d.child(self.render_menu(items, cx)))
            })
            .collect();
        if shown < MENUS.len() {
            // shortcut: a hidden menu's entries replace the overflow list instead of flying out beside it.
            let list: Vec<Item> = MENUS.iter().enumerate().skip(shown).map(|(i, (name, _))| Sub(name, i)).collect();
            let panel = match self.open_menu {
                Some(OVERFLOW) => Some(self.render_menu(&list, cx).into_any_element()),
                Some(i) if i >= shown && i < MENUS.len() => Some(self.render_menu(MENUS[i].1, cx).into_any_element()),
                _ => None,
            };
            let glyph = if shown == 0 { "menu" } else { "more" };
            let button = menu_button(OVERFLOW, icon(glyph, 16. * s, color(cx, "titleBar.activeForeground")).into_any_element(), cx);
            menus.push(div().relative().h_full().child(button).children(panel));
        }
        let close_hover = rgba(0xe81123e6).into();
        let ctl = color(cx, "titleBar.activeForeground");
        let maximize = if window.is_maximized() { "chrome-restore" } else { "chrome-maximize" };
        // Only the empty strip between menus and window buttons is a drag area: gpui answers a native
        // hit-test with the first control area under the pointer, so nesting buttons in it would swallow clicks.
        at(r)
            .debug_selector(|| "title-bar".into())
            .bg(color(cx, "titleBar.activeBackground"))
            .text_color(color(cx, "titleBar.activeForeground"))
            .border_b_1()
            .border_color(color(cx, "titleBar.border"))
            .flex()
            .items_center()
            .child(div().h_full().flex().items_center().pl(px(8. * s)).children(menus))
            .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
            .child(
                div()
                    .id("command-center")
                    // Without this the drag area under it wins the hit test and Windows eats the click as a title-bar drag.
                    .occlude()
                    .absolute()
                    .left(px(cc_left))
                    .top(px((TITLE_BAR_HEIGHT - 22.0) * s / 2.0))
                    .w(px(cc_w))
                    .overflow_hidden()
                    .h(px(22. * s))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6. * s))
                    .rounded(px(5. * s))
                    .bg(color(cx, "commandCenter.background"))
                    .border_1()
                    .border_color(color(cx, "commandCenter.border"))
                    .text_color(color(cx, "commandCenter.foreground"))
                    .hover({
                        let active_bg = color(cx, "commandCenter.activeBackground");
                        let active_border = color(cx, "commandCenter.activeBorder");
                        move |st| st.bg(active_bg).border_color(active_border)
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.open_quick("", window, cx)))
                    .child(icon("search", 14. * s, color(cx, "commandCenter.foreground")))
                    .child(self.folder_name().unwrap_or_else(|| "edoctsur".to_string())),
            )
            .child(
                div()
                    .h_full()
                    .flex()
                    .child(control("win-min", WindowControlArea::Min, "chrome-minimize", ctl, hover, s))
                    .child(control("win-max", WindowControlArea::Max, maximize, ctl, hover, s))
                    .child(control("win-close", WindowControlArea::Close, "chrome-close", ctl, close_hover, s)),
            )
    }

    /// Compact title bar for auxiliary editor windows.
    /// Source: Code-OSS `auxiliaryEditorPart.ts:67-107,209-236`, `titlebarPart.ts:477-480,619-627,733-777`,
    /// `terminalMenus.ts:746-761`, `windowActions.ts:517-575`.
    pub(crate) fn render_auxiliary_title_bar(&self, r: Rect, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let hover = color(cx, "menubar.selectionBackground");
        let action_hover = color_or(cx, &["toolbar.hoverBackground", "menubar.selectionBackground"]);
        let action_active = color_or(cx, &["toolbar.activeBackground", "menubar.selectionBackground"]);
        let close_hover = rgba(0xe81123e6).into();
        let ctl = color(cx, "titleBar.activeForeground");
        let maximize = if window.is_maximized() { "chrome-restore" } else { "chrome-maximize" };
        let title = self.title();
        let is_terminal = self.area.active_terminal().is_some();
        let open_menu_owner = self.context_menu.as_ref().and_then(|m| m.anchor.as_ref()).map(|a| a.owner);
        let dropdown_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let more_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let compact_glyph = if self.auxiliary_compact { "screen-normal" } else { "screen-full" };
        let pin_glyph = if self.auxiliary_always_on_top { "pinned" } else { "pin" };
        let sep_color = color_or(cx, &["editorGroup.border", "titleBar.border"]);

        let icon_btn = |id: &'static str, glyph: &'static str, cmd: &'static str, cx: &mut Context<Self>| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .w(px(22. * s))
                .h(px(22. * s))
                .rounded(px(4. * s))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |st| st.bg(action_hover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run_command(cmd, window, cx);
                }))
                .child(icon(glyph, 16. * s, ctl))
        };

        let probe = |cell: Rc<Cell<Bounds<Pixels>>>| {
            canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
        };

        let mut actions = div().h_full().flex().items_center().gap(px(2. * s)).pr(px(6. * s));
        if is_terminal {
            let db = dropdown_bounds.clone();
            actions = actions
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(icon_btn("aux-action-new-terminal", "plus", "workbench.action.createTerminalEditor", cx))
                        .child(
                            div()
                                .id("aux-action-launch-profile")
                                .debug_selector(|| "aux-action-launch-profile".into())
                                .relative()
                                .w(px(14. * s))
                                .h(px(22. * s))
                                .rounded(px(4. * s))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .map(|d| match open_menu_owner {
                                    Some("aux-action-launch-profile") => d.bg(action_active),
                                    _ => d.hover(move |st| st.bg(action_hover)),
                                })
                                .child(probe(db))
                                .child(icon("chevron-down", 12. * s, ctl))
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
                                                anchor: Some(MenuAnchor {
                                                    owner: "aux-action-launch-profile",
                                                    bounds: dropdown_bounds.get(),
                                                    align_right: true,
                                                }),
                                            },
                                            cx,
                                        );
                                    }),
                                ),
                        ),
                )
                .child(div().w(px(1.0)).h(px(14. * s)).mx(px(4. * s)).bg(sep_color));
        }

        let mb = more_bounds.clone();
        actions = actions
            .child(icon_btn("aux-action-compact", compact_glyph, "workbench.action.toggleCompactAuxiliaryWindow", cx))
            .child(icon_btn("aux-action-pin", pin_glyph, "workbench.action.toggleWindowAlwaysOnTop", cx))
            .child(
                div()
                    .id("aux-action-more")
                    .debug_selector(|| "aux-action-more".into())
                    .relative()
                    .w(px(22. * s))
                    .h(px(22. * s))
                    .rounded(px(4. * s))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .map(|d| match open_menu_owner {
                        Some("aux-action-more") => d.bg(action_active),
                        _ => d.hover(move |st| st.bg(action_hover)),
                    })
                    .child(probe(mb))
                    .child(icon("more", 16. * s, ctl))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let entries = build_terminal_overflow_entries(cx, this.terminal_voice.is_some());
                            this.show_context_menu(
                                ContextMenu {
                                    at: ev.position,
                                    entries,
                                    above: false,
                                    open_submenu: None,
                                    anchor: Some(MenuAnchor {
                                        owner: "aux-action-more",
                                        bounds: more_bounds.get(),
                                        align_right: true,
                                    }),
                                },
                                cx,
                            );
                        }),
                    ),
            );

        at(r)
            .debug_selector(|| "aux-title-bar".into())
            .bg(color(cx, "titleBar.activeBackground"))
            .text_color(ctl)
            .border_b_1()
            .border_color(color(cx, "titleBar.border"))
            .flex()
            .items_center()
            .child(
                div()
                    .debug_selector(|| "aux-app-icon".into())
                    .w(px(35. * s))
                    .h_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center(),
                // The app icon slot stays empty: the VS Code logo is not ours to ship (the main title bar has none either).
            )
            .child(
                div()
                    .debug_selector(|| "aux-title-text".into())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .text_size(px(12. * s))
                    .window_control_area(WindowControlArea::Drag)
                    .child(title),
            )
            .child(actions)
            .child(
                div()
                    .h_full()
                    .flex()
                    .child(control("win-min", WindowControlArea::Min, "chrome-minimize", ctl, hover, s))
                    .child(control("win-max", WindowControlArea::Max, maximize, ctl, hover, s))
                    .child(control("win-close", WindowControlArea::Close, "chrome-close", ctl, close_hover, s)),
            )
    }

    fn render_menu(&self, items: &[Item], cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let (fg, sel_bg, sel_fg, border) =
            (color(cx, "menu.foreground"), color(cx, "menu.selectionBackground"), color(cx, "menu.selectionForeground"), color(cx, "menu.border"));
        let rows: Vec<_> = items.iter().enumerate().map(|(i, item)| match *item {
            Sep => div().h(px(1.)).my(px(4. * s)).bg(border).into_any_element(),
            Heading(text) => div().h(px(26. * s)).px(px(26. * s)).flex().items_center().justify_between().child(text).child(icon("chevron-right", 16. * s, fg)).into_any_element(),
            Sub(name, menu) => div()
                .id(("menu-sub", menu))
                .debug_selector(move || format!("menu-sub-{name}"))
                .h(px(26. * s))
                .px(px(26. * s))
                .flex()
                .items_center()
                .justify_between()
                .hover(move |s| s.bg(sel_bg).text_color(sel_fg))
                .child(name)
                .child(icon("chevron-right", 16. * s, fg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !MENUS[menu].1.is_empty() {
                        this.open_menu = Some(menu);
                        cx.notify();
                    }
                }))
                .into_any_element(),
            Cmd(label, command) => div()
                .id(("menu-item", i))
                .debug_selector(move || command.into())
                .h(px(26. * s))
                .px(px(26. * s))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(32. * s))
                .hover(move |s| s.bg(sel_bg).text_color(sel_fg))
                .child(label)
                .child(div().opacity(0.8).child(shortcut_text(command, cx)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_menu = None;
                    this.dispatch_command(command, window, cx);
                    cx.notify();
                }))
                .into_any_element(),
        }).collect();
        div()
            .absolute()
            .top(px(TITLE_BAR_HEIGHT * s - 1.0))
            .left_0()
            .min_w(px(220. * s))
            .py(px(4. * s))
            .bg(color(cx, "menu.background"))
            .text_color(fg)
            .border_1()
            .border_color(border)
            .rounded(px(5. * s))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.open_menu = None;
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::editor_area::TabContent;
    use edoctsur_theme::Theme;
    use gpui::{Modifiers, TestAppContext};

    fn load_dark_2026() -> Theme {
        Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap()
    }

    #[test]
    fn menus_overflow_like_code_oss() {
        let w = [30.0; 8];
        assert_eq!(menus_shown(&w, 240.0, 38.0), 8, "all fit: no overflow button");
        // 7 fit, but the "…" button needs room: drop to 6
        assert_eq!(menus_shown(&w, 220.0, 38.0), 6);
        // 3 or fewer of 8 would show: only the ☰ button
        assert_eq!(menus_shown(&w, 100.0, 38.0), 0);
        // the quarter rule runs before room is made for the button (Code-OSS order): 4 fit, 3 stay
        assert_eq!(menus_shown(&w, 130.0, 38.0), 3);
        assert_eq!(menus_shown(&w, 160.0, 38.0), 4);
    }

    #[gpui::test]
    fn narrow_window_menus_go_to_the_overflow_list(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(ThemeGlobal(load_dark_2026())));
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.simulate_resize(gpui::size(gpui::px(560.), gpui::px(600.)));
        vcx.run_until_parked();
        // too narrow for even a quarter of the menus: only the ☰ button (OVERFLOW) is left
        assert!(vcx.debug_bounds("menu-sub-File").is_none());
        wb.update(vcx, |wb, cx| {
            wb.open_menu = Some(OVERFLOW);
            cx.notify();
        });
        vcx.run_until_parked();
        let file = vcx.debug_bounds("menu-sub-File").expect("File in the overflow list");
        vcx.simulate_click(file.center(), Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("workbench.action.openSettings").is_some(), "File entries replace the list");
        assert!(vcx.debug_bounds("menu-sub-File").is_none());
    }

    #[gpui::test]
    fn terminal_menu(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(ThemeGlobal(load_dark_2026())));
        let (_, items) = MENUS.iter().find(|(name, _)| *name == "Terminal").expect("Terminal menu");
        assert!(matches!(items.first(), Some(Cmd("New Terminal", "workbench.action.terminal.new"))));
        assert_eq!(cx.update(|cx| shortcut_text("workbench.action.terminal.new", cx)), "Ctrl+Shift+`");
    }

    #[gpui::test]
    fn file_menu_has_preferences(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(ThemeGlobal(load_dark_2026())));
        let (_, file_items) = MENUS.iter().find(|(name, _)| *name == "File").expect("File menu");

        let pref_pos = file_items
            .iter()
            .position(|item| matches!(item, Heading("Preferences")))
            .expect("Preferences heading in File menu");
        let exit_pos = file_items
            .iter()
            .position(|item| matches!(item, Cmd("Exit", "workbench.action.quit")))
            .expect("Exit item in File menu");
        assert!(pref_pos > 0 && matches!(file_items[pref_pos - 1], Sep), "separator before Preferences");
        assert!(matches!(file_items.get(pref_pos + 1), Some(Cmd("Settings", "workbench.action.openSettings"))));
        assert!(matches!(file_items.get(pref_pos + 2), Some(Cmd("Keyboard Shortcuts", "workbench.action.openGlobalKeybindings"))));
        assert!(matches!(file_items.get(pref_pos + 3), Some(Sep)), "separator after Preferences group");
        assert!(pref_pos + 3 < exit_pos, "Preferences group comes before Exit");

        let (settings_keys, kb_keys) = cx.update(|cx| {
            (shortcut_text("workbench.action.openSettings", cx), shortcut_text("workbench.action.openGlobalKeybindings", cx))
        });
        assert_eq!(settings_keys, "Ctrl+,");
        assert_eq!(kb_keys, "Ctrl+K Ctrl+S");

        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        wb.update(vcx, |wb, cx| {
            wb.open_menu = Some(0);
            cx.notify();
        });
        vcx.run_until_parked();

        let settings_bounds = vcx.debug_bounds("workbench.action.openSettings").expect("Settings menu item");
        vcx.simulate_click(settings_bounds.center(), Modifiers::none());
        vcx.run_until_parked();
        wb.read_with(vcx, |wb, _| {
            let active = wb.area.model.active().and_then(|id| wb.area.content.get(&id));
            assert!(matches!(active, Some(TabContent::Settings(_))), "Settings menu item opens Settings editor");
        });

        wb.update(vcx, |wb, cx| {
            wb.open_menu = Some(0);
            cx.notify();
        });
        vcx.run_until_parked();
        let kb_bounds = vcx.debug_bounds("workbench.action.openGlobalKeybindings").expect("Keyboard Shortcuts menu item");
        vcx.simulate_click(kb_bounds.center(), Modifiers::none());
        vcx.run_until_parked();
        wb.read_with(vcx, |wb, _| {
            let active = wb.area.model.active().and_then(|id| wb.area.content.get(&id));
            assert!(matches!(active, Some(TabContent::Keybindings(_))), "Keyboard Shortcuts menu item opens Keybindings editor");
        });
    }
}
