use crate::app::{Workbench, at};
use crate::colors::{color, color_or};
use crate::icons::icon;
use crate::layout::*;
use crate::lsp::LanguageServersGlobal;
use crate::scale::ui_scale;
use gpui::{Context, Div, Hsla, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px};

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
        let (errors, warnings) = cx
            .try_global::<LanguageServersGlobal>()
            .map(|g| g.0.read(cx).diagnostics().counts())
            .unwrap_or((0, 0));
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
                    .child(
                        item(s, hover_bg, hover_fg)
                            .id("status-bar-problems")
                            .debug_selector(|| "status-bar-problems".into())
                            .child(icon("error", 16. * s, fg))
                            .child(div().debug_selector(move || format!("status-bar-errors:{errors}")).child(errors.to_string()))
                            .child(icon("warning", 16. * s, fg))
                            .child(div().debug_selector(move || format!("status-bar-warnings:{warnings}")).child(warnings.to_string()))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.run_command("workbench.actions.view.problems", window, cx);
                            })),
                    )
                    .children(self.chord_message.clone().map(|m| {
                        div().h_full().flex().items_center().mx(px(ITEM_MARGIN_X * s)).px(px(ITEM_PADDING_X * s)).child(m)
                    })),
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

    #[gpui::test]
    fn status_bar_shows_counts_and_clicking_it_opens_problems(cx: &mut TestAppContext) {
        use crate::lsp::test_support::{count_method, wait_until_vcx, with_syntax, write_script};
        use crate::lsp::{LanguageServers, LanguageServersGlobal};
        use edoctsur_lsp::uri::path_to_uri;
        use gpui::{AppContext, Modifiers};
        use serde_json::json;
        use std::fs;

        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "fn main() {}\n").unwrap();
        let uri = path_to_uri(&file);

        let (cmd, log) = write_script(
            dir.path(),
            "sb.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"send": {
                    "jsonrpc": "2.0",
                    "method": "textDocument/publishDiagnostics",
                    "params": {
                        "uri": uri.as_str(),
                        "diagnostics": [
                            {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 2}}, "severity": 1, "message": "e1"},
                            {"range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 7}}, "severity": 1, "message": "e2"},
                            {"range": {"start": {"line": 0, "character": 8}, "end": {"line": 0, "character": 9}}, "severity": 2, "message": "w1"}
                        ]
                    }
                }},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
            wb.panel_tab = 1; // start on Output, panel closed
            wb.open_path(file.clone(), false, window, cx);
            wb
        });

        wait_until_vcx(vcx, |vcx| {
            count_method(&log, "textDocument/didOpen") == 1
                && servers.read_with(vcx, |s, _| s.diagnostics().counts() == (2, 1))
        });

        vcx.run_until_parked();
        assert!(vcx.debug_bounds("status-bar-errors:2").is_some(), "expected 2 errors in status bar");
        assert!(vcx.debug_bounds("status-bar-warnings:1").is_some(), "expected 1 warning in status bar");

        let btn = vcx
            .debug_bounds("status-bar-problems")
            .expect("status-bar-problems button should render");
        assert!(!wb.read_with(vcx, |wb, _| wb.layout.panel_visible));

        vcx.simulate_click(btn.center(), Modifiers::none());
        vcx.run_until_parked();

        assert!(wb.read_with(vcx, |wb, _| wb.layout.panel_visible));
        assert_eq!(wb.read_with(vcx, |wb, _| wb.panel_tab), 0);

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }
}
