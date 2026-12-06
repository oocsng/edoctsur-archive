//! The tab strip and the area under it.
use super::TabContent;
use super::model::TabInfo;
use crate::app::{Workbench, at};
use crate::colors::color;
use crate::file_icons;
use crate::icons::icon;
use crate::layout::*;
use crate::scale::ui_scale;
use gpui::{AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, StatefulInteractiveElement, Styled, div, prelude::*, px};

impl Workbench {
    pub(crate) fn render_editor_area(&mut self, r: Rect, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let tabs: Vec<TabInfo> = self.area.model.tabs().to_vec();
        let body = match self.area.model.active().and_then(|id| self.area.content.get(&id)) {
            Some(TabContent::Text(v)) => div().size_full().child(v.clone()).into_any_element(),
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
        let mut tab_els = vec![];
        for (i, t) in tabs.iter().enumerate() {
            tab_els.push(self.render_tab(t, i == 0, inner_r, cx));
        }
        let strip = (!tabs.is_empty()).then(|| {
            div()
                .id("tabs")
                .h(px(TAB_HEIGHT * s))
                .flex_none()
                .flex()
                .overflow_hidden()
                .rounded_t(px(inner_r))
                .bg(color(cx, "editorGroupHeader.tabsBackground"))
                .border_b_1()
                .border_color(color(cx, "editorGroupHeader.tabsBorder"))
                .children(tab_els)
        });
        at(r)
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(CARD_RADIUS * s))
            .border_1()
            .border_color(color(cx, "editor.border"))
            .bg(color(cx, "editor.background"))
            .children(strip)
            .child(div().flex_1().min_h_0().child(body))
    }

    fn render_tab(&self, t: &TabInfo, is_first: bool, inner_r: f32, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let id = t.id;
        let active = self.area.model.active() == Some(id);
        let hovered = self.area.hover_tab == Some(id);
        let (bg, fg) = if active { ("tab.activeBackground", "tab.activeForeground") } else { ("tab.inactiveBackground", "tab.inactiveForeground") };
        let fg = color(cx, fg);
        let hover_bg = color(cx, "tab.hoverBackground");
        // The close button: shown on the active tab and under the pointer; a dirty tab shows a dot until hovered.
        let glyph = match (t.dirty, hovered) {
            (true, false) => Some("circle-filled"),
            _ if active || hovered => Some("close"),
            _ => None,
        };
        let file_icon = t.path.is_some().then(|| file_icons::file_icon(cx, &t.title, fg)).flatten();
        div()
            .id(("tab", id as usize))
            .relative()
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .pl(px(10. * s))
            .pr(px(4. * s))
            .gap(px(6. * s))
            .when(is_first, |d| d.rounded_tl(px(inner_r)))
            .bg(color(cx, bg))
            .text_color(fg)
            .text_size(px(13. * s))
            .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
            .children(file_icon)
            .child(div().when(t.preview, |d| d.italic()).child(t.title.clone()))
            .child(
                div()
                    .id(("tab-close", id as usize))
                    .w(px(20. * s))
                    .h(px(20. * s))
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(glyph.map(|g| icon(g, 16. * s, fg)))
                    // keep the tab itself from also seeing this press as the start of a click
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| this.close_tab(id, window, cx))),
            )
            .child(div().absolute().top_0().right_0().w(px(1.)).h_full().bg(color(cx, "tab.border")))
            .when(active, |d| d.child(div().absolute().top_0().left(px(if is_first { inner_r } else { 0. })).right_0().h(px(1.)).bg(color(cx, "tab.activeBorderTop"))))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over {
                    this.area.hover_tab = Some(id);
                } else if this.area.hover_tab == Some(id) {
                    this.area.hover_tab = None;
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, window, cx| this.close_tab(id, window, cx)))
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
