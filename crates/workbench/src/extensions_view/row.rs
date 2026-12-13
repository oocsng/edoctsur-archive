//! How the view looks: search box, panes and rows (`extension.css`, `extensionsWidgets.css`).
use super::list::{Entry, Pane, install_count, rating_label};
use super::{PaneData, installed_global};
use crate::app::Workbench;
use crate::colors::color;
use crate::extensions::{EnablementState, not_allowed_install_error};
use crate::exthost::ExtHostGlobal;
use crate::icons::icon;
use crate::notifications::Severity;
use crate::scale::ui_scale;
use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, MouseButton,
    InteractiveText, ParentElement, SharedString, Stateful, Styled, StyledText, div, img, prelude::*, px,
    uniform_list, Window,
};

const HEADER_HEIGHT: f32 = 28.0;
const ROW_HEIGHT: f32 = 72.0;
/// The widths at which Code-OSS adds the `narrow` and `mini` classes.
const NARROW: f32 = 250.0;
const MINI: f32 = 200.0;

/// What a row shows of the installed state, read once per row.
#[derive(Default)]
struct Status {
    installed: bool,
    installing: bool,
    outdated: bool,
    disabled: bool,
    restart: bool,
    /// Warning icon tooltip (Code-OSS `ExtensionStatusAction`): disallowed or invalid.
    warning: Option<String>,
    /// False when an uninstalled gallery extension is disallowed by `extensions.allowed`.
    can_install: bool,
    /// Milliseconds the running host took to activate it.
    activation: Option<u64>,
}

fn status(entry: &Entry, cx: &Context<Workbench>) -> Status {
    let Some(installed) = installed_global(cx) else { return Status::default() };
    let state = installed.read(cx);
    let id = entry.id.as_str();
    let local = state.all().iter().find(|e| e.id == id);
    let here = local.is_some();
    let restart = here && state.needs_restart(id, cx);
    let (warning, can_install) = if let Some(ext) = local {
        let warn = match state.enablement_state(id, cx) {
            EnablementState::DisabledByAllowlist => state
                .is_allowed_extension(ext, cx)
                .err()
                .map(|r| format!("This extension is disabled because {r}")),
            EnablementState::DisabledByInvalidExtension => {
                let errors = state.validation_errors(id);
                (!errors.is_empty()).then(|| errors.join(" "))
            }
            _ => None,
        };
        (warn, true)
    } else if !entry.unavailable {
        match state.is_allowed_id(id, Some(&entry.publisher_name), None, false, None, cx) {
            Ok(()) => (None, true),
            Err(reason) => (Some(not_allowed_install_error(&reason)), false),
        }
    } else {
        (None, false)
    };
    Status {
        installed: here,
        installing: state.is_installing(id),
        outdated: state.outdated().iter().any(|m| m.id == id),
        // Code-OSS `extensionsList.ts` `updateEnablement`: only updates on `onDidChangeExtensions`,
        // so a just-disabled extension still running in the host stays undimmed until restart.
        disabled: here && !state.is_enabled(id, cx) && !restart,
        restart,
        warning,
        can_install,
        activation: cx.try_global::<ExtHostGlobal>().and_then(|g| g.0.read(cx).activation(id).map(|a| a.total())),
    }
}

/// An element tests can find, named `ext-<part>:<of>`.
fn part(name: &str, of: &str) -> Div {
    let selector = format!("ext-{name}:{of}");
    div().debug_selector(move || selector.clone())
}

