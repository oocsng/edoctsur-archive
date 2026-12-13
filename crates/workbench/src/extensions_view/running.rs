//! "Running Extensions" (`abstractRuntimeExtensionsEditor.ts`, `runtimeExtensionsEditor.ts`, and `runtimeExtensionsEditor.css`).

use super::{item, menu_of};
use crate::app::Workbench;
use crate::colors::color;
use crate::editor_area::TabContent;
use crate::exthost::profiler::ProfileSessionState;
use crate::exthost::{Activation, ExtHostGlobal, code_extensions};
use crate::find_widget::tooltip_text;
use crate::icons::icon;
use crate::scale::ui_scale;
use gpui::{
    AnyElement, App, ClipboardItem, Context, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, img, prelude::FluentBuilder, px,
    rgba,
};

const TITLE: &str = "Running Extensions";

/// One row.
pub(crate) struct Running {
    pub(crate) id: String,
    pub(crate) time: String,
    /// The hover over the time.
    pub(crate) why: String,
    pub(crate) profile_time: Option<String>,
    pub(crate) unresponsive: bool,
    profile_us: u64,
    total: u64,
    original_index: usize,
}

fn why(activation: &Activation) -> String {
    let Activation { event, by, .. } = activation;
    if event == "*" {
        return format!("Activated by {by} on start-up");
    }
    if let Some(glob) = event.strip_prefix("workspaceContainsTimeout:") {
        return format!("Activated by {by} because searching for {glob} took too long");
    }
    if let Some(name) = event.strip_prefix("workspaceContains:") {
        return format!("Activated by {by} because {} {name} exists in your workspace", if name.contains(['*', '?']) { "a file matching" } else { "file" });
    }
    if event == "onStartupFinished" {
        return format!("Activated by {by} after start-up finished");
    }
    if let Some(language) = event.strip_prefix("onLanguage:") {
        return format!("Activated by {by} because you opened a {language} file");
    }
    format!("Activated by {by} on {event}")
}

