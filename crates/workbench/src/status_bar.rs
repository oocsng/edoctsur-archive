use crate::app::{Workbench, at};
use crate::colors::color;
use crate::icons::icon;
use crate::layout::*;
use crate::scale::ui_scale;
use gpui::{Context, Div, InteractiveElement, IntoElement, ParentElement, Styled, div, px};

fn item(s: f32) -> Div {
    div().h_full().px(px(5. * s)).flex().items_center().gap(px(4. * s))
}

impl Workbench {
    pub(crate) fn render_status_bar(&self, r: Rect, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let bg = if self.folder.is_some() { "statusBar.background" } else { "statusBar.noFolderBackground" };
        let right: Vec<String> = match &self.status {
            Some(s) => vec![
                format!("Ln {}, Col {}", s.line + 1, s.column + 1),
                format!("Spaces: {}", s.spaces),
                s.encoding.clone(),
                s.eol.to_string(),
                s.language.clone(),
            ],
            None => vec![],
        };
        let fg = color(cx, "statusBar.foreground");
        at(r)
            .debug_selector(|| "status-bar".into())
            .bg(color(cx, bg))
            .text_color(fg)
            .border_t_1()
            .border_color(color(cx, "statusBar.border"))
            .text_size(px(12. * s))
            .flex()
            .justify_between()
            .child(
                div()
                    .h_full()
                    .flex()
                    .child(
                        div()
                            .h_full()
                            .w(px(STATUS_BAR_HEIGHT * s))
                            .flex()
                            .items_center()
                            .justify_center()
                            // VS Code paints statusBarItem.remoteBackground only while connected to a remote; edoctsur never is.
                            .child(icon("remote", 16. * s, fg)),
                    )
                    .child(item(s).child(icon("error", 16. * s, fg)).child("0").child(icon("warning", 16. * s, fg)).child("0")),
            )
            .child(div().h_full().flex().children(right.into_iter().map(|t| item(s).child(t))).child(item(s).child(icon("bell", 16. * s, fg))))
    }
}
