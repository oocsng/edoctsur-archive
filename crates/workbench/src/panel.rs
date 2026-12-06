use crate::app::{Workbench, at};
use crate::colors::color;
use crate::layout::*;
use crate::scale::ui_scale;
use gpui::{Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px};

const TABS: &[&str] = &["PROBLEMS", "OUTPUT", "DEBUG CONSOLE", "TERMINAL", "PORTS"];

impl Workbench {
    pub(crate) fn render_panel(&self, r: Rect, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let (on, off, line) = (color(cx, "panelTitle.activeForeground"), color(cx, "panelTitle.inactiveForeground"), color(cx, "panelTitle.activeBorder"));
        let tabs = TABS.iter().enumerate().map(|(i, name)| {
            let active = self.panel_tab == i;
            div()
                .id(("panel-tab", i))
                .h_full()
                .px(px(10. * s))
                .flex()
                .items_center()
                .text_size(px(11. * s))
                .text_color(if active { on } else { off })
                .hover(move |s| s.text_color(on))
                .border_b_1()
                .border_color(if active { line } else { gpui::transparent_black() })
                .child(*name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.panel_tab = i;
                    cx.notify();
                }))
        });
        at(r)
            .bg(color(cx, "panel.background"))
            .border_t_1()
            .border_color(color(cx, "panel.border"))
            .flex()
            .flex_col()
            .child(div().h(px(TAB_HEIGHT * s)).flex_none().flex().pl(px(10. * s)).children(tabs))
    }
}