impl Workbench {
    /// What the host has started activating, sorted like Code-OSS (`abstractRuntimeExtensionsEditor.ts:184-203`).
    pub(crate) fn running_extensions(&self, cx: &App) -> Vec<Running> {
        let Some(host) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.read(cx)) else { return Vec::new() };
        let profile = host.profiler().last_profile();
        let mut rows: Vec<Running> = code_extensions(cx)
            .into_iter()
            .enumerate()
            .map(|(idx, e)| (idx, e.id.to_ascii_lowercase()))
            .filter(|(_, id)| host.has_started(id))
            .map(|(original_index, id)| {
                let (time, why_str, total) = match host.activation(&id) {
                    Some(a) => {
                        let kind = if a.startup { "Startup Activation" } else { "Activation" };
                        (format!("{kind}: {}ms", a.total()), why(a), a.total())
                    }
                    None => ("Activating...".into(), "Extension is activating...".into(), 0),
                };
                let (profile_us, profile_time) = match profile {
                    Some(p) => {
                        let us = p.time_for(&id);
                        (us, Some(format!("Profile: {:.2}ms", us as f64 / 1000.0)))
                    }
                    None => (0, None),
                };
                let unresponsive = host.profiler().is_unresponsive(&id);
                Running { id, time, why: why_str, profile_time, unresponsive, profile_us, total, original_index }
            })
            .collect();
        rows.sort_by(|a, b| {
            b.unresponsive
                .cmp(&a.unresponsive)
                .then_with(|| b.profile_us.cmp(&a.profile_us))
                .then_with(|| b.total.cmp(&a.total))
                .then_with(|| a.original_index.cmp(&b.original_index))
        });
        rows
    }

    /// EditorTitle navigation actions for Running Extensions (`runtimeExtensionsEditor.ts` + `debugExtensionHostAction.ts`).
    pub(crate) fn render_running_extensions_title_actions(
        &self,
        s: f32,
        fg: Hsla,
        hover_bg: Hsla,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (state, has_profile) = cx
            .try_global::<ExtHostGlobal>()
            .map(|g| {
                let p = g.0.read(cx).profiler();
                (p.state(), p.last_profile().is_some())
            })
            .unwrap_or((ProfileSessionState::None, false));

        let make_btn = |id: &'static str, icon_name: &'static str, label: &'static str, cmd: &'static str, enabled: bool, cx: &mut Context<Self>| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex()
                .items_center()
                .justify_center()
                .size(px(22. * s))
                .rounded(px(5. * s))
                .when(enabled, |d| d.cursor_pointer().hover(move |st| st.bg(hover_bg)))
                .when(!enabled, |d| d.opacity(0.4))
                .tooltip(tooltip_text(label.to_string()))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(enabled, |d| {
                    d.on_click(cx.listener(move |wb, _, window, cx| {
                        wb.run_command(cmd, window, cx);
                    }))
                })
                .child(icon(icon_name, 16. * s, fg))
                .into_any_element()
        };

        let mut actions = Vec::with_capacity(3);
        if state == ProfileSessionState::Running {
            actions.push(make_btn(
                "running-action-stop-profile",
                "debug-stop",
                "Stop Extension Host Profile",
                "workbench.extensions.action.stopExtensionHostProfile",
                true,
                cx,
            ));
        } else {
            actions.push(make_btn(
                "running-action-start-profile",
                "circle-filled",
                "Start Extension Host Profile",
                "workbench.extensions.action.extensionHostProfile",
                state == ProfileSessionState::None,
                cx,
            ));
        }
        if has_profile {
            actions.push(make_btn(
                "running-action-save-profile",
                "save-all",
                "Save Extension Host Profile",
                "workbench.extensions.action.saveExtensionHostProfile",
                true,
                cx,
            ));
        }
        actions.push(make_btn(
            "running-action-debug-exthost",
            "debug-start",
            "Debug Extension Host In New Window",
            "workbench.extensions.action.debugExtensionHost",
            true,
            cx,
        ));
        actions
    }

    pub(crate) fn open_running_extensions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.area.content.iter().find(|(_, c)| matches!(c, TabContent::RunningExtensions)).map(|(&tab, _)| tab);
        match open {
            Some(tab) => self.area.model.activate(tab),
            // Code-OSS `RequiresModal`.
            None => return self.open_modal(TabContent::RunningExtensions, TITLE.to_string(), window, cx),
        }
        self.tabs_changed(true, window, cx);
    }

    pub(crate) fn render_running_extensions(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let dim = color(cx, "descriptionForeground");
        let hover = color(cx, "list.hoverBackground");
        let mut rows = Vec::new();
        for (i, row) in self.running_extensions(cx).into_iter().enumerate() {
            let entry = self.extension_entry(&row.id, cx);
            let errors = cx.try_global::<ExtHostGlobal>().map_or(0, |g| g.0.read(cx).runtime_errors(&row.id).len());
            // `.extension-icon .icon`: 36px; the <img> keeps its 16px margin beside this editor's 10px padding.
            let (picture, gap) = match self.extension_icon(&entry, cx) {
                Some(path) => (img(path).size(px(36. * s)).into_any_element(), 26.),
                None => (icon("extensions-large", 36. * s, color(cx, "icon.foreground")).into_any_element(), 16.),
            };
            let version = installed_version(&row.id, cx);
            let id = row.id.clone();
            let profile_sel = format!("running-profile:{id}");
            let selector = format!("running-row:{id}");
            let name: String = entry.display_name.chars().take(50).collect();
            let unresponsive = row.unresponsive;
            let profile_time = row.profile_time;
            rows.push(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .flex_none()
                    .h(px(70. * s))
                    .px(px(20. * s))
                    .flex()
                    .when(i % 2 == 1, |d| d.bg(rgba(0x82828214)))
                    .hover(move |d| d.bg(hover))
                    .child(div().flex_none().flex().items_center().pr(px(gap * s)).child(picture))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pt(px(12. * s))
                            .pb(px(8. * s))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(name))
                                    .child(div().pl(px(8. * s)).text_size(px(10. * s)).text_color(dim).child(version)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10. * s))
                                    .children(unresponsive.then(|| {
                                        let alert = icon("alert", 14. * s, color(cx, "icon.foreground"));
                                        div()
                                            .id(SharedString::from(format!("running-unresponsive:{id}")))
                                            .debug_selector({
                                                let id = id.clone();
                                                move || format!("running-unresponsive:{id}")
                                            })
                                            .flex()
                                            .items_center()
                                            .gap(px(4. * s))
                                            .tooltip(tooltip_text("Extension has caused the extension host to freeze.".to_string()))
                                            .child(alert)
                                            .child("Unresponsive")
                                    }))
                                    .children((errors > 0).then(|| {
                                        let bug = icon("bug", 14. * s, color(cx, "icon.foreground"));
                                        div().flex().items_center().gap(px(4. * s)).child(bug).child(format!("{errors} uncaught errors"))
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .items_end()
                            .pt(px(12. * s))
                            .px(px(4. * s))
                            .text_size(px(12. * s))
                            .text_color(dim)
                            .child(
                                div()
                                    .id("time")
                                    .tooltip(tooltip_text(row.why))
                                    .child(row.time),
                            )
                            .children(profile_time.map(|pt| {
                                div()
                                    .debug_selector(move || profile_sel.clone())
                                    .child(pt)
                            })),
                    )
                    .on_mouse_down(MouseButton::Right, cx.listener(move |wb, ev: &gpui::MouseDownEvent, _, cx| {
                        wb.open_running_menu(&id, ev.position, cx)
                    })),
            );
        }
        div()
            .id("running-extensions")
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .text_size(px(13. * s))
            .text_color(color(cx, "editor.foreground"))
            .children(rows)
            .into_any_element()
    }

    fn open_running_menu(&mut self, id: &str, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let copied = id.to_string();
        let copy = item(&format!("Copy id ({id})"), true, move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
        });
        let toggle = |label: &str, workspace: bool| {
            let id = id.to_string();
            item(label, true, move |wb, window, cx| wb.change_enablement(&id, false, workspace, window, cx))
        };
        let mut disable = Vec::new();
        if self.folder.is_some() {
            disable.push(toggle("Disable (Workspace)", true));
        }
        disable.push(toggle("Disable", false));

        let (state, has_profile) = cx
            .try_global::<ExtHostGlobal>()
            .map(|g| {
                let p = g.0.read(cx).profiler();
                (p.state(), p.last_profile().is_some())
            })
            .unwrap_or((ProfileSessionState::None, false));
        let mut profiling = Vec::new();
        if state == ProfileSessionState::Running {
            profiling.push(item("Stop Extension Host Profile", true, |wb, window, cx| {
                wb.run_command("workbench.extensions.action.stopExtensionHostProfile", window, cx);
            }));
        } else {
            profiling.push(item(
                "Start Extension Host Profile",
                state == ProfileSessionState::None,
                |wb, window, cx| {
                    wb.run_command("workbench.extensions.action.extensionHostProfile", window, cx);
                },
            ));
        }
        if has_profile {
            profiling.push(item("Save Extension Host Profile", true, |wb, window, cx| {
                wb.run_command("workbench.extensions.action.saveExtensionHostProfile", window, cx);
            }));
        }

        self.show_context_menu(menu_of(vec![vec![copy], disable, profiling], at), cx);
    }
}

fn installed_version(id: &str, cx: &App) -> String {
    let found = super::installed_global(cx).and_then(|i| i.read(cx).all().iter().find(|e| e.id == id).map(|e| e.manifest["version"].clone()));
    found.and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}
