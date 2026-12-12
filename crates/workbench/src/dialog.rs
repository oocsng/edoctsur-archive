//! Code-OSS custom modal dialog (`base/browser/ui/dialog/dialog.ts` and `dialog.css`).

use crate::app::Workbench;
use crate::colors::{color, color_or, hsla, rgba_or};
use crate::controls::checkbox;
use crate::icons::icon;
use crate::notifications::Severity;
use crate::scale::ui_scale;
use gpui::{
    AnyElement, BoxShadow, Context, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Pixels, Size, StatefulInteractiveElement, Styled,
    Task, Window, div, point, prelude::*, px,
};

const MIN_WIDTH: f32 = 480.0;
const MIN_HEIGHT: f32 = 75.0;
const BOX_PADDING: f32 = 8.0;
const CORNER_RADIUS: f32 = 12.0;
const SHADOW_BLUR: f32 = 20.0;
const TOOLBAR_HEIGHT: f32 = 20.0;
const ICON_SIZE: f32 = 24.0;

pub(crate) struct ActiveDialog {
    pub severity: Severity,
    pub message: String,
    pub detail: Option<String>,
    pub buttons: Vec<String>,
    /// Label and state of a checkbox under the detail.
    pub checkbox: Option<(String, bool)>,
    pub focused: usize,
    focus: FocusHandle,
    prev_focus: Option<FocusHandle>,
    tx: Option<async_channel::Sender<Option<usize>>>,
}

impl ActiveDialog {
    fn resolve(&mut self, value: Option<usize>) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.try_send(value);
        }
    }
}

impl Drop for ActiveDialog {
    fn drop(&mut self) {
        self.resolve(None);
    }
}

/// Strips VS Code's `&&` mnemonic marker from a button label.
fn strip_mnemonic(label: &str) -> String {
    label.replacen("&&", "", 1)
}

