use crate::app::{Workbench, at};
use crate::colors::color;
use crate::icons::icon;
use crate::layout::*;
use crate::scale::ui_scale;
use gpui::{Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px, prelude::*};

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
        let top = ACTIVITY_VIEWS.iter().enumerate().map(|(i, (name, _))| {
            let active = self.activity == i;
            let hovered = !active && self.hover_activity == Some(i);
            let fg = if active { active_fg } else if hovered { hover_fg } else { dim };
            div()
                .id(("activity", i))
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
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    if *over {
                        this.hover_activity = Some(i);
                    } else if this.hover_activity == Some(i) {
                        this.hover_activity = None;
                    }
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // clicking the active item hides the side bar, any other shows it
                    this.layout.sidebar_visible = !(this.activity == i && this.layout.sidebar_visible);
                    this.activity = i;
                    this.show_references = false;
                    cx.notify();
                }))
        });
        let bottom = BOTTOM.iter().map(|name| {
            div()
                .w_full()
                .h(px(ACTIVITY_BAR_WIDTH * s))
                .pt(px((ACTIVITY_BAR_WIDTH - PILL_SIZE - PILL_TOP_INSET) * s))
                .pb(px(PILL_TOP_INSET * s))
                .flex()
                .justify_center()
                .child(pill().child(icon(name, 24. * s, dim)))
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
}
