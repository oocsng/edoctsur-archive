use crate::app::{StatusInfo, Workbench, at};
use crate::colors::{color, color_or, hsla, rgba_or};
use crate::context_menu::{ContextMenu, MenuAction, MenuEntry};
use std::rc::Rc;
use crate::exthost::ExtHostGlobal;
use crate::exthost::status::{
    ERROR_BG_KEY, ExtStatusEntry, LanguageStatusItem, WARNING_BG_KEY, execute_status_command, pinned_language_statuses,
    toggle_pinned_language_status,
};
use crate::find_widget::tooltip_text;
use crate::icons::{icon, render_codicon_text};
use crate::layout::*;
use crate::notifications::Severity;
use crate::scale::ui_scale;
use edoctsur_theme::Rgba;
use gpui::{
    AnyElement, App, BoxShadow, Context, Div, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, deferred, div, point,
    prelude::*, px,
};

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

pub(crate) fn selection_label(s: &StatusInfo) -> String {
    if s.selections > 1 {
        if s.selected_chars > 0 {
            format!("{} selections ({} characters selected)", s.selections, s.selected_chars)
        } else {
            format!("{} selections", s.selections)
        }
    } else if s.selected_chars > 0 {
        format!("Ln {}, Col {} ({} selected)", s.line + 1, s.column + 1, s.selected_chars)
    } else {
        format!("Ln {}, Col {}", s.line + 1, s.column + 1)
    }
}

fn resolve_entry_color(spec: &str, cx: &App) -> Option<Hsla> {
    if spec.starts_with('#') {
        Rgba::parse(spec).map(hsla)
    } else {
        rgba_or(cx, &[spec]).map(hsla)
    }
}

fn render_ext_entry(
    entry: &ExtStatusEntry,
    s: f32,
    default_fg: Hsla,
    default_hover_bg: Hsla,
    default_hover_fg: Hsla,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let (bg, mut fg, hover_bg, hover_fg) = match entry.background.as_deref() {
        Some(ERROR_BG_KEY) => (
            Some(color(cx, ERROR_BG_KEY)),
            color_or(cx, &["statusBarItem.errorForeground", "statusBar.foreground"]),
            color_or(cx, &["statusBarItem.errorHoverBackground", "statusBarItem.hoverBackground"]),
            color_or(cx, &["statusBarItem.errorHoverForeground", "statusBarItem.errorForeground", "statusBar.foreground"]),
        ),
        Some(WARNING_BG_KEY) => (
            Some(color(cx, WARNING_BG_KEY)),
            color_or(cx, &["statusBarItem.warningForeground", "statusBar.foreground"]),
            color_or(cx, &["statusBarItem.warningHoverBackground", "statusBarItem.hoverBackground"]),
            color_or(cx, &["statusBarItem.warningHoverForeground", "statusBarItem.warningForeground", "statusBar.foreground"]),
        ),
        _ => (None, default_fg, default_hover_bg, default_hover_fg),
    };
    if let Some(ref c) = entry.color
        && let Some(resolved) = resolve_entry_color(c, cx)
    {
        fg = resolved;
    }

    let id = entry.id.clone();
    let selector_id = id.clone();
    let elem_id = SharedString::from(format!("status-bar-ext:{id}"));
    let mut el = item(s, hover_bg, hover_fg)
        .id(elem_id)
        .debug_selector(move || format!("status-bar-ext:{selector_id}"))
        .text_color(fg)
        .when_some(bg, |d, b| d.bg(b))
        .child(render_codicon_text(&id, &entry.text, 14.0 * s, fg));

    if let Some(ref tip) = entry.tooltip {
        el = el.tooltip(tooltip_text(tip.clone()));
    }
    if let Some((cmd_id, args)) = entry.command.clone() {
        el = el.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
            execute_status_command(&cmd_id, args.clone(), this, window, cx);
        }));
    }
    el.into_any_element()
}

fn language_status_icon(items: &[LanguageStatusItem]) -> &'static str {
    if items.iter().any(|i| i.severity == Severity::Error) {
        "bracket-error"
    } else if items.iter().any(|i| i.severity == Severity::Warning) {
        "bracket-dot"
    } else {
        "bracket"
    }
}

