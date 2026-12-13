//! Code-OSS `modalEditorPart.ts`: one editor in a panel over the dimmed workbench, which can be
//! dragged, resized, maximized or moved into the editor area.

use crate::app::{Sash, Workbench};
use crate::colors::color;
use crate::editor_area::TabContent;
use crate::find_widget::tooltip_text;
use crate::icons::icon;
use crate::layout::{Rect, TITLE_BAR_HEIGHT};
use crate::scale::ui_scale;
use gpui::{
    AnyElement, Context, CursorStyle, FocusHandle, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Size, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
    px, rgba,
};

/// Code-OSS `MODAL_*`.
const MIN: (f32, f32) = (400., 300.);
const MAX_DEFAULT: (f32, f32) = (1400., 900.);
const MAXIMIZED_PADDING: f32 = 16.;
const HEADER_HEIGHT: f32 = 32.;

/// Code-OSS `defaultModalEditorAllowableCommands`: the `workbench.` commands a key may still run
/// while the panel is open.
const ALLOWED: &[&str] = &[
    "workbench.action.quit",
    "workbench.action.reloadWindow",
    "workbench.action.toggleFullScreen",
    "workbench.action.gotoSymbol",
    "workbench.action.gotoLine",
    "workbench.action.closeActiveEditor",
    "workbench.action.closeAllEditors",
    "workbench.action.closeEditorsInGroup",
    "workbench.action.closeUnmodifiedEditors",
    "workbench.action.zoomIn",
    "workbench.action.zoomOut",
    "workbench.action.zoomReset",
    "workbench.action.files.save",
    "workbench.action.files.saveAll",
    "workbench.action.files.revert",
    "workbench.action.openSettings",
    "workbench.action.openSettings2",
    "workbench.action.openSettingsJson",
    "workbench.action.openGlobalSettings",
    "workbench.action.openApplicationSettingsJson",
    "workbench.action.openRawDefaultSettings",
    "workbench.action.openWorkspaceSettings",
    "workbench.action.openWorkspaceSettingsFile",
    "workbench.action.openFolderSettings",
    "workbench.action.openFolderSettingsFile",
    "workbench.action.openRemoteSettings",
    "workbench.action.openRemoteSettingsFile",
    "workbench.action.openAccessibilitySettings",
    "workbench.action.configureLanguageBasedSettings",
    "workbench.action.openGlobalKeybindings",
    "workbench.action.openDefaultKeybindingsFile",
    "workbench.action.openGlobalKeybindingsFile",
    "workbench.action.openKeyboardLayoutPicker",
];

pub(crate) struct ModalEditor {
    /// `Extension` or `RunningExtensions`.
    pub(crate) content: TabContent,
    pub(crate) title: String,
    maximized: bool,
    /// Where it was dragged or resized to; centred until then.
    custom: Option<Rect>,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
}

/// Where the panel goes in a `view` of the window, at UI scale `s`.
fn place(modal: &ModalEditor, view: Size<Pixels>, s: f32) -> Rect {
    let (width, height) = (f32::from(view.width), f32::from(view.height));
    let top = TITLE_BAR_HEIGHT * s;
    let below = (height - top).max(0.);
    if modal.maximized {
        let w = (width - MAXIMIZED_PADDING * s).max(0.);
        let h = (below - top.max(MAXIMIZED_PADDING * s)).max(0.);
        return Rect { x: (width - w) / 2., y: ((height - h) / 2.).max(top), w, h };
    }
    match modal.custom {
        Some(at) => {
            let (w, h) = (at.w.min(width), at.h.min(below));
            Rect { x: at.x.clamp(0., width - w), y: at.y.clamp(top, top + below - h), w, h }
        }
        None => {
            let w = (width * 0.8).min(MAX_DEFAULT.0 * s);
            let h = (below * 0.8).min(MAX_DEFAULT.1 * s);
            Rect { x: (width - w) / 2., y: ((height - h) / 2.).max(top), w, h }
        }
    }
}

