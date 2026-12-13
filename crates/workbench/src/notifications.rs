//! Workbench notifications: toasts, notification center, and status-bar bell state.
//! Mirrors Code-OSS `src/vs/workbench/browser/parts/notifications/` and `src/vs/workbench/common/notifications.ts`.
use crate::app::Workbench;
use crate::colors::{color, color_or, hsla, rgba_or};
use crate::find_widget::tooltip;
use crate::icons::icon;
use crate::layout::TITLE_BAR_HEIGHT;
use crate::scale::ui_scale;
use gpui::{
    BoxShadow, Context, FocusHandle, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Size, StatefulInteractiveElement, Styled, Window, div, point, prelude::*, px,
};
use std::rc::Rc;
use std::time::Duration;

/// Max toast/center width (`notificationsToasts.ts:50`, `notificationsCenter.ts`).
const MAX_WIDTH: f32 = 450.0;
/// Max notification center height (`notificationsCenter.ts`).
const CENTER_MAX_HEIGHT: f32 = 400.0;
/// Max simultaneously visible toasts (`notificationsToasts.ts:51,686`).
const MAX_NOTIFICATIONS: usize = 3;
/// Notification center header height (`notificationsCenter.css:43`).
const CENTER_HEADER_HEIGHT: f32 = 35.0;

/// Severity of a notification (`src/vs/base/common/severity.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

impl Severity {
    /// Auto-hide timeout in milliseconds (`notificationsToasts.ts:53-57`).
    pub const fn purge_timeout_ms(self) -> u64 {
        match self {
            Severity::Info => 10_000,
            Severity::Warning => 12_000,
            Severity::Error => 15_000,
        }
    }

    pub const fn icon_name(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Error => "error",
        }
    }

    fn icon_color(self, cx: &gpui::App) -> gpui::Hsla {
        // notificationsToasts.css:74-84, notificationsCenter.css:69-79
        match self {
            Severity::Info => color_or(cx, &["notificationsInfoIcon.foreground", "editorInfo.foreground"]),
            Severity::Warning => color_or(cx, &["notificationsWarningIcon.foreground", "editorWarning.foreground"]),
            Severity::Error => color_or(cx, &["notificationsErrorIcon.foreground", "editorError.foreground"]),
        }
    }
}

/// Callback executed when a notification button is clicked.
pub type NotificationCallback = Rc<dyn Fn(&mut Workbench, &mut Window, &mut Context<Workbench>)>;

/// A button action attached to a notification (`notificationsList.css:114-133`).
pub struct NotificationAction {
    pub id: &'static str,
    pub label: String,
    pub run: NotificationCallback,
}

/// One notification item in the model (`src/vs/workbench/common/notifications.ts`).
pub struct Notification {
    pub id: u64,
    pub severity: Severity,
    pub message: String,
    pub source: Option<String>,
    pub actions: Vec<NotificationAction>,
    pub expanded: bool,
    pub progress: bool,
    pub explicit_sticky: bool,
    pub(crate) toast_visible: bool,
    pub(crate) hovered: bool,
    pub(crate) focus: FocusHandle,
    pub(crate) on_close: Option<Rc<dyn Fn()>>,
    pub(crate) _purge_task: Option<gpui::Task<()>>,
}

impl Notification {
    /// Whether this notification never auto-hides (`common/notifications.ts:636-650`).
    pub fn is_sticky(&self) -> bool {
        if self.explicit_sticky {
            return true;
        }
        let has_actions = !self.actions.is_empty();
        (has_actions && self.severity == Severity::Error)
            || (!has_actions && self.expanded)
            || self.progress
    }

    /// Whether the item can be collapsed/expanded by clicking (`common/notifications.ts:624-626`).
    pub fn can_collapse(&self) -> bool {
        self.actions.is_empty()
    }
}

/// Workbench notification state (newest first).
#[derive(Default)]
pub struct Notifications {
    pub items: Vec<Notification>,
    pub center_visible: bool,
    pub unread: usize,
    next_id: u64,
}