impl Workbench {
    pub(crate) fn active_language_statuses(&self, cx: &App) -> Vec<LanguageStatusItem> {
        let Some(view) = self.area.active_view() else {
            return Vec::new();
        };
        let mut items: Vec<LanguageStatusItem> = cx
            .try_global::<ExtHostGlobal>()
            .map(|eh| {
                let v = view.read(cx);
                let lang_id = v.language_id();
                let scheme = if v.path.is_some() { "file" } else { "untitled" };
                eh.0.read(cx)
                    .status()
                    .matching_language_statuses(lang_id, scheme, v.path.as_deref())
                    .into_iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        if let Some(fmt_status) = crate::lsp::apply::formatter_language_status(view, cx) {
            items.push(fmt_status);
            items.sort_by_key(|i| {
                std::cmp::Reverse(match i.severity {
                    Severity::Info => 0u8,
                    Severity::Warning => 1,
                    Severity::Error => 2,
                })
            });
        }
        items
    }

    fn render_language_status_hover(
        &self,
        items: &[LanguageStatusItem],
        s: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bg = color_or(cx, &["editorHoverWidget.background", "editorWidget.background"]);
        let fg = color_or(cx, &["editorHoverWidget.foreground", "foreground"]);
        let border = color_or(cx, &["editorHoverWidget.border", "widget.border"]);
        let link_fg = color_or(cx, &["textLink.foreground", "foreground"]);
        let shadow_color = rgba_or(cx, &["widget.shadow"])
            .map(hsla)
            .unwrap_or_else(|| gpui::hsla(0.0, 0.0, 0.0, 0.36));

        let pinned = pinned_language_statuses(cx);
        let rows: Vec<AnyElement> = items
            .iter()
            .enumerate()
            .map(|(idx, st)| {
                let cmd = st.command.clone();
                let label_text = st.label.clone();
                let detail_text = st.detail.clone();
                let sev_color = match st.severity {
                    Severity::Error => color_or(cx, &["notificationsErrorIcon.foreground", "editorError.foreground"]),
                    Severity::Warning => color_or(cx, &["notificationsWarningIcon.foreground", "editorWarning.foreground"]),
                    Severity::Info => fg,
                };
                div()
                    .debug_selector(move || format!("language-status-item:{idx}"))
                    .py(px(4.0 * s))
                    .px(px(8.0 * s))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0 * s))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0 * s))
                            .text_color(sev_color)
                            .child(render_codicon_text(&format!("ls-{idx}"), &label_text, 14.0 * s, sev_color))
                            .when(!detail_text.is_empty(), |d| {
                                d.child(div().opacity(0.75).text_color(fg).child(detail_text))
                            }),
                    )
                    .when_some(cmd, |d, (title, cmd_id, args)| {
                        d.child(
                            div()
                                .id(("language-status-cmd", idx))
                                .debug_selector(move || format!("language-status-cmd:{idx}"))
                                .text_color(link_fg)
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.language_status_hover = false;
                                        execute_status_command(&cmd_id, args.clone(), this, window, cx);
                                        cx.notify();
                                    }),
                                )
                                .child(title),
                        )
                    })
                    .child({
                        let id = st.id.clone();
                        let pinned = pinned.contains(&id);
                        div()
                            .id(("language-status-pin", idx))
                            .debug_selector(move || format!("language-status-pin:{idx}"))
                            .flex_none()
                            .cursor_pointer()
                            .tooltip(tooltip_text(if pinned { "Remove from Status Bar" } else { "Add to Status Bar" }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    toggle_pinned_language_status(&id, cx);
                                    cx.notify();
                                }),
                            )
                            .child(icon(if pinned { "pinned" } else { "pin" }, 14.0 * s, fg))
                    })
                    .into_any_element()
            })
            .collect();

        deferred(
            div()
                .id("language-status-hover")
                .debug_selector(|| "language-status-hover".into())
                .absolute()
                .right_0()
                .bottom(px(STATUS_BAR_HEIGHT * s))
                .min_w(px(220.0 * s))
                .py(px(4.0 * s))
                .rounded(px(4.0 * s))
                .bg(bg)
                .text_color(fg)
                .text_size(px(12.0 * s))
                .border_1()
                .border_color(border)
                .shadow(vec![BoxShadow {
                    color: shadow_color,
                    offset: point(px(0.0), px(2.0 * s)),
                    blur_radius: px(8.0 * s),
                    spread_radius: px(0.0),
                    inset: false,
                }])
                .occlude()
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    if this.language_status_hover {
                        this.language_status_hover = false;
                        cx.notify();
                    }
                }))
                .children(rows),
        )
        .with_priority(2)
        .into_any_element()
    }

    pub(crate) fn render_status_bar(&self, r: Rect, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let bg = if self.folder.is_some() { "statusBar.background" } else { "statusBar.noFolderBackground" };
        let right: Vec<String> = match &self.status {
            Some(s) => vec![
                selection_label(s),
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
        let diags = self.all_diagnostics(cx);
        let (errors, warnings) = diags.counts();
        let infos = diags.info_count();

        let (ext_left, ext_right): (Vec<ExtStatusEntry>, Vec<ExtStatusEntry>) = cx
            .try_global::<ExtHostGlobal>()
            .map(|g| {
                let st = g.0.read(cx);
                let left = st.status().sorted_entries(true).into_iter().cloned().collect();
                let right = st.status().sorted_entries(false).into_iter().cloned().collect();
                (left, right)
            })
            .unwrap_or_default();

        let ext_left_els: Vec<AnyElement> = ext_left
            .iter()
            .map(|e| render_ext_entry(e, s, fg, hover_bg, hover_fg, cx))
            .collect();
        // Code-OSS's editor items span priorities 100.5 (selection) to 100.1 (mode); higher sits further left.
        // shortcut: an extension item between 100.1 and 100.5 goes after the editor items, split them if one shows up.
        let (ext_right_before, ext_right_after): (Vec<AnyElement>, Vec<AnyElement>) = {
            let (before, after): (Vec<&ExtStatusEntry>, Vec<&ExtStatusEntry>) =
                ext_right.iter().partition(|e| e.priority > 100.5);
            let render = |v: Vec<&ExtStatusEntry>, cx: &mut Context<Self>| {
                v.into_iter().map(|e| render_ext_entry(e, s, fg, hover_bg, hover_fg, cx)).collect()
            };
            (render(before, cx), render(after, cx))
        };

        let mut right_rest = right;
        let language_mode = right_rest.pop();
        let lang_statuses = self.active_language_statuses(cx);
        // Pinned items get their own entry right of the mode (`languageStatus.ts`), which also shows their progress.
        let pinned_els: Vec<AnyElement> = self
            .pinned_language_entries(cx)
            .iter()
            .map(|e| {
                // Code-OSS's "Hide '{name}'": hiding a pinned item unpins it (`languageStatus.ts`).
                // shortcut: the rest of the status bar menu (per-entry visibility, Hide Status Bar) is not built.
                let (id, label) = (e.id.clone(), format!("Hide '{}'", e.name));
                div()
                    .h_full()
                    .flex()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let id = id.clone();
                            let run: MenuAction = Rc::new(move |_, _, cx| toggle_pinned_language_status(&id, cx));
                            let entries = vec![MenuEntry::Action { label: label.clone(), keys: None, enabled: true, run }];
                            this.show_context_menu(
                                ContextMenu { at: ev.position, entries, above: true, open_submenu: None, anchor: None },
                                cx,
                            );
                        }),
                    )
                    .child(render_ext_entry(e, s, fg, hover_bg, hover_fg, cx))
                    .into_any_element()
            })
            .collect();
        let lang_status_el = (!lang_statuses.is_empty()).then(|| {
            let ic = language_status_icon(&lang_statuses);
            let pinned = pinned_language_statuses(cx);
            let busy = lang_statuses.iter().any(|i| i.busy && !pinned.contains(&i.id));
            let hover_popup = self
                .language_status_hover
                .then(|| self.render_language_status_hover(&lang_statuses, s, cx));
            div()
                .id("status-bar-language-status-wrap")
                .relative()
                .h_full()
                .flex()
                .items_center()
                .on_hover(cx.listener(|this, hovered, _, cx| {
                    if *hovered && !this.language_status_hover {
                        this.language_status_hover = true;
                        cx.notify();
                    }
                }))
                .child(
                    item(s, hover_bg, hover_fg)
                        .id("status-bar-language-status")
                        .debug_selector(|| "status-bar-language-status".into())
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.language_status_hover = true;
                            cx.notify();
                        }))
                        .child(if busy {
                            div()
                                .debug_selector(|| "language-status-busy".into())
                                .child(render_codicon_text("language-status", "$(loading~spin)", 14.0 * s, fg))
                                .into_any_element()
                        } else {
                            icon(ic, 14.0 * s, fg).into_any_element()
                        }),
                )
                .children(hover_popup)
        });

        let profiler_el = cx
            .try_global::<ExtHostGlobal>()
            .and_then(|g| g.0.read(cx).profiler().status_bar_text())
            .map(|text| {
                item(s, hover_bg, hover_fg)
                    .id("status-bar-profiler")
                    .debug_selector(|| "status-bar-profiler".into())
                    .cursor_pointer()
                    .tooltip(tooltip_text("Click to stop profiling.".to_string()))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run_command("workbench.action.extensionHostProfiler.stop", window, cx);
                    }))
                    .child(render_codicon_text("status-profiler", &format!("$(loading~spin) {text}"), 14.0 * s, fg))
            });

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
                            // Code-OSS adds the info count only when there are infos.
                            .when(infos > 0, |d| {
                                d.child(icon("info", 16. * s, fg))
                                    .child(div().debug_selector(move || format!("status-bar-infos:{infos}")).child(infos.to_string()))
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.run_command("workbench.actions.view.problems", window, cx);
                            })),
                    )
                    .children(ext_left_els)
                    .children(
                        self.chord_message
                            .as_ref()
                            .or(self.status_message.as_ref())
                            .cloned()
                            .map(|m| {
                                div()
                                    .debug_selector(|| "status-bar-message".into())
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .mx(px(ITEM_MARGIN_X * s))
                                    .px(px(ITEM_PADDING_X * s))
                                    .child(m)
                            }),
                    ),
            )
            .child(
                div()
                    .h_full()
                    .flex()
                    .children(ext_right_before)
                    // Code-OSS anchors the language status just left of the language mode item.
                    .children(right_rest.into_iter().map(|t| item(s, hover_bg, hover_fg).child(t)))
                    .children(lang_status_el)
                    .children(language_mode.map(|t| item(s, hover_bg, hover_fg).child(t)))
                    .children(pinned_els)
                    .children(ext_right_after)
                    .children(profiler_el)
                    .child(
                        edge_item(s, hover_bg, hover_fg)
                            .id("status-bar-notifications")
                            .mr(px(EDGE_MARGIN_X * s))
                            .debug_selector(|| "status-bar-last-right".into())
                            .cursor_pointer()
                            .tooltip(tooltip_text(self.notification_bell_tooltip()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_notifications_center(cx);
                            }))
                            .child(icon(self.notification_bell_icon(), 16. * s, fg)),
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

    #[gpui::test]
    fn status_bar_selection_labels(cx: &mut TestAppContext) {
        use crate::editor_view::EditorView;
        use edoctsur_editor::{Command, EditorState, Selection};
        use edoctsur_text::{Buffer, Position};
        use gpui::AppContext;

        let make_view = |bytes: &[u8], sels: Vec<Selection>, cx: &mut TestAppContext| {
            let mut state = EditorState::new(Buffer::from_bytes(bytes).unwrap());
            state.exec(Command::SetCursors(sels));
            let view = cx.new(|cx| EditorView::new(state, None, cx));
            let status = view.read_with(cx, |v, _| v.status());
            selection_label(&status)
        };

        let p = |line, column| Position { line, column };

        assert_eq!(make_view(b"foo", vec![Selection::caret(p(0, 0))], cx), "Ln 1, Col 1");
        assert_eq!(make_view(b"foo", vec![Selection { anchor: p(0, 0), head: p(0, 3) }], cx), "Ln 1, Col 4 (3 selected)");
        // Selection crossing one line break in a CRLF buffer counts the break as 2 ("a\r\nb" = 4).
        assert_eq!(make_view(b"a\r\nb", vec![Selection { anchor: p(0, 0), head: p(1, 1) }], cx), "Ln 2, Col 2 (4 selected)");
        // Emoji is 2 UTF-16 code units (col 0..2) but 1 Unicode code point.
        assert_eq!(make_view("\u{1f600}".as_bytes(), vec![Selection { anchor: p(0, 0), head: p(0, 2) }], cx), "Ln 1, Col 3 (1 selected)");
        assert_eq!(make_view(b"foo\nbar", vec![Selection::caret(p(0, 0)), Selection::caret(p(1, 0))], cx), "2 selections");
        assert_eq!(
            make_view(
                b"foo\nbar",
                vec![Selection { anchor: p(0, 0), head: p(0, 3) }, Selection { anchor: p(1, 0), head: p(1, 3) }],
                cx,
            ),
            "2 selections (6 characters selected)",
        );
    }
}
