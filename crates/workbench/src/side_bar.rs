use crate::activity_bar::ACTIVITY_VIEWS;
use crate::app::{Workbench, at};
use crate::colors::color;
use crate::layout::*;
use gpui::{Context, IntoElement, ParentElement, Styled, div, prelude::*, px};

impl Workbench {
    pub(crate) fn render_side_bar(&mut self, r: Rect, cx: &mut Context<Self>) -> impl IntoElement {
        let title = ACTIVITY_VIEWS[self.activity].1;
        at(r)
            .bg(color(cx, "sideBar.background"))
            .text_color(color(cx, "sideBar.foreground"))
            .border_r_1()
            .border_color(color(cx, "sideBar.border"))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(TAB_HEIGHT))
                    .flex_none()
                    .flex()
                    .items_center()
                    .pl(px(20.))
                    .text_size(px(11.))
                    .text_color(color(cx, "sideBarTitle.foreground"))
                    .child(title),
            )
            .when(self.activity == 0, |d| d.child(div().flex_1().min_h_0().child(self.render_explorer(cx))))
    }
}