impl Notifications {
    /// Visible toasts in display order (newest on top, at most `MAX_NOTIFICATIONS`; `notificationsToasts.ts:51,686`).
    pub fn visible_toasts(&self) -> impl Iterator<Item = &Notification> {
        let show = !self.center_visible;
        self.items
            .iter()
            .filter(move |n| show && n.toast_visible)
            .take(MAX_NOTIFICATIONS)
    }

    pub fn has_visible_toasts(&self) -> bool {
        self.visible_toasts().next().is_some()
    }
}

impl Workbench {
    /// Adds a notification (newest first) and shows a toast unless the center is open.
    pub fn notify(
        &mut self,
        severity: Severity,
        message: impl Into<String>,
        actions: Vec<NotificationAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.notify_with_source(severity, message, None, actions, None, window, cx)
    }

    /// Adds a notification with an optional `"Source: <label>"` footer and close callback.
    #[allow(clippy::too_many_arguments)]
    pub fn notify_with_source(
        &mut self,
        severity: Severity,
        message: impl Into<String>,
        source: Option<String>,
        actions: Vec<NotificationAction>,
        on_close: Option<Rc<dyn Fn()>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.notifications.next_id += 1;
        let id = self.notifications.next_id;
        // Items with primary actions start expanded (common/notifications.ts:621).
        let expanded = !actions.is_empty();
        let toast_visible = !self.notifications.center_visible;
        let focus = cx.focus_handle();

        // Unread count increments on each add while the center is hidden (notificationsStatus.ts).
        if !self.notifications.center_visible {
            self.notifications.unread += 1;
        }

        let purge_task = toast_visible.then(|| self.spawn_toast_purge(id, severity.purge_timeout_ms(), window, cx));

        // New toast is inserted first (on top; notificationsToasts.ts).
        self.notifications.items.insert(
            0,
            Notification {
                id,
                severity,
                message: message.into(),
                source,
                actions,
                expanded,
                progress: false,
                explicit_sticky: false,
                toast_visible,
                hovered: false,
                focus,
                on_close,
                _purge_task: purge_task,
            },
        );
        cx.notify();
        id
    }

