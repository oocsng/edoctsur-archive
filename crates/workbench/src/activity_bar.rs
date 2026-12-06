use crate::app::{Workbench, at};
use crate::colors::color;
use crate::icons::icon;
use crate::layout::*;
use crate::scale::ui_scale;
use gpui::{Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px, prelude::*};

pub const ACTIVITY_VIEWS: &[(&str, &str)] =
    &[("files", "EXPLORER"), ("search", "SEARCH"), ("source-control", "SOURCE CONTROL"), ("debug-alt", "RUN AND DEBUG"), ("extensions", "EXTENSIONS")];
const BOTTOM: &[&str] = &["account", "settings-gear"];

impl Workbench {
    pub(crate) fn render_activity_bar(&self, r: Rect, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let (fg, dim, border) = (color(cx, "activityBar.foreground"), color(cx, "activityBar.inactiveForeground"), color(cx, "activityBar.activeBorder"));
        let slot = || div().relative().w(px(ACTIVITY_BAR_WIDTH * s)).h(px(ACTIVITY_BAR_WIDTH * s)).flex().items_center().justify_center();
        let top = ACTIVITY_VIEWS.iter().enumerate().map(|(i, (name, _))| {
            let active = self.activity == i;
            let shade = if active || self.hover_activity == Some(i) { fg } else { dim };
            slot()
                .id(("activity", i))
                .when(active, |d| d.child(div().absolute().left_0().top_0().h_full().w(px(2. * s)).bg(border)))
                .child(icon(name, 24. * s, shade))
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
                    cx.notify();
                }))
        });
        let bottom = BOTTOM.iter().map(|name| slot().child(icon(name, 24. * s, dim)));
        at(r)
            .bg(color(cx, "activityBar.background"))
            .border_r_1()
            .border_color(color(cx, "activityBar.border"))
            .flex()
            .flex_col()
            .justify_between()
            .child(div().flex().flex_col().children(top))
            .child(div().flex().flex_col().children(bottom))
    }
}
