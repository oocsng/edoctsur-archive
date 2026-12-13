use crate::app::{Workbench, at};
use crate::colors::color;
use crate::context_menu::{ContextMenu, MenuEntry};
use crate::icons::icon;
use crate::layout::*;
use crate::scale::ui_scale;
use crate::title_bar::shortcut_text;
use gpui::{Context, InteractiveElement, IntoElement, ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, div, point, prelude::*, px};
use std::rc::Rc;

pub const ACTIVITY_VIEWS: &[(&str, &str)] =
    &[("files", "Explorer"), ("search", "Search"), ("source-control", "Source Control"), ("debug-alt", "Run and Debug"), ("extensions", "Extensions")];
const BOTTOM: &[&str] = &["account", "settings-gear"];

const PILL_SIZE: f32 = 32.0;
const PILL_RADIUS: f32 = 4.0;
const PILL_TOP_INSET: f32 = 5.0;

impl Workbench {
    pub(crate) fn render_activity_bar(&self, r: Rect, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let dim = color(cx, "activityBar.inactiveForeground");
        let (active_bg, active_fg) = (color(cx, "modernActivityBarItem.activeBackground"), color(cx, "modernActivityBarItem.activeForeground"));
        let (hover_bg, hover_fg) = (color(cx, "modernActivityBarItem.hoverBackground"), color(cx, "modernActivityBarItem.hoverForeground"));
        let pill = || div().w(px(PILL_SIZE * s)).h(px(PILL_SIZE * s)).rounded(px(PILL_RADIUS * s)).flex().items_center().justify_center();
        let badge = crate::extensions_view::installed_global(cx).map_or(0, |i| i.read(cx).badge_count(cx));
        let top = ACTIVITY_VIEWS.iter().enumerate().map(|(i, (name, _))| {
            let active = self.activity == i;
            let hovered = !active && self.hover_activity == Some(i);
            let fg = if active { active_fg } else if hovered { hover_fg } else { dim };
            div()
                .id(("activity", i))
                .debug_selector(move || format!("activity:{name}"))
                .relative()
                .w_full()
                .h(px(ACTIVITY_BAR_WIDTH * s))
                .pt(px(PILL_TOP_INSET * s))
                .pb(px((ACTIVITY_BAR_WIDTH - PILL_SIZE - PILL_TOP_INSET) * s))
                .flex()
                .justify_center()
                .child(
                    pill()
                        .when(active, |d| d.bg(active_bg))
                        .when(hovered, |d| d.bg(hover_bg))
                        .child(icon(name, 24. * s, fg)),
                )
                // Code-OSS `activityaction.css` `.badge-content`.
                .children(Some(badge).filter(|n| *name == "extensions" && *n > 0).map(|count| {
                    div()
                        .debug_selector(|| "activity-badge".into())
                        .absolute()
                        .top(px(24. * s))
                        .right(px(8. * s))
                        .min_w(px(16. * s))
                        .h(px(16. * s))
                        .px(px(4. * s))
                        .rounded(px(8. * s))
                        .flex()
                        .justify_center()
                        .line_height(px(16. * s))
                        .text_size(px(9. * s))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .bg(color(cx, "activityBarBadge.background"))
                        .text_color(color(cx, "activityBarBadge.foreground"))
                        .child(count.to_string())
                }))
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    if *over {
                        this.hover_activity = Some(i);
                    } else if this.hover_activity == Some(i) {
                        this.hover_activity = None;
                    }
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    // clicking the active item hides the side bar, any other shows it
                    this.layout.sidebar_visible = !(this.activity == i && this.layout.sidebar_visible);
                    this.activity = i;
                    this.show_references = false;
                    // Code-OSS `ExtensionsViewPaneContainer.focus`: opening it focuses the search box.
                    if *name == "extensions" && this.layout.sidebar_visible {
                        this.show_extensions_view(window, cx);
                    }
                    cx.notify();
                }))
        });
        let bottom = BOTTOM.iter().map(|name| {
            let row = div()
                .w_full()
                .h(px(ACTIVITY_BAR_WIDTH * s))
                .pt(px((ACTIVITY_BAR_WIDTH - PILL_SIZE - PILL_TOP_INSET) * s))
                .pb(px(PILL_TOP_INSET * s))
                .flex()
                .justify_center();
            if *name == "settings-gear" {
                let anchor = point(px(r.x + r.w), px(r.y + r.h));
                row.id("activity-manage")
                    .debug_selector(|| "activity-manage".into())
                    .cursor_pointer()
                    .child(pill().hover(move |st| st.bg(hover_bg)).child(icon(name, 24. * s, dim)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_manage_menu(anchor, cx);
                    }))
                    .into_any_element()
            } else {
                row.child(pill().child(icon(name, 24. * s, dim))).into_any_element()
            }
        });
        at(r)
            .overflow_hidden()
            .bg(color(cx, "modernActivityBar.background"))
            .border_1()
            .border_color(color(cx, "modernActivityBar.border"))
            .rounded_l(px(CARD_RADIUS * s))
            .when(!self.layout.sidebar_visible, |d| d.rounded_r(px(CARD_RADIUS * s)))
            .flex()
            .flex_col()
            .justify_between()
            .child(div().flex().flex_col().children(top))
            .child(div().flex().flex_col().children(bottom))
    }

    pub(crate) fn open_manage_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let entry = |label: &'static str, command: &'static str| {
            let keys = shortcut_text(command, cx);
            MenuEntry::Action {
                label: label.into(),
                keys: (!keys.is_empty()).then_some(keys),
                enabled: true,
                run: Rc::new(move |wb, window, cx| {
                    wb.run_command(command, window, cx);
                }),
            }
        };
        let entries = vec![
            entry("Command Palette...", "workbench.action.showCommands"),
            MenuEntry::Separator,
            entry("Settings", "workbench.action.openSettings"),
            entry("Keyboard Shortcuts", "workbench.action.openGlobalKeybindings"),
        ];
        self.show_context_menu(ContextMenu { at, entries, above: true, open_submenu: None, anchor: None }, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::context_menu::MenuEntry;
    use crate::editor_area::TabContent;
    use edoctsur_theme::Theme;
    use gpui::{Modifiers, TestAppContext};

    fn load_dark_2026() -> Theme {
        Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap()
    }

    #[gpui::test]
    fn manage_gear_menu(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(ThemeGlobal(load_dark_2026())));
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();

        let gear = vcx.debug_bounds("activity-manage").expect("Manage gear should render");
        vcx.simulate_click(gear.center(), Modifiers::none());
        vcx.run_until_parked();

        wb.read_with(vcx, |wb, _| {
            let menu = wb.context_menu.as_ref().expect("Manage menu should open");
            assert!(menu.above, "Manage menu opens upward");
            let summary: Vec<Option<(&str, Option<&str>)>> = menu
                .entries
                .iter()
                .map(|e| match e {
                    MenuEntry::Separator => None,
                    MenuEntry::Action { label, keys, .. } | MenuEntry::Toggle { label, keys, .. } => Some((label.as_str(), keys.as_deref())),
                    MenuEntry::Submenu { label, .. } => Some((label.as_str(), None)),
                })
                .collect();
            assert_eq!(
                summary,
                vec![
                    Some(("Command Palette...", Some("Ctrl+Shift+P"))),
                    None,
                    Some(("Settings", Some("Ctrl+,"))),
                    Some(("Keyboard Shortcuts", Some("Ctrl+K Ctrl+S"))),
                ]
            );
        });

        let menu_bounds = vcx.debug_bounds("context-menu").expect("context menu should render");
        assert!(menu_bounds.top() < gear.top(), "upward menu extends above the gear");

        // Command Palette...
        let cmd_palette = vcx.debug_bounds("context-menu-item-0").expect("Command Palette item");
        vcx.simulate_click(cmd_palette.center(), Modifiers::none());
        vcx.run_until_parked();
        wb.read_with(vcx, |wb, _| {
            assert!(wb.context_menu.is_none());
            assert!(wb.quick.is_some(), "Command Palette opens quick input");
        });

        // Settings
        vcx.simulate_click(gear.center(), Modifiers::none());
        vcx.run_until_parked();
        let settings_item = vcx.debug_bounds("context-menu-item-2").expect("Settings item");
        vcx.simulate_click(settings_item.center(), Modifiers::none());
        vcx.run_until_parked();
        wb.read_with(vcx, |wb, _| {
            let active = wb.area.model.active().and_then(|id| wb.area.content.get(&id));
            assert!(matches!(active, Some(TabContent::Settings(_))), "Settings opens Settings editor");
        });

        // Keyboard Shortcuts
        vcx.simulate_click(gear.center(), Modifiers::none());
        vcx.run_until_parked();
        let kb_item = vcx.debug_bounds("context-menu-item-3").expect("Keyboard Shortcuts item");
        vcx.simulate_click(kb_item.center(), Modifiers::none());
        vcx.run_until_parked();
        wb.read_with(vcx, |wb, _| {
            let active = wb.area.model.active().and_then(|id| wb.area.content.get(&id));
            assert!(matches!(active, Some(TabContent::Keybindings(_))), "Keyboard Shortcuts opens Keybindings editor");
        });
    }
}