/// Shows a modal dialog centered over the workbench and resolves with the clicked button index,
/// or `None` if dismissed via Escape or the close button.
pub fn show_dialog(
    wb: &mut Workbench,
    severity: Severity,
    message: String,
    detail: Option<String>,
    buttons: Vec<String>,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Task<Option<usize>> {
    if let Some(mut prev) = wb.dialog.take() {
        prev.resolve(None);
    }
    let buttons = if buttons.is_empty() {
        vec!["OK".to_owned()]
    } else {
        buttons.into_iter().map(|b| strip_mnemonic(&b)).collect()
    };
    let (tx, rx) = async_channel::bounded(1);
    let prev_focus = window.focused(cx);
    let focus = cx.focus_handle();
    window.focus(&focus, cx);
    wb.dialog = Some(ActiveDialog {
        severity,
        message,
        detail,
        buttons,
        checkbox: None,
        focused: 0,
        focus,
        prev_focus,
        tx: Some(tx),
    });
    cx.notify();
    cx.background_spawn(async move { rx.recv().await.ok().flatten() })
}

impl Workbench {
    /// Gives the dialog just shown a checkbox; `dialog_checked` holds its state once closed.
    pub(crate) fn add_dialog_checkbox(&mut self, label: &str, checked: bool) {
        if let Some(dlg) = self.dialog.as_mut() {
            dlg.checkbox = Some((label.to_owned(), checked));
        }
    }

    pub(crate) fn close_dialog(
        &mut self,
        choice: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(mut dlg) = self.dialog.take() {
            self.dialog_checked = dlg.checkbox.as_ref().is_some_and(|c| c.1);
            dlg.resolve(choice);
            if let Some(prev) = dlg.prev_focus.take() {
                window.focus(&prev, cx);
            }
            cx.notify();
        }
    }

    fn dialog_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dlg) = &mut self.dialog else { return };
        match ev.keystroke.key.as_str() {
            "escape" => {
                self.close_dialog(None, window, cx);
                cx.stop_propagation();
            }
            "enter" => {
                let idx = dlg.focused;
                self.close_dialog(Some(idx), window, cx);
                cx.stop_propagation();
            }
            "right" | "tab" => {
                if !dlg.buttons.is_empty() {
                    dlg.focused = (dlg.focused + 1) % dlg.buttons.len();
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "left" => {
                if !dlg.buttons.is_empty() {
                    dlg.focused = if dlg.focused == 0 {
                        dlg.buttons.len() - 1
                    } else {
                        dlg.focused - 1
                    };
                    cx.notify();
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    pub(crate) fn render_dialog(
        &self,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dlg = self.dialog.as_ref()?;
        let s = ui_scale(cx);
        let vw = f32::from(viewport.width);
        let vh = f32::from(viewport.height);

        let bg = color_or(cx, &["notifications.background", "editorWidget.background"]);
        let fg = color_or(cx, &["notifications.foreground", "foreground"]);
        let border = color_or(cx, &["contrastBorder", "widget.border"]);
        let shadow_color = rgba_or(cx, &["widget.shadow"])
            .map(hsla)
            .unwrap_or_else(|| gpui::hsla(0.0, 0.0, 0.0, 0.36));
        let hover_bg = color(cx, "toolbar.hoverBackground");
        let focus_border = color(cx, "focusBorder");

        let icon_color = match dlg.severity {
            Severity::Info => color_or(cx, &["notificationsInfoIcon.foreground", "editorInfo.foreground"]),
            Severity::Warning => color_or(cx, &["notificationsWarningIcon.foreground", "editorWarning.foreground"]),
            Severity::Error => color_or(cx, &["notificationsErrorIcon.foreground", "editorError.foreground"]),
        };

        let btn_primary_bg = color(cx, "button.background");
        let btn_primary_fg = color(cx, "button.foreground");
        let btn_primary_hover = color(cx, "button.hoverBackground");
        let btn_primary_border = rgba_or(cx, &["button.border"]).map(hsla);
        let btn_sec_bg = color(cx, "button.secondaryBackground");
        let btn_sec_fg = color(cx, "button.secondaryForeground");
        let btn_sec_hover = color(cx, "button.secondaryHoverBackground");
        let btn_sec_border = rgba_or(cx, &["button.secondaryBorder", "button.border"]).map(hsla);

        let buttons: Vec<AnyElement> = dlg
            .buttons
            .iter()
            .enumerate()
            .map(|(idx, label)| {
                let is_primary = idx == 0;
                let is_focused = idx == dlg.focused;
                let (b_bg, b_fg, b_hover, b_border) = if is_primary {
                    (btn_primary_bg, btn_primary_fg, btn_primary_hover, btn_primary_border)
                } else {
                    (btn_sec_bg, btn_sec_fg, btn_sec_hover, btn_sec_border)
                };
                let effective_border = if is_focused { Some(focus_border) } else { b_border };
                div()
                    .id(("dialog-button", idx))
                    .debug_selector(move || format!("dialog-button:{idx}"))
                    .m(px(4.0 * s))
                    .py(px(4.0 * s))
                    .px(px(12.0 * s))
                    .rounded(px(4.0 * s))
                    .line_height(px(18.0 * s))
                    .text_size(px(13.0 * s))
                    .bg(b_bg)
                    .text_color(b_fg)
                    .when_some(effective_border, |d, c| d.border_1().border_color(c))
                    .cursor_pointer()
                    .hover(move |st| st.bg(b_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_dialog(Some(idx), window, cx);
                    }))
                    .child(label.clone())
                    .into_any_element()
            })
            .collect();

        let check_row = dlg.checkbox.as_ref().map(|(label, checked)| {
            let toggle = checkbox("dialog-checkbox", *checked, cx)
                .debug_selector(|| "dialog-checkbox".into())
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(c) = this.dialog.as_mut().and_then(|d| d.checkbox.as_mut()) {
                        c.1 = !c.1;
                        cx.notify();
                    }
                }));
            div().flex().items_center().pt(px(12.0 * s)).child(toggle).child(label.clone())
        });

        let has_detail = dlg.detail.is_some();
        let message_text = dlg.message.clone();
        let detail_text = dlg.detail.clone().unwrap_or_else(|| dlg.message.clone());
        let focus = dlg.focus.clone();

        Some(
            div()
                .id("dialog-modal")
                .debug_selector(|| "dialog-modal".into())
                .absolute()
                .inset_0()
                .bg(gpui::hsla(0.0, 0.0, 0.0, 0.5))
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .id("dialog-box")
                        .debug_selector(|| "dialog-box".into())
                        .track_focus(&focus)
                        .min_w(px(MIN_WIDTH * s))
                        .max_w(px((vw * 0.9).max(MIN_WIDTH * s)))
                        .max_h(px((vh * 0.9).max(MIN_HEIGHT * s)))
                        .min_h(px(MIN_HEIGHT * s))
                        .p(px(BOX_PADDING * s))
                        .rounded(px(CORNER_RADIUS * s))
                        .bg(bg)
                        .text_color(fg)
                        .border_1()
                        .border_color(border)
                        .shadow(vec![BoxShadow {
                            color: shadow_color,
                            offset: point(px(0.0), px(0.0)),
                            blur_radius: px(SHADOW_BLUR * s),
                            spread_radius: px(0.0),
                            inset: false,
                        }])
                        .flex()
                        .flex_col()
                        .on_key_down(cx.listener(Self::dialog_key_down))
                        // Top toolbar row (close button)
                        .child(
                            div()
                                .h(px(TOOLBAR_HEIGHT * s))
                                .pb(px(4.0 * s))
                                .flex()
                                .items_center()
                                .justify_end()
                                .child(
                                    div()
                                        .id("dialog-close")
                                        .debug_selector(|| "dialog-close".into())
                                        .w(px(20.0 * s))
                                        .h(px(20.0 * s))
                                        .rounded(px(4.0 * s))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |st| st.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_dialog(None, window, cx);
                                        }))
                                        .child(icon("close", 16.0 * s, fg)),
                                ),
                        )
                        // Message row (icon + message/detail)
                        .child(
                            div()
                                .pl(px(12.0 * s))
                                .pr(px(8.0 * s))
                                .flex()
                                .items_start()
                                .child(
                                    div()
                                        .w(px(ICON_SIZE * s))
                                        .h(px(ICON_SIZE * s))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(dlg.severity.icon_name(), ICON_SIZE * s, icon_color)),
                                )
                                .child(
                                    div()
                                        .pl(px(12.0 * s))
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .when(has_detail, |d| {
                                            d.child(
                                                div()
                                                    .debug_selector(|| "dialog-message".into())
                                                    .text_size(px(14.0 * s))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .min_h(px(22.0 * s))
                                                    .mb(px(4.0 * s))
                                                    .whitespace_normal()
                                                    .child(message_text),
                                            )
                                        })
                                        .child(
                                            div()
                                                .debug_selector(|| "dialog-detail".into())
                                                .line_height(px(20.0 * s))
                                                .whitespace_normal()
                                                .child(detail_text),
                                        )
                                        .children(check_row),
                                ),
                        )
                        // Buttons row
                        .child(
                            div()
                                .pt(px(20.0 * s))
                                .pl(px(67.0 * s))
                                .flex()
                                .items_center()
                                .justify_end()
                                .children(buttons),
                        ),
                )
                .into_any_element(),
        )
    }
}
