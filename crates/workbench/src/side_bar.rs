use crate::activity_bar::ACTIVITY_VIEWS;
use crate::app::{Workbench, at};
use crate::colors::color;
use crate::layout::*;
use crate::scale::ui_scale;
use gpui::{Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px};

impl Workbench {
    pub(crate) fn render_side_bar(&mut self, r: Rect, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let ext_panes = (!self.show_references && self.activity == 4).then(|| self.extension_panes(cx));
        let lone = ext_panes.as_ref().filter(|p| p.len() == 1).map(|p| p[0].pane);
        // Code-OSS mergeViewWithContainerWhenSingleView: a lone pane's title joins the container's.
        let title: SharedString = match lone {
            _ if self.show_references => "References".into(),
            Some(pane) => format!("{}: {}", ACTIVITY_VIEWS[4].1, pane.title()).into(),
            None => ACTIVITY_VIEWS[self.activity].1.into(),
        };
        at(r)
            .overflow_hidden()
            .bg(color(cx, "surface.background"))
            .text_color(color(cx, "sideBar.foreground"))
            .border_t_1()
            .border_r_1()
            .border_b_1()
            .border_color(color(cx, "surface.border"))
            .rounded_r(px(CARD_RADIUS * s))
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector({
                        let title = title.clone();
                        move || format!("sidebar-title:{title}")
                    })
                    .h(px(SIDEBAR_TITLE_HEIGHT * s))
                    .flex_none()
                    .flex()
                    .items_center()
                    .pl(px(12. * s))
                    .text_size(px(12. * s))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(cx, "sideBarTitle.foreground"))
                    .child(title)
                    .when(!self.show_references && self.activity == 1, |d| d.child(self.render_search_title_actions(cx)))
                    .when(!self.show_references && self.activity == 4, |d| d.child(self.render_extension_title_actions(lone, cx))),
            )
            .when(self.show_references, |d| d.child(div().flex_1().min_h_0().child(self.render_references(cx))))
            .when(!self.show_references && self.activity == 0, |d| d.child(div().flex_1().min_h_0().child(self.render_explorer(cx))))
            .when(!self.show_references && self.activity == 1, |d| d.child(div().flex_1().min_h_0().child(self.render_search_view(cx))))
            .when_some(ext_panes, |d, panes| d.child(div().flex_1().min_h_0().child(self.render_extensions_view(r.w / s, panes, cx))))
    }
}
