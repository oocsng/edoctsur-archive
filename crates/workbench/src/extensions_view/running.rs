//! "Running Extensions" (`abstractRuntimeExtensionsEditor.ts` and `runtimeExtensionsEditor.css`).
//! The profiler and issue-reporter actions are left out: there is no Node inspector or reporter here.

use super::{item, menu_of};
use crate::app::Workbench;
use crate::colors::color;
use crate::editor_area::TabContent;
use crate::exthost::{Activation, ExtHostGlobal, code_extensions};
use crate::icons::icon;
use crate::scale::ui_scale;
use gpui::{
    AnyElement, App, ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, img, prelude::FluentBuilder, px, rgba,
};

const TITLE: &str = "Running Extensions";

/// One row.
pub(crate) struct Running {
    pub(crate) id: String,
    pub(crate) time: String,
    /// The hover over the time.
    pub(crate) why: String,
    total: u64,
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
    /// What the host has started activating, the slowest first.
    pub(crate) fn running_extensions(&self, cx: &App) -> Vec<Running> {
        let Some(host) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.read(cx)) else { return Vec::new() };
        let mut rows: Vec<Running> = code_extensions(cx)
            .into_iter()
            .map(|e| e.id.to_ascii_lowercase())
            .filter(|id| host.has_started(id))
            .map(|id| match host.activation(&id) {
                Some(a) => {
                    let kind = if a.startup { "Startup Activation" } else { "Activation" };
                    Running { time: format!("{kind}: {}ms", a.total()), why: why(a), total: a.total(), id }
                }
                None => Running { time: "Activating...".into(), why: "Extension is activating...".into(), total: 0, id },
            })
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.total));
        rows
    }

    pub(crate) fn open_running_extensions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.area.content.iter().find(|(_, c)| matches!(c, TabContent::RunningExtensions)).map(|(&tab, _)| tab);
        match open {
            Some(tab) => self.area.model.activate(tab),
            None => {
                let tab = self.area.model.open_custom(TITLE.to_string());
                self.area.content.insert(tab, TabContent::RunningExtensions);
            }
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
            let selector = format!("running-row:{id}");
            let name: String = entry.display_name.chars().take(50).collect();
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
                            .children((errors > 0).then(|| {
                                let bug = icon("bug", 14. * s, color(cx, "icon.foreground"));
                                div().flex().items_center().gap(px(4. * s)).child(bug).child(format!("{errors} uncaught errors"))
                            })),
                    )
                    .child(
                        div()
                            .id("time")
                            .flex_none()
                            .pt(px(12. * s))
                            .px(px(4. * s))
                            .text_size(px(12. * s))
                            .text_color(dim)
                            .tooltip(crate::find_widget::tooltip_text(row.why))
                            .child(row.time),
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
        self.show_context_menu(menu_of(vec![vec![copy], disable], at), cx);
    }
}

fn installed_version(id: &str, cx: &App) -> String {
    let found = super::installed_global(cx).and_then(|i| i.read(cx).all().iter().find(|e| e.id == id).map(|e| e.manifest["version"].clone()));
    found.and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}