impl Workbench {
    /// `width` is the side bar's, unscaled.
    pub(crate) fn render_extensions_view(&mut self, width: f32, panes: Vec<PaneData>, cx: &mut Context<Self>) -> impl IntoElement {
        // First sight of the view, however it was opened, or another folder's recommendations.
        if !self.extensions.loaded || self.extensions.recommended.0 != self.folder {
            let me = cx.entity();
            cx.defer(move |cx| me.update(cx, |wb, cx| wb.load_extensions_view(cx)));
        }
        let single = panes.len() == 1;
        let notification = self.render_extensions_notification(cx);
        let mut body = div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_extensions_header(notification, cx));
        for data in panes {
            body = body.child(self.render_extension_pane(data, width, single, cx));
        }
        body
    }

    /// Code-OSS `.extensions-viewlet > .header`: search box plus optional `.notification-container`.
    fn render_extensions_header(&mut self, notification: Option<Div>, cx: &mut Context<Self>) -> Div {
        let s = ui_scale(cx);
        let empty = self.extensions.input.read(cx).text().is_empty();
        let hover = color(cx, "toolbar.hoverBackground");
        let button = |id: &'static str, glyph: &str, enabled: bool, cx: &Context<Self>| {
            let fg = color(cx, if enabled { "icon.foreground" } else { "disabledForeground" });
            div()
                .id(id)
                .debug_selector(move || id.into())
                .size(px(20. * s))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5. * s))
                .when(enabled, |d| d.hover(move |d| d.bg(hover)).cursor_pointer())
                .child(icon(glyph, 16. * s, fg))
        };
        let clear = button("ext-clear", "clear-all", !empty, cx)
            .on_click(cx.listener(|wb, _, _, cx| wb.set_extensions_query("", cx)));
        let filter = button("ext-filter", "filter", true, cx)
            .on_click(cx.listener(|wb, ev: &gpui::ClickEvent, _, cx| wb.open_extension_filters(ev.position(), cx)));
        let popup = self.render_extension_suggestions(cx);
        div()
            .flex_none()
            // VS Code 1.143 runs modern UI: modernUI/browser/media/padding.css `padding: 4px 8px`.
            .px(px(8. * s))
            .py(px(4. * s))
            .child(
                div()
                    .debug_selector(|| "ext-search".into())
                    .relative()
                    .capture_key_down(cx.listener(|wb, ev: &gpui::KeyDownEvent, _, cx| {
                        if wb.suggestion_key(&ev.keystroke.key, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .child(self.extensions.input.clone())
                    .children(popup)
                    .child(
                        div()
                            .absolute()
                            .right(px(3. * s))
                            .top(px(4. * s))
                            .flex()
                            .gap(px(2. * s))
                            .child(clear)
                            .child(filter),
                    ),
            )
            .children(notification)
    }

    /// Code-OSS `ExtensionsViewPaneContainer.renderNotificaiton` & `.notification-container`.
    fn render_extensions_notification(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let status = self.extensions_notification(cx);
        let input_value = self.extensions.input.read(cx).text();
        let query = status.as_ref().map(super::ExtensionNotification::query_string);
        let visible = status.as_ref().is_some()
            && (query.as_deref() == Some(input_value.as_str())
                || !super::list::is_marketplace_search(&self.extensions.query));
        if !visible {
            if super::list::is_restart_required_query(&input_value) {
                let me = cx.entity();
                cx.defer(move |cx| me.update(cx, |wb, cx| wb.set_extensions_query("", cx)));
            }
            return None;
        }
        let status = status?;
        let s = ui_scale(cx);
        let (glyph, tint) = match status.severity {
            Severity::Error => ("error", "editorError.foreground"),
            Severity::Warning => ("warning", "editorWarning.foreground"),
            Severity::Info => ("info", "editorInfo.foreground"),
        };
        let link_fg = color(cx, "textLink.foreground");
        // Code-OSS: span.message then span.message-text-action "Show" (margin-left 5px) in one inline run, so it wraps with the text.
        let show = !status.extensions.is_empty();
        let message: SharedString = if show { format!("{} Show", status.message).into() } else { status.message.into() };
        let show_range = status.message.len() + 1..message.len();
        let mut styled = StyledText::new(message);
        if show {
            styled = styled.with_highlights([(
                show_range.clone(),
                gpui::HighlightStyle {
                    color: Some(link_fg),
                    underline: Some(gpui::UnderlineStyle { thickness: px(1.), color: Some(link_fg), wavy: false }),
                    ..Default::default()
                },
            )]);
        }
        let me = cx.entity().downgrade();
        let text = InteractiveText::new("ext-notification-text", styled).on_click(vec![show_range], move |_, _, cx| {
            let target = query.clone().unwrap_or_default();
            let _ = me.update(cx, |wb, cx| wb.set_extensions_query(&target, cx));
        });
        let message_container = div()
            .flex()
            .pl(px(4. * s))
            .flex_1()
            .min_w(px(200. * s))
            .child(div().flex_none().pr(px(5. * s)).pt(px(2. * s)).child(icon(glyph, 16. * s, color(cx, tint))))
            .child(
                div()
                    .debug_selector(move || if show { "ext-notification-show".into() } else { "ext-notification-message".into() })
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13. * s))
                    .text_color(color(cx, "sideBar.foreground"))
                    .child(text),
            );
        let btn_hover = color(cx, "button.hoverBackground");
        let action = status.action.map(|label| {
            div()
                .id("ext-notification-action")
                .debug_selector(|| "ext-notification-action".into())
                .cursor_pointer()
                .px(px(6. * s))
                .py(px(1. * s))
                .rounded(px(2. * s))
                .text_size(px(11. * s))
                .text_color(color(cx, "button.foreground"))
                .bg(color(cx, "button.background"))
                .whitespace_nowrap()
                .hover(move |d| d.bg(btn_hover))
                .child(label)
                .on_click(cx.listener(|wb, _, window, cx| {
                    wb.run_command("workbench.action.restartExtensionHost", window, cx);
                }))
        });
        let dismiss_hover = color(cx, "toolbar.hoverBackground");
        let key = status.key;
        let dismiss = div()
            .id("ext-notification-dismiss")
            .debug_selector(|| "ext-notification-dismiss".into())
            .cursor_pointer()
            .p(px(2. * s))
            .rounded(px(2. * s))
            .hover(move |d| d.bg(dismiss_hover))
            .tooltip(crate::find_widget::tooltip("Dismiss"))
            .child(icon("close", 16. * s, color(cx, "icon.foreground")))
            .on_click(cx.listener(move |wb, _, _, cx| wb.dismiss_extensions_notification(key.clone(), cx)));
        let actions = div()
            .flex()
            .items_center()
            .gap(px(4. * s))
            .ml(px(24. * s))
            .children(action)
            .child(dismiss);
        Some(
            div()
                .debug_selector(|| "ext-notification".into())
                .mt(px(10. * s))
                .flex()
                .flex_wrap()
                .items_start()
                .gap_y(px(4. * s))
                .child(message_container)
                .child(actions),
        )
    }

    /// The "@" suggestions under the search box.
    fn render_extension_suggestions(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = ui_scale(cx);
        let all = self.extension_suggestions(cx);
        if all.is_empty() {
            return None;
        }
        let focus = self.extensions.suggest_focus.min(all.len() - 1);
        let (selected_bg, selected_fg) = (color(cx, "editorSuggestWidget.selectedBackground"), color(cx, "editorSuggestWidget.selectedForeground"));
        let rows = all.into_iter().enumerate().map(|(i, suggestion)| {
            let selector = format!("ext-suggest:{suggestion}");
            let label = suggestion.trim_end().to_string();
            div()
                .id(("ext-suggest", i))
                .debug_selector(move || selector.clone())
                .h(px(20. * s))
                .flex_none()
                .pl(px(4. * s))
                .pr(px(10. * s))
                .flex()
                .items_center()
                .cursor_pointer()
                .when(i == focus, |d| d.bg(selected_bg).text_color(selected_fg))
                .child(label)
                .on_click(cx.listener(move |wb, _, _, cx| wb.accept_suggestion(&suggestion, cx)))
        });
        let list = div()
            .id("ext-suggestions")
            .absolute()
            .top(gpui::relative(1.))
            .left_0()
            .right_0()
            .max_h(px(12. * 20. * s))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .occlude()
            .rounded(px(8. * s))
            .text_size(px(13. * s))
            .bg(color(cx, "editorSuggestWidget.background"))
            .text_color(color(cx, "editorSuggestWidget.foreground"))
            .border_1()
            .border_color(color(cx, "editorSuggestWidget.border"))
            .on_mouse_down_out(cx.listener(|wb, _, _, cx| {
                wb.extensions.suggest_closed = true;
                cx.notify();
            }))
            .children(rows);
        Some(gpui::deferred(list).into_any_element())
    }

    /// A pane's header actions, always shown (Code-OSS `ViewPaneShowActions.Always`).
    pub(super) fn render_pane_actions(&self, pane: Pane, cx: &mut Context<Self>) -> Option<Div> {
        let s = ui_scale(cx);
        let outdated = installed_global(cx).is_some_and(|i| !i.read(cx).outdated().is_empty());
        let fg = color(cx, "sideBarSectionHeader.foreground");
        let off = color(cx, "disabledForeground");
        let hover = color(cx, "toolbar.hoverBackground");
        type Run = fn(&mut Workbench, &mut Window, &mut Context<Workbench>);
        let actions: Vec<(&'static str, &'static str, &'static str, bool, Run)> = match pane {
            Pane::Updates => vec![("ext-update-all", "cloud-download", "Update All Extensions", outdated, |wb, window, cx| {
                wb.update_all_extensions(window, cx)
            })],
            Pane::WorkspaceRecommendations if self.folder.is_some() => vec![
                ("ext-install-recommended", "cloud-download", "Install Workspace Recommended Extensions", true, |wb, window, cx| {
                    wb.install_recommended_extensions(window, cx)
                }),
                ("ext-configure-recommended", "edit", "Configure Recommended Extensions (Workspace Folder)", true, |wb, window, cx| {
                    wb.configure_recommended_extensions(window, cx)
                }),
            ],
            _ => Vec::new(),
        };
        let buttons = actions.into_iter().map(|(id, glyph, label, enabled, run)| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .size(px(20. * s))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5. * s))
                .when(enabled, |d| d.hover(move |d| d.bg(hover)).cursor_pointer())
                .tooltip(crate::find_widget::tooltip(label))
                .child(icon(glyph, 16. * s, if enabled { fg } else { off }))
                .on_click(cx.listener(move |wb, _, window, cx| {
                    cx.stop_propagation();
                    if enabled {
                        run(wb, window, cx);
                    }
                }))
        });
        (buttons.len() > 0).then(|| div().flex_none().flex().gap(px(4. * s)).mr(px(8. * s)).children(buttons))
    }

    fn render_extension_pane(&mut self, data: PaneData, width: f32, single: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = ui_scale(cx);
        let PaneData { pane, entries, message } = data;
        let title = pane.title();
        let empty = entries.is_empty() && message.is_none();
        // Code-OSS `DefaultRecommendedExtensionsView` only folds away while nothing is installed.
        let folds = pane.hides_when_empty()
            && !(pane == Pane::Recommended && installed_global(cx).is_some_and(|i| i.read(cx).all().iter().any(|e| !e.builtin)));
        let open = single || (!self.extensions.collapsed.contains(&pane) && !(empty && folds));
        let count = if pane.lists_gallery() {
            (self.extensions.results.total as usize).max(entries.len())
        } else {
            entries.len()
        };
        let fg = color(cx, "sideBarSectionHeader.foreground");
        let hover = color(cx, "list.hoverBackground");
        let header = part("section", title)
            .id(title)
            .h(px(HEADER_HEIGHT * s))
            .flex_none()
            .mx(px(4. * s))
            .pl(px(4. * s))
            .rounded(px(4. * s))
            .flex()
            .items_center()
            .text_size(px(12. * s))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg)
            .hover(move |d| d.bg(hover))
            .child(icon(if open { "chevron-down" } else { "chevron-right" }, 16. * s, fg).mx(px(2. * s)))
            .children(open.then(|| part("open", title)))
            .child(div().flex_1().min_w_0().truncate().child(title))
            .children(self.render_pane_actions(pane, cx))
            .child(
                part("count", title)
                    .flex_none()
                    .mr(px(6. * s))
                    .min_w(px(19. * s))
                    .h(px(19. * s))
                    .px(px(6. * s))
                    .rounded(px(10. * s))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(color(cx, "badge.background"))
                    .text_color(color(cx, "badge.foreground"))
                    .text_size(px(11. * s))
                    .font_weight(FontWeight::NORMAL)
                    .child(count.to_string()),
            )
            .on_click(cx.listener(move |wb, _, _, cx| {
                if !wb.extensions.collapsed.remove(&pane) {
                    wb.extensions.collapsed.insert(pane);
                }
                cx.notify();
            }));
        let mut section = div()
            .id(("ext-pane", pane as usize))
            .flex()
            .flex_col()
            .min_h_0()
            .when(!single, |d| d.child(header));
        // Open with nothing in it, the body is 0 high, as `maximumBodySize` 0.
        if !open || empty {
            return section.flex_none();
        }
        section.style().flex_grow = Some(pane.weight());
        section.style().flex_shrink = Some(1.0);
        section = section.flex_basis(px(0.));
        if let Some((severity, text)) = message {
            let (glyph, tint) = match severity {
                Severity::Error => ("error", "problemsErrorIcon.foreground"),
                Severity::Warning => ("warning", "problemsWarningIcon.foreground"),
                _ => ("info", "problemsInfoIcon.foreground"),
            };
            section = section.child(
                part("message", title)
                    .flex_none()
                    .flex()
                    .gap(px(5. * s))
                    .py(px(5. * s))
                    .pl(px(20. * s))
                    .pr(px(9. * s))
                    .child(icon(glyph, 16. * s, color(cx, tint)).flex_none())
                    .child(div().flex_1().min_w_0().child(text)),
            );
        }
        let scroll = self.extensions.scroll.entry(pane).or_default().clone();
        let rows = entries.clone();
        let list = uniform_list(
            ("extensions-list", pane as usize),
            entries.len(),
            cx.processor(move |wb, range: std::ops::Range<usize>, window, cx| {
                if pane.lists_gallery() && range.end >= rows.len() {
                    cx.defer_in(window, |wb, _, cx| wb.fetch_more_results(cx));
                }
                range.filter_map(|i| Some(wb.extension_row(pane, rows.get(i)?, width, cx))).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&scroll)
        .size_full();
        section.child(div().flex_1().min_h_0().px(px(4. * s)).child(list))
    }

    fn extension_row(&mut self, pane: Pane, entry: &Entry, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let id = entry.id.as_str();
        let state = status(entry, cx);
        let deprecated = entry.deprecated || self.extensions.details.get(id).is_some_and(|d| d.deprecated);
        let (narrow, mini) = (width <= NARROW, width <= MINI);
        let selected = self.extensions.selected.as_ref().is_some_and(|(p, i)| *p == pane && i == id);
        let hover = color(cx, "list.hoverBackground");
        let fg = color(cx, if selected {
            "list.activeSelectionForeground"
        } else if state.disabled {
            "disabledForeground"
        } else {
            "sideBar.foreground"
        });
        let dim = if selected || state.disabled { fg } else { color(cx, "descriptionForeground") };

        let picture = (!mini).then(|| {
            let size = if narrow { 24. } else { 36. };
            let picture_icon = self.extension_icon(entry, cx);
            // Code-OSS narrow: an <img> keeps the 16px margin-right under the 8px padding-right; the codicon has only the padding.
            let gap = match (narrow, picture_icon.is_some()) { (true, true) => 24., (true, false) => 8., _ => 16. };
            let image = match picture_icon {
                Some(path) => img(path).size(px(size * s)).rounded(px(2. * s)).into_any_element(),
                None => icon("extensions-large", size * s, color(cx, "icon.foreground")).into_any_element(),
            };
            div()
                .flex_none()
                .h_full()
                .flex()
                .map(|d| if narrow { d.items_start().pt(px(10. * s)) } else { d.items_center() })
                .mr(px(gap * s))
                .child(part("icon", id).size(px(size * s)).when(state.disabled && !selected, |d| d.opacity(0.5)).child(image))
        });

        let gallery_numbers = !state.installed && !entry.unavailable;
        let activation = state.activation.filter(|_| state.installed).map(|ms| {
            part("activation", id)
                .flex_none()
                .flex()
                .items_center()
                .gap(px(2. * s))
                .text_size(px(11. * s))
                .text_color(dim)
                .child(icon("history", 11. * s, dim))
                .child(format!("{ms}ms"))
        });
        let installs = install_count(entry.downloads).filter(|_| gallery_numbers).map(|count| {
            part("installs", id)
                .flex_none()
                .mr(px(6. * s))
                .flex()
                .items_center()
                .gap(px(2. * s))
                .text_size(px(11. * s))
                .text_color(dim)
                .child(icon("cloud-download", 16. * s, dim))
                .child(count)
        });
        let rating = entry.rating.filter(|_| gallery_numbers && !mini && entry.reviews > 0).map(|rating| {
            part("rating", id)
                .flex_none()
                .flex()
                .items_center()
                .gap(px(2. * s))
                .text_size(px(10.4 * s))
                .child(icon("star-full", 16. * s, color(cx, "extensionIcon.starForeground")))
                .child(rating_label(rating))
        });
        let header = div()
            .h(px(20. * s))
            .flex()
            .items_center()
            .pr(px(10. * s))
            .child(
                part("name", id)
                    .h(px(20. * s))
                    .line_height(px(20. * s))
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(deprecated, |d| d.line_through())
                    .child(entry.display_name.clone()),
            )
            .when(state.restart, |d| {
                // Code-OSS `.restart-required`: the refresh codicon, then the 11px label.
                d.child(
                    part("restart", id)
                        .flex_none()
                        .ml(px(8. * s))
                        .mr(px(4. * s))
                        .flex()
                        .items_center()
                        .gap(px(3. * s))
                        .child(icon("refresh", 13. * s, color(cx, "icon.foreground")))
                        .child(div().text_size(px(11. * s)).text_color(dim).child("Restart Required")),
                )
            })
            .child(div().flex_1())
            .children(activation)
            .children(installs)
            .children(rating);

        let description = part("description", id)
            .h(px(18. * s))
            .line_height(px(18. * s))
            .pr(px(8. * s))
            .truncate()
            .text_color(dim)
            .child(entry.description.replace('\n', " "));

        let verified = entry.verified || self.extensions.listings.get(id).is_some_and(|l| l.verified);
        let publisher = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .when(verified, |d| {
                let tint = color(cx, "extensionIcon.verifiedForeground");
                d.child(
                    part("verified", id)
                        .flex_none()
                        .mr(px(2. * s))
                        .when(state.disabled && !selected, |d| d.opacity(0.5))
                        .child(icon("verified-filled", 14. * s, tint)),
                )
            })
            .child(
                part("publisher", id)
                    .min_w_0()
                    .truncate()
                    .text_size(px(11. * s))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(dim)
                    .child(entry.publisher_name.clone()),
            );

        let status_icon = state.warning.clone().map(|msg| {
            part("status", id)
                .id(gpui::SharedString::from(format!("ext-status:{id}")))
                .flex_none()
                .ml(px(6. * s))
                .size(px(20. * s))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(crate::find_widget::tooltip_text(crate::markdown::plain_text(&msg)))
                .child(icon("warning", 16. * s, color(cx, "problemsWarningIcon.foreground")))
        });
        let mut footer = div().h(px(24. * s)).pt(px(2. * s)).pr(px(2. * s)).flex().items_center().overflow_hidden().child(publisher);
        if state.installing {
            footer = footer.child(part("installing", id).flex_none().ml(px(6. * s)).text_size(px(11. * s)).text_color(dim).child("Installing"));
        } else if state.installed {
            if state.outdated {
                let target = id.to_string();
                footer = footer.child(self.extension_button("update", id, "Update", narrow, cx).on_click(cx.listener(move |wb, _, window, cx| {
                    cx.stop_propagation();
                    wb.update_listed_extension(&target, window, cx);
                })));
            }
            if let Some(warn) = status_icon {
                footer = footer.child(warn);
            }
            let target = entry.clone();
            let tool_hover = color(cx, "toolbar.hoverBackground");
            footer = footer.child(
                part("manage", id)
                    .id("manage")
                    .flex_none()
                    .ml(px(6. * s))
                    .size(px(20. * s))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5. * s))
                    .cursor_pointer()
                    .hover(move |d| d.bg(tool_hover))
                    .child(icon("gear", 16. * s, color(cx, "icon.foreground")))
                    .on_click(cx.listener(move |wb, ev: &gpui::ClickEvent, window, cx| {
                        cx.stop_propagation();
                        wb.open_extension_menu(target.clone(), ev.position(), window, cx);
                    })),
            );
        } else if !entry.unavailable {
            let (release, pre) = self.extension_channels(id, cx);
            let (name, label) = if release { ("install", "Install") } else { ("install-pre", "Install Pre-Release") };
            let split = release && pre && state.can_install;
            let target = id.to_string();
            let mut btn = self.extension_button(name, id, label, narrow, cx).when(split, |d| d.rounded_r(px(0.)));
            if state.can_install {
                btn = btn.on_click(cx.listener(move |wb, _, window, cx| {
                    cx.stop_propagation();
                    wb.install_extension(&target, !release, window, cx);
                }));
            } else {
                btn = btn.opacity(0.4).cursor_default();
            }
            footer = footer.child(btn);
            if let Some(warn) = status_icon {
                footer = footer.child(warn);
            }
            if split {
                let target = id.to_string();
                let button_hover = color(cx, "extensionButton.prominentHoverBackground");
                footer = footer.child(
                    part("install-more", id)
                        .id("install-more")
                        .flex_none()
                        .h(px(18. * s))
                        .flex()
                        .items_center()
                        .rounded_r(px(4. * s))
                        .bg(color(cx, "extensionButton.prominentBackground"))
                        .cursor_pointer()
                        .hover(move |d| d.bg(button_hover))
                        .child(div().flex_none().w(px(1. * s)).h(px(10. * s)).bg(color(cx, "extensionButton.separator")))
                        .child(icon("chevron-down", 16. * s, color(cx, "extensionButton.prominentForeground")))
                        .on_click(cx.listener(move |wb, ev: &gpui::ClickEvent, _, cx| {
                            cx.stop_propagation();
                            wb.open_install_menu(&target, ev.position(), cx);
                        })),
                );
            }
        }

        let select = (pane, id.to_string());
        let menu_of = entry.clone();
        part("row", id)
            .id(gpui::SharedString::from(format!("ext-row:{id}")))
            .w_full()
            .h(px(ROW_HEIGHT * s))
            .pl(px(16. * s))
            .flex()
            .rounded(px(4. * s))
            .overflow_hidden()
            .text_size(px(13. * s))
            .text_color(fg)
            .map(|d| {
                if selected {
                    d.bg(color(cx, "list.activeSelectionBackground"))
                } else {
                    d.hover(move |d| d.bg(hover))
                }
            })
            .children(state.disabled.then(|| part("disabled", id)))
            .children(deprecated.then(|| part("deprecated", id)))
            .children(picture)
            .child(div().flex_1().min_w_0().h_full().flex().flex_col().justify_center().child(header).child(description).child(footer))
            .on_click(cx.listener(move |wb, ev: &gpui::ClickEvent, window, cx| {
                wb.extensions.selected = Some(select.clone());
                // A double click pins the tab, as a list's `openOnSingleClick`.
                wb.open_extension(&select.1, ev.click_count() < 2, window, cx);
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |wb, ev: &gpui::MouseDownEvent, window, cx| {
                wb.open_extension_menu(menu_of.clone(), ev.position, window, cx);
            }))
            .into_any_element()
    }

    /// The labelled buttons of a row ("Install", "Update").
    fn extension_button(&self, name: &str, id: &str, label: &'static str, narrow: bool, cx: &Context<Self>) -> Stateful<Div> {
        let s = ui_scale(cx);
        let hover = color(cx, "extensionButton.prominentHoverBackground");
        part(name, id)
            .id(gpui::SharedString::from(format!("ext-{name}:{id}")))
            .flex_none()
            .max_w(px(if narrow { 100. } else { 150. } * s))
            .ml(px(6. * s))
            .px(px(5. * s))
            .h(px(18. * s))
            .line_height(px(16. * s))
            .truncate()
            .rounded(px(4. * s))
            .border_1()
            .border_color(color(cx, "extensionButton.border"))
            .bg(color(cx, "extensionButton.prominentBackground"))
            .text_color(color(cx, "extensionButton.prominentForeground"))
            .text_size(px(11. * s))
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .child(label)
    }
}