impl Workbench {
    pub(crate) fn open_modal(&mut self, content: TabContent, title: String, window: &mut Window, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        let (previous, maximized, custom) = match self.modal.take() {
            Some(open) => (open.previous, open.maximized, open.custom),
            None => (window.focused(cx), false, None),
        };
        window.focus(&focus, cx);
        self.modal = Some(ModalEditor { content, title, maximized, custom, focus, previous });
        self.drop_closed_extension_pages();
        cx.notify();
    }

    pub(crate) fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.modal.take() else { return };
        match modal.previous {
            Some(previous) => window.focus(&previous, cx),
            None => self.focus_active_editor(window, cx),
        }
        self.drop_closed_extension_pages();
        cx.notify();
    }

    /// "Open Modal Editor in Main Window".
    fn move_modal_to_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.modal.take() else { return };
        let tab = self.area.model.open_custom(modal.title);
        self.area.content.insert(tab, modal.content);
        self.tabs_changed(true, window, cx);
    }

    /// Whether the open panel keeps a key bound to `id` from running it. Menus and buttons still do.
    pub(crate) fn modal_swallows(&self, id: &str) -> bool {
        self.modal.is_some() && id.starts_with("workbench.") && !ALLOWED.contains(&id)
    }

    /// Moves the panel (`edges` both 0) or the edges of it named (-1 left or top, 1 right or bottom).
    pub(crate) fn drag_modal(&mut self, edges: (i8, i8), dx: f32, dy: f32, view: Size<Pixels>, s: f32) {
        let Some(modal) = &mut self.modal else { return };
        if modal.maximized {
            return;
        }
        let mut at = place(modal, view, s);
        if edges == (0, 0) {
            (at.x, at.y) = (at.x + dx, at.y + dy);
        }
        // An edge stops at the least size; the opposite one stays.
        let resize = |start: &mut f32, size: &mut f32, edge: i8, by: f32, least: f32| {
            let end = *start + *size;
            match edge {
                -1 => {
                    *size = (*size - by).max(least);
                    *start = end - *size;
                }
                1 => *size = (*size + by).max(least),
                _ => {}
            }
        };
        resize(&mut at.x, &mut at.w, edges.0, dx, MIN.0 * s);
        resize(&mut at.y, &mut at.h, edges.1, dy, MIN.1 * s);
        modal.custom = Some(at);
        modal.custom = Some(place(modal, view, s));
    }

    pub(crate) fn render_modal(&mut self, view: Size<Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = ui_scale(cx);
        let modal = self.modal.as_ref()?;
        let at = place(modal, view, s);
        let is_running = matches!(modal.content, TabContent::RunningExtensions);
        let (maximized, focus, title) = (modal.maximized, modal.focus.clone(), modal.title.clone());
        let body = match &modal.content {
            TabContent::Extension(id) => {
                let id = id.clone();
                self.render_extension_editor(&id, at.w / s, cx)
            }
            _ => self.render_running_extensions(cx),
        };
        let fg = color(cx, "titleBar.activeForeground");
        let hover = color(cx, "toolbar.hoverBackground");
        let running_actions = if is_running {
            self.render_running_extensions_title_actions(s, fg, hover, cx)
        } else {
            Vec::new()
        };
        let button = |id: &'static str, name: &str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex()
                .items_center()
                .justify_center()
                .size(px(22. * s))
                .rounded(px(5. * s))
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .tooltip(tooltip_text(label.to_string()))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(name, 16. * s, fg))
        };
        let (size_icon, size_label) = match maximized {
            true => ("screen-normal", "Restore Modal Editor"),
            false => ("screen-full", "Maximize Modal Editor"),
        };
        let header = div()
            .debug_selector(|| "modal-header".into())
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4. * s))
            .h(px(HEADER_HEIGHT * s))
            .pl(px(10. * s))
            .pr(px(8. * s))
            .bg(color(cx, "titleBar.activeBackground"))
            .border_b_1()
            .border_color(crate::colors::color_or(cx, &["titleBar.border", "editorWidget.border"]))
            .text_color(fg)
            .on_mouse_down(MouseButton::Left, cx.listener(|wb, ev: &MouseDownEvent, _, cx| {
                let Some(modal) = &mut wb.modal else { return };
                if ev.click_count == 2 {
                    modal.maximized = !modal.maximized;
                } else {
                    wb.sash = Some(Sash::Modal { edges: (0, 0), last: ev.position });
                }
                cx.notify();
            }))
            .child(icon("extensions", 16. * s, fg))
            .child(div().flex_1().min_w_0().truncate().text_size(px(12. * s)).font_weight(FontWeight::SEMIBOLD).child(title))
            .children(running_actions)
            .child(button("modal-move", "open-in-product", "Open Modal Editor in Main Window").on_click(
                cx.listener(|wb, _, window, cx| wb.move_modal_to_editor(window, cx)),
            ))
            .child(button("modal-maximize", size_icon, size_label).on_click(cx.listener(|wb, _, _, cx| {
                if let Some(modal) = &mut wb.modal {
                    modal.maximized = !modal.maximized;
                    cx.notify();
                }
            })))
            .child(button("modal-close", "close", "Close Modal Editor").on_click(cx.listener(|wb, _, window, cx| wb.close_modal(window, cx))));

        // Edges and corners.
        let handles = [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)].map(|(x, y): (i8, i8)| {
            let grip = px(4. * s);
            div()
                .debug_selector(move || format!("modal-resize:{x},{y}"))
                .absolute()
                .occlude()
                .map(|d| match x {
                    -1 => d.left_0().w(grip),
                    1 => d.right_0().w(grip),
                    _ => d.left(grip).right(grip),
                })
                .map(|d| match y {
                    -1 => d.top_0().h(grip),
                    1 => d.bottom_0().h(grip),
                    _ => d.top(grip).bottom(grip),
                })
                .cursor(match (x, y) {
                    (_, 0) => CursorStyle::ResizeLeftRight,
                    (0, _) => CursorStyle::ResizeUpDown,
                    _ if x == y => CursorStyle::ResizeUpLeftDownRight,
                    _ => CursorStyle::ResizeUpRightDownLeft,
                })
                .on_mouse_down(MouseButton::Left, cx.listener(move |wb, ev: &MouseDownEvent, _, cx| {
                    wb.sash = Some(Sash::Modal { edges: (x, y), last: ev.position });
                    cx.stop_propagation();
                }))
        });
        let panel = div()
            .id("modal-editor")
            .debug_selector(|| "modal-editor".into())
            .track_focus(&focus)
            .absolute()
            .left(px(at.x))
            .top(px(at.y))
            .w(px(at.w))
            .h(px(at.h))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(8. * s))
            .border_1()
            .border_color(color(cx, "editorWidget.border"))
            .bg(color(cx, "editor.background"))
            .shadow_xl()
            // A press inside is not a press beside it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
            .when(!maximized, |d| d.children(handles));
        fn follow_drag<E: InteractiveElement>(element: E, cx: &mut Context<Workbench>) -> E {
            element.on_mouse_move(cx.listener(Workbench::on_mouse_move)).on_mouse_up(
                MouseButton::Left,
                cx.listener(|wb, _, _, cx| {
                    if wb.sash.take().is_some() {
                        cx.notify();
                    }
                }),
            )
        }
        let dim = rgba(0x00000080);
        let title_height = px(TITLE_BAR_HEIGHT * s);
        Some(
            div()
                .absolute()
                .inset_0()
                // Only dims the title bar, whose window controls must stay usable.
                .child(div().absolute().top_0().left_0().right_0().h(title_height).bg(dim))
                .child(follow_drag(
                    div()
                        .absolute()
                        .top(title_height)
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .occlude()
                        .bg(dim)
                        .on_mouse_down(MouseButton::Left, cx.listener(|wb, _, window, cx| {
                            wb.close_modal(window, cx);
                            cx.stop_propagation();
                        })),
                    cx,
                ))
                // The panel occludes the workbench, so a drag over it is followed here.
                .child(follow_drag(panel.occlude(), cx))
                .into_any_element(),
        )
    }
}