    /// Auto-hides a non-sticky toast after its timeout; re-arms if window is unfocused, hovered, focused, or sticky
    /// (`notificationsToasts.ts:383-415`).
    fn spawn_toast_purge(&self, id: u64, timeout_ms: u64, window: &mut Window, cx: &mut Context<Self>) -> gpui::Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(timeout_ms)).await;
                let keep_waiting = this.update_in(cx, |wb, window, cx| {
                    let Some(item) = wb.notifications.items.iter_mut().find(|n| n.id == id) else {
                        return false;
                    };
                    if !item.toast_visible {
                        return false;
                    }
                    if !window.is_window_active()
                        || item.is_sticky()
                        || item.hovered
                        || item.focus.is_focused(window)
                    {
                        return true;
                    }
                    // Hiding a toast leaves the item in the center (notificationsToasts.ts:410).
                    item.toast_visible = false;
                    item._purge_task = None;
                    cx.notify();
                    false
                });
                match keep_waiting {
                    Ok(true) => continue,
                    _ => break,
                }
            }
        })
    }

    pub fn close_notification(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(pos) = self.notifications.items.iter().position(|n| n.id == id) {
            let removed = self.notifications.items.remove(pos);
            if let Some(cb) = removed.on_close {
                cb();
            }
            if !self.notifications.center_visible {
                self.notifications.unread = self.notifications.unread.saturating_sub(1);
            }
            // Center hides when the last item is removed (notificationsCenter.ts:365-366).
            if self.notifications.center_visible && self.notifications.items.is_empty() {
                self.notifications.center_visible = false;
            }
            cx.notify();
        }
    }

    pub fn hide_toasts(&mut self, cx: &mut Context<Self>) -> bool {
        let mut any = false;
        for item in &mut self.notifications.items {
            if item.toast_visible {
                item.toast_visible = false;
                item._purge_task = None;
                any = true;
            }
        }
        if any {
            cx.notify();
        }
        any
    }

    pub fn show_notifications_center(&mut self, cx: &mut Context<Self>) {
        self.notifications.center_visible = true;
        // Showing the center resets unread count (notificationsStatus.ts:190).
        self.notifications.unread = 0;
        // No toasts while the center is open (notificationsToasts.ts).
        self.hide_toasts(cx);
        cx.notify();
    }

    pub fn hide_notifications_center(&mut self, cx: &mut Context<Self>) -> bool {
        if self.notifications.center_visible {
            self.notifications.center_visible = false;
            cx.notify();
            true
        } else {
            false
        }
    }

    pub fn toggle_notifications_center(&mut self, cx: &mut Context<Self>) {
        if self.notifications.center_visible {
            self.hide_notifications_center(cx);
        } else {
            self.show_notifications_center(cx);
        }
    }

    pub fn clear_all_notifications(&mut self, cx: &mut Context<Self>) {
        // Hide center first, then remove all non-progress items (notificationsCenter.ts:455-468).
        self.notifications.center_visible = false;
        let mut callbacks = Vec::new();
        self.notifications.items.retain(|n| {
            if n.progress {
                true
            } else {
                if let Some(cb) = &n.on_close {
                    callbacks.push(cb.clone());
                }
                false
            }
        });
        for cb in callbacks {
            cb();
        }
        if self.notifications.items.is_empty() {
            self.notifications.unread = 0;
        }
        cx.notify();
    }

    fn set_notification_hovered(&mut self, id: u64, hovered: bool, cx: &mut Context<Self>) {
        if let Some(item) = self.notifications.items.iter_mut().find(|n| n.id == id)
            && item.hovered != hovered
        {
            item.hovered = hovered;
            cx.notify();
        }
    }

    fn toggle_notification_expanded(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(item) = self.notifications.items.iter_mut().find(|n| n.id == id)
            && item.can_collapse()
        {
            item.expanded = !item.expanded;
            cx.notify();
        }
    }

    /// Status-bar bell codicon (`notificationsStatus.ts`).
    pub fn notification_bell_icon(&self) -> &'static str {
        if self.notifications.unread > 0 { "bell-dot" } else { "bell" }
    }

    /// Status-bar bell tooltip (`notificationsStatus.ts:153-172`).
    pub fn notification_bell_tooltip(&self) -> String {
        if self.notifications.center_visible {
            return "Hide Notifications".into();
        }
        if self.notifications.items.is_empty() {
            return "No Notifications".into();
        }
        match self.notifications.unread {
            0 => "No New Notifications".into(),
            1 => "1 New Notification".into(),
            n => format!("{n} New Notifications"),
        }
    }

    pub(crate) fn render_notifications(
        &self,
        viewport: Size<Pixels>,
        status_bar_h: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        if self.notifications.center_visible {
            Some(self.render_notification_center(viewport, status_bar_h, window, cx).into_any_element())
        } else if self.notifications.has_visible_toasts() {
            Some(self.render_notification_toasts(viewport, status_bar_h, window, cx).into_any_element())
        } else {
            None
        }
    }

    fn render_notification_toasts(
        &self,
        viewport: Size<Pixels>,
        status_bar_h: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let s = ui_scale(cx);
        let vw = f32::from(viewport.width);
        // Width min(450, workbench width - 16) (notificationsToasts.ts:50,631-640).
        let toast_w = (MAX_WIDTH * s).min((vw - 16.0 * s).max(0.0));
        let bg = color(cx, "notifications.background");
        let fg = color(cx, "notifications.foreground");
        let border = rgba_or(cx, &["notificationToast.border"]).map(hsla);
        let shadow_color = rgba_or(cx, &["widget.shadow"]).map(hsla).unwrap_or_else(|| gpui::hsla(0.0, 0.0, 0.0, 0.36));

        let toasts: Vec<_> = self
            .notifications
            .visible_toasts()
            .enumerate()
            .map(|(idx, item)| {
                let id = item.id;
                let row = self.render_notification_row(item, idx, false, window, cx);
                div()
                    .id(("notification-toast", id))
                    .debug_selector(move || format!("notification-toast:{idx}"))
                    .track_focus(&item.focus)
                    .w(px(toast_w))
                    // margin 4, border-radius 4 (notificationsToasts.css:39,54).
                    .m(px(4.0 * s))
                    .rounded(px(4.0 * s))
                    .bg(bg)
                    .text_color(fg)
                    .shadow(vec![BoxShadow {
                        color: shadow_color,
                        offset: point(px(0.0), px(2.0 * s)),
                        blur_radius: px(8.0 * s),
                        spread_radius: px(0.0),
                        inset: false,
                    }])
                    .when_some(border, |d, c| d.border_1().border_color(c))
                    .on_hover(cx.listener(move |this, hovered, _, cx| {
                        this.set_notification_hovered(id, *hovered, cx);
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(row)
            })
            .collect();

        // Container bottom-right: right 3px, bottom = status bar height + 3 (notificationsToasts.css:6-36).
        div()
            .debug_selector(|| "notifications-toasts".into())
            .absolute()
            .right(px(3.0 * s))
            .bottom(px(status_bar_h + 3.0 * s))
            .flex()
            .flex_col()
            .children(toasts)
    }

    fn render_notification_center(
        &self,
        viewport: Size<Pixels>,
        status_bar_h: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let s = ui_scale(cx);
        let vw = f32::from(viewport.width);
        let vh = f32::from(viewport.height);
        // Max 450x400 (notificationsCenter.ts:421-451).
        let center_w = (MAX_WIDTH * s).min((vw - 16.0 * s).max(0.0));
        let max_list_h = ((CENTER_MAX_HEIGHT - CENTER_HEADER_HEIGHT) * s)
            .min((vh - status_bar_h - TITLE_BAR_HEIGHT * s - CENTER_HEADER_HEIGHT * s - 24.0 * s).max(0.0));

        let bg = color(cx, "notifications.background");
        let fg = color(cx, "notifications.foreground");
        let header_bg = color(cx, "notificationCenterHeader.background");
        let header_fg = color_or(cx, &["notificationCenterHeader.foreground", "notifications.foreground"]);
        let border = rgba_or(cx, &["notificationCenter.border", "editorWidget.border"]).map(hsla);
        let row_border = color(cx, "notifications.border");
        let hover_bg = color(cx, "toolbar.hoverBackground");
        let shadow_color = rgba_or(cx, &["widget.shadow"]).map(hsla).unwrap_or_else(|| gpui::hsla(0.0, 0.0, 0.0, 0.36));

        let empty = self.notifications.items.is_empty();
        // Header title: "Notifications" or "No new notifications", uppercase 11px (notificationsCenter.ts:196-200, .css:46-49).
        let title = if empty { "NO NEW NOTIFICATIONS" } else { "NOTIFICATIONS" };
        let count = self.notifications.items.len();

        let rows: Vec<_> = self
            .notifications
            .items
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let id = item.id;
                let has_divider = idx + 1 < count;
                let row = self.render_notification_row(item, idx, true, window, cx);
                div()
                    .id(("notification-center-item", id))
                    .on_hover(cx.listener(move |this, hovered, _, cx| {
                        this.set_notification_hovered(id, *hovered, cx);
                    }))
                    .when(has_divider, |d| d.border_b_1().border_color(row_border))
                    .child(row)
            })
            .collect();

        // right 7px, bottom = status bar + 7, 1px notificationCenter.border, shadow (notificationsCenter.css:6-16).
        div()
            .id("notifications-center")
            .debug_selector(|| "notifications-center".into())
            .absolute()
            .right(px(7.0 * s))
            .bottom(px(status_bar_h + 7.0 * s))
            .w(px(center_w))
            .rounded(px(4.0 * s))
            .overflow_hidden()
            .bg(bg)
            .text_color(fg)
            .shadow(vec![BoxShadow {
                color: shadow_color,
                offset: point(px(0.0), px(2.0 * s)),
                blur_radius: px(8.0 * s),
                spread_radius: px(0.0),
                inset: false,
            }])
            .when_some(border, |d, c| d.border_1().border_color(c))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .child(
                // Header: 35px, padding-left 8 / right 5 (notificationsCenter.css:38-44).
                div()
                    .h(px(CENTER_HEADER_HEIGHT * s))
                    .pl(px(8.0 * s))
                    .pr(px(5.0 * s))
                    .bg(header_bg)
                    .text_color(header_fg)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(11.0 * s)).child(title))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0 * s))
                            .child(
                                div()
                                    .id("notifications-clear-all")
                                    .w(px(22.0 * s))
                                    .h(px(22.0 * s))
                                    .rounded(px(4.0 * s))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(!empty, |d| d.cursor_pointer().hover(move |st| st.bg(hover_bg)))
                                    .when(empty, |d| d.opacity(0.4))
                                    .tooltip(tooltip("Clear All Notifications"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_all_notifications(cx);
                                    }))
                                    .child(icon("clear-all", 16.0 * s, header_fg)),
                            )
                            .child(
                                div()
                                    .id("notifications-hide-center")
                                    .w(px(22.0 * s))
                                    .h(px(22.0 * s))
                                    .rounded(px(4.0 * s))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |st| st.bg(hover_bg))
                                    .tooltip(tooltip("Hide Notifications"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.hide_notifications_center(cx);
                                    }))
                                    .child(icon("chevron-down", 16.0 * s, header_fg)),
                            ),
                    ),
            )
            .when(!empty, |d| {
                d.child(
                    div()
                        .id("notifications-center-list")
                        .max_h(px(max_list_h))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(rows),
                )
            })
    }

    fn render_notification_row(
        &self,
        item: &Notification,
        row_idx: usize,
        in_center: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let s = ui_scale(cx);
        let id = item.id;
        let expanded = item.expanded;
        let show_toolbar = expanded || item.hovered || item.focus.is_focused(window);
        let fg = color(cx, "notifications.foreground");
        let icon_color = item.severity.icon_color(cx);
        let hover_bg = color(cx, "toolbar.hoverBackground");

        let btn_primary_bg = color(cx, "button.background");
        let btn_primary_fg = color(cx, "button.foreground");
        let btn_primary_hover = color(cx, "button.hoverBackground");
        let btn_primary_border = rgba_or(cx, &["button.border"]).map(hsla);
        let btn_sec_bg = color(cx, "button.secondaryBackground");
        let btn_sec_fg = color(cx, "button.secondaryForeground");
        let btn_sec_hover = color(cx, "button.secondaryHoverBackground");
        let btn_sec_border = rgba_or(cx, &["button.secondaryBorder", "button.border"]).map(hsla);

        let buttons: Vec<_> = if expanded && !item.actions.is_empty() {
            item.actions
                .iter()
                .enumerate()
                .map(|(action_idx, action)| {
                    let is_primary = action_idx == 0;
                    let (bg, bfg, hover, border) = if is_primary {
                        (btn_primary_bg, btn_primary_fg, btn_primary_hover, btn_primary_border)
                    } else {
                        (btn_sec_bg, btn_sec_fg, btn_sec_hover, btn_sec_border)
                    };
                    let run = action.run.clone();
                    let label = action.label.clone();
                    let prefix = if in_center { "notification-center-action" } else { "notification-action" };
                    // .monaco-text-button padding 4px 8px, radius 4, line-height 16, font-size 12, margin 4px 5px (notificationsList.css:119-133).
                    div()
                        .id((prefix, (id << 8) | action_idx as u64))
                        .debug_selector(move || format!("{prefix}:{row_idx}:{action_idx}"))
                        .my(px(4.0 * s))
                        .mx(px(5.0 * s))
                        .py(px(4.0 * s))
                        .px(px(8.0 * s))
                        .rounded(px(4.0 * s))
                        .line_height(px(16.0 * s))
                        .text_size(px(12.0 * s))
                        .bg(bg)
                        .text_color(bfg)
                        .when_some(border, |d, c| d.border_1().border_color(c))
                        .cursor_pointer()
                        .hover(move |st| st.bg(hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            run(this, window, cx);
                            this.close_notification(id, cx);
                        }))
                        .child(label)
                })
                .collect()
        } else {
            Vec::new()
        };

        let close_prefix = if in_center { "notification-center-close" } else { "notification-close" };

        // Row padding 10px 5px (notificationsList.css:17).
        div()
            .py(px(10.0 * s))
            .px(px(5.0 * s))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_start()
                    .child(
                        // Severity codicon: 16px box, height 22, margin 0 4px, font-size 18 (notificationsList.css:38-48).
                        div()
                            .w(px(16.0 * s))
                            .h(px(22.0 * s))
                            .mx(px(4.0 * s))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(item.severity.icon_name(), 18.0 * s, icon_color)),
                    )
                    .child(
                        // Message: line-height 22, ellipsis collapsed, wraps when expanded (notificationsList.css:52-74).
                        div()
                            .id(("notification-message", id))
                            .flex_1()
                            .min_w_0()
                            .line_height(px(22.0 * s))
                            .when(!expanded, |d| d.overflow_hidden().whitespace_nowrap().text_ellipsis())
                            .when(expanded, |d| d.whitespace_normal())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_notification_expanded(id, cx);
                            }))
                            .child(if item.message.contains("](") {
                                let fg = color_or(cx, &["notifications.foreground", "foreground"]);
                                let font = cx.try_global::<crate::editor_view::EditorFont>().cloned().unwrap_or_default();
                                let wb = cx.entity().downgrade();
                                crate::markdown::render_inline_with_links(
                                    &item.message,
                                    &font,
                                    fg,
                                    move |url, window, cx| {
                                        let _ = wb.update(cx, |wb, cx| wb.open_markdown_link(url, window, cx));
                                    },
                                    cx,
                                )
                            } else {
                                item.message.clone().into_any_element()
                            }),
                    )
                    .when(show_toolbar, |d| {
                        // Toolbar 22px tall on the right (notificationsList.css:78-88).
                        d.child(
                            div()
                                .h(px(22.0 * s))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .id((close_prefix, id))
                                        .debug_selector(move || format!("{close_prefix}:{row_idx}"))
                                        .w(px(22.0 * s))
                                        .h(px(22.0 * s))
                                        .rounded(px(4.0 * s))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |st| st.bg(hover_bg))
                                        .tooltip(tooltip("Clear Notification"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.close_notification(id, cx);
                                        }))
                                        .child(icon("close", 16.0 * s, fg)),
                                ),
                        )
                    }),
            )
            .when(!buttons.is_empty() || item.source.is_some(), |d| {
                // Details/buttons row (notificationsList.css:92-122).
                let source_label = item.source.as_ref().map(|src| format!("Source: {src}"));
                d.child(
                    div()
                        .pl(px(5.0 * s))
                        .pt(px(4.0 * s))
                        .flex()
                        .items_center()
                        .justify_between()
                        .overflow_hidden()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(12.0 * s))
                                .opacity(0.7)
                                .when_some(source_label, |d, lbl| {
                                    d.debug_selector(move || format!("notification-source:{row_idx}"))
                                        .child(lbl)
                                }),
                        )
                        .when(!buttons.is_empty(), |d| {
                            d.child(div().flex().items_center().flex_shrink_0().children(buttons))
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::scale::UiScale;
    use edoctsur_theme::Theme;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use std::cell::Cell;
    use std::time::Duration;

    fn load_dark_2026() -> Theme {
        Theme::load(
            &crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap()
    }

    fn setup_workbench(cx: &mut TestAppContext) -> (gpui::Entity<Workbench>, &mut VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(load_dark_2026()));
            cx.set_global(UiScale(1.0));
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();
        (wb, vcx)
    }

    #[gpui::test]
    fn toast_added_visible_and_close_removes_it(cx: &mut TestAppContext) {
        let (wb, vcx) = setup_workbench(cx);
        let id = wb.update_in(vcx, |wb, window, cx| {
            wb.notify(Severity::Info, "Hello notification", vec![], window, cx)
        });
        vcx.run_until_parked();

        let (count, visible_count, msg) = wb.read_with(vcx, |wb, _| {
            let vis: Vec<_> = wb.notifications.visible_toasts().collect();
            (wb.notifications.items.len(), vis.len(), vis.first().map(|n| n.message.clone()))
        });
        assert_eq!(count, 1);
        assert_eq!(visible_count, 1);
        assert_eq!(msg.as_deref(), Some("Hello notification"));
        assert!(vcx.debug_bounds("notification-toast:0").is_some(), "toast should render");

        // Close button removes it.
        wb.update(vcx, |wb, cx| wb.close_notification(id, cx));
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.notifications.items.is_empty()));
        assert!(vcx.debug_bounds("notification-toast:0").is_none());
    }

    #[gpui::test]
    fn max_three_toasts_visible(cx: &mut TestAppContext) {
        let (wb, vcx) = setup_workbench(cx);
        wb.update_in(vcx, |wb, window, cx| {
            wb.notify(Severity::Info, "one", vec![], window, cx);
            wb.notify(Severity::Info, "two", vec![], window, cx);
            wb.notify(Severity::Info, "three", vec![], window, cx);
            wb.notify(Severity::Info, "four", vec![], window, cx);
        });
        vcx.run_until_parked();

        let (total, visible_msgs): (usize, Vec<String>) = wb.read_with(vcx, |wb, _| {
            (
                wb.notifications.items.len(),
                wb.notifications.visible_toasts().map(|n| n.message.clone()).collect(),
            )
        });
        assert_eq!(total, 4);
        assert_eq!(visible_msgs, vec!["four", "three", "two"]);
    }

    #[gpui::test]
    fn non_sticky_info_hides_after_timeout(cx: &mut TestAppContext) {
        let (wb, vcx) = setup_workbench(cx);
        wb.update_in(vcx, |wb, window, cx| {
            wb.notify(Severity::Info, "auto-hide me", vec![], window, cx);
        });
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.notifications.visible_toasts().count()), 1);

        // While the window is unfocused, the timer re-arms instead of hiding the toast.
        vcx.background_executor.advance_clock(Duration::from_millis(10_000));
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.notifications.visible_toasts().count()), 1);

        // Activate the window: just before the next 10s it is still visible.
        vcx.update(|window, _| window.activate_window());
        vcx.background_executor.advance_clock(Duration::from_millis(9_999));
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.notifications.visible_toasts().count()), 1);

        // At 10s it hides as a toast, but remains in the center.
        vcx.background_executor.advance_clock(Duration::from_millis(1));
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.notifications.visible_toasts().count()), 0);
        assert_eq!(wb.read_with(vcx, |wb, _| wb.notifications.items.len()), 1);
    }

    #[gpui::test]
    fn sticky_error_with_action_does_not_auto_hide_and_action_closes(cx: &mut TestAppContext) {
        let (wb, vcx) = setup_workbench(cx);
        let ran = Rc::new(Cell::new(false));
        let ran_clone = ran.clone();
        let _id = wb.update_in(vcx, |wb, window, cx| {
            wb.notify(
                Severity::Error,
                "Disk full",
                vec![NotificationAction {
                    id: "test.action",
                    label: "Open Help".into(),
                    run: Rc::new(move |_, _, _| ran_clone.set(true)),
                }],
                window,
                cx,
            )
        });
        vcx.run_until_parked();

        assert!(wb.read_with(vcx, |wb, _| wb.notifications.items[0].expanded));
        assert!(wb.read_with(vcx, |wb, _| wb.notifications.items[0].is_sticky()));

        vcx.background_executor.advance_clock(Duration::from_millis(20_000));
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.notifications.visible_toasts().count()), 1);

        // Clicking the primary action button runs it and closes the notification.
        let btn = vcx
            .debug_bounds("notification-action:0:0")
            .expect("action button should render");
        vcx.simulate_click(btn.center(), Modifiers::none());
        vcx.run_until_parked();
        assert!(ran.get(), "clicking action button should run action");
        assert!(wb.read_with(vcx, |wb, _| wb.notifications.items.is_empty()));
    }

    #[gpui::test]
    fn bell_icon_and_unread_count(cx: &mut TestAppContext) {
        let (wb, vcx) = setup_workbench(cx);
        assert_eq!(
            wb.read_with(vcx, |wb, _| (wb.notification_bell_icon(), wb.notifications.unread, wb.notification_bell_tooltip())),
            ("bell", 0, "No Notifications".into())
        );

        let id1 = wb.update_in(vcx, |wb, window, cx| wb.notify(Severity::Info, "first", vec![], window, cx));
        assert_eq!(
            wb.read_with(vcx, |wb, _| (wb.notification_bell_icon(), wb.notifications.unread, wb.notification_bell_tooltip())),
            ("bell-dot", 1, "1 New Notification".into())
        );

        let _id2 = wb.update_in(vcx, |wb, window, cx| wb.notify(Severity::Warning, "second", vec![], window, cx));
        assert_eq!(
            wb.read_with(vcx, |wb, _| (wb.notification_bell_icon(), wb.notifications.unread, wb.notification_bell_tooltip())),
            ("bell-dot", 2, "2 New Notifications".into())
        );

        // Removing decrements unread.
        wb.update(vcx, |wb, cx| wb.close_notification(id1, cx));
        assert_eq!(
            wb.read_with(vcx, |wb, _| (wb.notification_bell_icon(), wb.notifications.unread, wb.notification_bell_tooltip())),
            ("bell-dot", 1, "1 New Notification".into())
        );

        // Opening center resets unread and switches tooltip.
        wb.update(vcx, |wb, cx| wb.show_notifications_center(cx));
        assert_eq!(
            wb.read_with(vcx, |wb, _| (wb.notification_bell_icon(), wb.notifications.unread, wb.notification_bell_tooltip())),
            ("bell", 0, "Hide Notifications".into())
        );

        // Closing center with items remaining shows "No New Notifications".
        wb.update(vcx, |wb, cx| wb.hide_notifications_center(cx));
        assert_eq!(
            wb.read_with(vcx, |wb, _| (wb.notification_bell_icon(), wb.notifications.unread, wb.notification_bell_tooltip())),
            ("bell", 0, "No New Notifications".into())
        );
    }

    #[gpui::test]
    fn center_toggle_and_esc_hides(cx: &mut TestAppContext) {
        let (wb, vcx) = setup_workbench(cx);
        let id = wb.update_in(vcx, |wb, window, cx| wb.notify(Severity::Info, "msg", vec![], window, cx));
        vcx.run_until_parked();

        // Click bell toggles center open and hides toasts.
        let bell = vcx.debug_bounds("status-bar-last-right").expect("bell should render");
        vcx.simulate_click(bell.center(), Modifiers::none());
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.notifications.center_visible));
        assert_eq!(wb.read_with(vcx, |wb, _| wb.notifications.visible_toasts().count()), 0);
        assert!(vcx.debug_bounds("notifications-center").is_some());

        // Esc hides center.
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(!wb.read_with(vcx, |wb, _| wb.notifications.center_visible));

        // Add another toast, Esc hides toasts while keeping items in center.
        wb.update_in(vcx, |wb, window, cx| wb.notify(Severity::Info, "msg2", vec![], window, cx));
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.notifications.has_visible_toasts()));
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(!wb.read_with(vcx, |wb, _| wb.notifications.has_visible_toasts()));
        assert_eq!(wb.read_with(vcx, |wb, _| wb.notifications.items.len()), 2);

        // Removing the last item while center is open hides center.
        wb.update(vcx, |wb, cx| {
            wb.show_notifications_center(cx);
            wb.close_notification(id, cx);
        });
        assert!(wb.read_with(vcx, |wb, _| wb.notifications.center_visible));
        let last_id = wb.read_with(vcx, |wb, _| wb.notifications.items[0].id);
        wb.update(vcx, |wb, cx| wb.close_notification(last_id, cx));
        assert!(!wb.read_with(vcx, |wb, _| wb.notifications.center_visible));
    }
}
