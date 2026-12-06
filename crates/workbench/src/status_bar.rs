use crate::app::{Workbench, at};
use crate::colors::{color, color_or};
use crate::icons::icon;
use crate::layout::*;
use crate::scale::ui_scale;
use gpui::{Context, Div, Hsla, InteractiveElement, IntoElement, ParentElement, Styled, div, px};

const ITEM_RADIUS: f32 = 4.0;
const ITEM_PADDING_X: f32 = 5.0;
const ITEM_MARGIN_X: f32 = 3.0;
const EDGE_PADDING_X: f32 = 6.0;
const EDGE_MARGIN_X: f32 = 2.0;

fn item(s: f32, hover_bg: Hsla, hover_fg: Hsla) -> Div {
    div()
        .h_full()
        .mx(px(ITEM_MARGIN_X * s))
        .px(px(ITEM_PADDING_X * s))
        .rounded(px(ITEM_RADIUS * s))
        .flex()
        .items_center()
        .gap(px(4. * s))
        .hover(move |st| st.bg(hover_bg).text_color(hover_fg))
}

fn edge_item(s: f32, hover_bg: Hsla, hover_fg: Hsla) -> Div {
    div()
        .h_full()
        .px(px(EDGE_PADDING_X * s))
        .rounded(px(ITEM_RADIUS * s))
        .flex()
        .items_center()
        .gap(px(4. * s))
        .hover(move |st| st.bg(hover_bg).text_color(hover_fg))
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
        let hover_bg = color(cx, "statusBarItem.hoverBackground");
        let hover_fg = color_or(cx, &["statusBarItem.hoverForeground", "statusBar.foreground"]);
        at(r)
            .debug_selector(|| "status-bar".into())
            .bg(color(cx, bg))
            .text_color(fg)
            // Modern UI's floating-panels status bar: no top border, items inset 6 px across and 2 px down.
            .px(px(6. * s))
            .py(px(2. * s))
            .text_size(px(12. * s))
            .flex()
            .justify_between()
            .child(
                div()
                    .h_full()
                    .flex()
                    .child(
                        edge_item(s, hover_bg, hover_fg)
                            .ml(px(EDGE_MARGIN_X * s))
                            .debug_selector(|| "status-bar-first-left".into())
                            // VS Code paints statusBarItem.remoteBackground only while connected to a remote; edoctsur never is.
                            .child(icon("remote", 16. * s, fg)),
                    )
                    .child(item(s, hover_bg, hover_fg).child(icon("error", 16. * s, fg)).child("0").child(icon("warning", 16. * s, fg)).child("0")),
            )
            .child(
                div()
                    .h_full()
                    .flex()
                    .children(right.into_iter().map(|t| item(s, hover_bg, hover_fg).child(t)))
                    .child(
                        edge_item(s, hover_bg, hover_fg)
                            .mr(px(EDGE_MARGIN_X * s))
                            .debug_selector(|| "status-bar-last-right".into())
                            .child(icon("bell", 16. * s, fg)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::scale::UiScale;
    use edoctsur_theme::Theme;
    use gpui::TestAppContext;

    fn load_dark_2026() -> Theme {
        Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap()
    }

    #[gpui::test]
    fn status_bar_edge_items_have_symmetric_6px_padding(cx: &mut TestAppContext) {
        for s in [1.0_f32, 1.5_f32] {
            cx.update(|cx| {
                cx.set_global(ThemeGlobal(load_dark_2026()));
                cx.set_global(UiScale(s));
            });
            let (_wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
            vcx.run_until_parked();

            let first = vcx.debug_bounds("status-bar-first-left").expect("first left status item should render");
            let last = vcx.debug_bounds("status-bar-last-right").expect("last right status item should render");
            // 16 px codicon + 6 px padding on both sides (--vscode-spacing-size60) = 28 px * scale
            assert!((f32::from(first.size.width) - 28.0 * s).abs() < 0.5, "first left width {}", f32::from(first.size.width));
            assert!((f32::from(last.size.width) - 28.0 * s).abs() < 0.5, "last right width {}", f32::from(last.size.width));
        }
    }
}
