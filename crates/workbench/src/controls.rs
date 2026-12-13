//! Reusable settings controls: checkbox and select box dropdown.
use crate::app::keystroke_name;
use crate::colors::color;
use crate::icons::icon;
use crate::scale::ui_scale;
use gpui::{
    App, Bounds, BoxShadow, ScrollHandle, Context, Div, ElementId, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Pixels, Render, Stateful, StatefulInteractiveElement, Styled, TextRun, Window, canvas, deferred, div, point, prelude::*, px,
};
use std::cell::Cell;
use std::rc::Rc;

const CHECKBOX_SIZE: f32 = 18.0;
const CHECKBOX_RADIUS: f32 = 3.0;
const CHECKBOX_MARGIN_RIGHT: f32 = 9.0;
const CHECKBOX_ICON_SIZE: f32 = 16.0;

const SELECT_WIDTH: f32 = 320.0;
const SELECT_HEIGHT: f32 = 26.0;
/// A title toolbar action's height.
const TOOLBAR_SELECT_HEIGHT: f32 = 22.0;
const SELECT_PAD_Y: f32 = 2.0;
const SELECT_PAD_X: f32 = 6.0;
const SELECT_RADIUS: f32 = 4.0;
const SELECT_FONT_SIZE: f32 = 13.0;
const CHEVRON_SIZE: f32 = 16.0;

const DROPDOWN_RADIUS: f32 = 8.0;
const DROPDOWN_SHADOW_BLUR: f32 = 8.0;
const OPTION_HEIGHT: f32 = 22.0;
const OPTION_PAD_LEFT: f32 = 8.0;
const OPTION_PAD_RIGHT: f32 = 6.0;
const DETAILS_PAD_Y: f32 = 5.0;
const DETAILS_PAD_X: f32 = 6.0;
const DETAILS_EST_HEIGHT: f32 = 28.0;
const OPTION_DETAIL_PAD_LEFT: f32 = 6.0;
const OPTION_DECORATOR_PAD_RIGHT: f32 = 10.0;
// selectBoxCustom: margins kept free around the list, and the fewest rows before flipping above
const DROPDOWN_MIN_BOTTOM_MARGIN: f32 = 32.0;
const DROPDOWN_MIN_TOP_MARGIN: f32 = 2.0;
const MIN_VISIBLE_OPTIONS: usize = 3;

/// Settings checkbox: 18×18 logical px, 1 px border, 3 px radius, 9 px right margin.
pub fn checkbox(id: impl Into<ElementId>, checked: bool, cx: &App) -> Stateful<Div> {
    let s = ui_scale(cx);
    let bg = color(cx, "settings.checkboxBackground");
    let border = color(cx, "settings.checkboxBorder");
    let fg = color(cx, "settings.checkboxForeground");
    div()
        .id(id)
        .w(px(CHECKBOX_SIZE * s))
        .h(px(CHECKBOX_SIZE * s))
        .flex_shrink_0()
        .mr(px(CHECKBOX_MARGIN_RIGHT * s))
        .rounded(px(CHECKBOX_RADIUS * s))
        .border_1()
        .border_color(border)
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(checked, |d| d.child(icon("check", CHECKBOX_ICON_SIZE * s, fg)))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectOption {
    pub label: String,
    /// Shown after the label at 0.7 opacity.
    pub detail: String,
    /// Right-aligned, e.g. "default".
    pub decorator: String,
    pub description: String,
    /// A dividing line, which can't be chosen.
    pub separator: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectBoxEvent {
    Changed(usize),
}

pub struct SelectBox {
    options: Vec<SelectOption>,
    selected: usize,
    focused: usize,
    hovered: Option<usize>,
    open: bool,
    focus: FocusHandle,
    box_bounds: Rc<Cell<Bounds<Pixels>>>,
    scroll: ScrollHandle,
    /// The width of a select box in a title toolbar, which also takes that look.
    toolbar_width: Option<f32>,
    disabled: bool,
}

impl EventEmitter<SelectBoxEvent> for SelectBox {}

impl Focusable for SelectBox {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SelectBox {
    pub fn new(options: Vec<SelectOption>, selected: usize, cx: &mut Context<Self>) -> Self {
        let clamped = if options.is_empty() { 0 } else { selected.min(options.len() - 1) };
        Self {
            options,
            selected: clamped,
            focused: clamped,
            hovered: None,
            open: false,
            focus: cx.focus_handle(),
            box_bounds: Rc::new(Cell::new(Bounds::default())),
            scroll: ScrollHandle::new(),
            toolbar_width: None,
            disabled: false,
        }
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            if disabled {
                self.open = false;
                self.hovered = None;
            }
            cx.notify();
        }
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub(crate) fn set_toolbar_width(&mut self, width: f32) {
        self.toolbar_width = Some(width);
    }

    pub(crate) fn set_options(&mut self, options: Vec<SelectOption>, selected: usize, cx: &mut Context<Self>) {
        let selected = selected.min(options.len().saturating_sub(1));
        if self.options != options || self.selected != selected {
            if !self.open || self.options != options {
                self.focused = selected;
            }
            (self.options, self.selected) = (options, selected);
            cx.notify();
        }
    }

    /// The next choosable option from `from` going `step`, or `from`.
    fn step(&self, from: usize, step: isize) -> usize {
        std::iter::successors(from.checked_add_signed(step), |i| i.checked_add_signed(step))
            .take_while(|&i| i < self.options.len())
            .find(|&i| !self.options[i].separator)
            .unwrap_or(from)
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn set_selected(&mut self, selected: usize, cx: &mut Context<Self>) {
        if self.options.is_empty() {
            return;
        }
        let clamped = selected.min(self.options.len() - 1);
        if self.selected != clamped {
            self.selected = clamped;
            if !self.open {
                self.focused = clamped;
            }
            cx.notify();
        }
    }

    fn open_dropdown(&mut self, cx: &mut Context<Self>) {
        if self.disabled || self.options.is_empty() {
            return;
        }
        self.open = true;
        self.focused = self.selected;
        self.hovered = None;
        self.scroll.scroll_to_item(self.focused);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            self.hovered = None;
            cx.notify();
        }
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.options.len() {
            self.close(cx);
            return;
        }
        let changed = self.selected != index;
        self.selected = index;
        self.focused = index;
        self.open = false;
        self.hovered = None;
        if changed {
            cx.emit(SelectBoxEvent::Changed(index));
        }
        cx.notify();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        let key = keystroke_name(&ev.keystroke);
        if !self.open {
            if matches!(key.as_str(), "enter" | "space" | "alt-down" | "down") {
                self.open_dropdown(cx);
                cx.stop_propagation();
            }
            return;
        }
        match key.as_str() {
            "up" => {
                self.focused = self.step(self.focused, -1);
                self.hovered = None;
                self.scroll.scroll_to_item(self.focused);
                cx.notify();
                cx.stop_propagation();
            }
            "down" => {
                self.focused = self.step(self.focused, 1);
                self.hovered = None;
                self.scroll.scroll_to_item(self.focused);
                cx.notify();
                cx.stop_propagation();
            }
            "enter" => {
                self.choose(self.focused, cx);
                cx.stop_propagation();
            }
            "escape" => {
                self.close(cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn active_description(&self) -> Option<&str> {
        let idx = self.hovered.unwrap_or(self.focused);
        self.options.get(idx).map(|o| o.description.as_str()).filter(|d| !d.is_empty())
    }
}

impl Render for SelectBox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let toolbar = self.toolbar_width.is_some();
        let key = |settings, toolbar_key| color(cx, if toolbar { toolbar_key } else { settings });
        let bg = key("settings.dropdownBackground", "dropdown.background");
        let fg = key("settings.dropdownForeground", "dropdown.foreground");
        let border = key("settings.dropdownBorder", "dropdown.border");
        let width = self.toolbar_width.unwrap_or(SELECT_WIDTH * s);
        let height = if toolbar { TOOLBAR_SELECT_HEIGHT } else { SELECT_HEIGHT } * s;
        let label = self.options.get(self.selected).map(|o| o.label.clone()).unwrap_or_default();
        let bounds_cell = self.box_bounds.clone();

        let trigger = div()
            .id("select-box")
            .debug_selector(|| "select-box".into())
            .relative()
            .w(px(width))
            .h(px(height))
            .when(!toolbar, |d| d.py(px(SELECT_PAD_Y * s)))
            .px(px(SELECT_PAD_X * s))
            .rounded(px(SELECT_RADIUS * s))
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_color(fg)
            .text_size(px(SELECT_FONT_SIZE * s))
            .flex()
            .items_center()
            .justify_between()
            .when(self.disabled, |d| d.opacity(0.5))
            .when(!self.disabled, |d| {
                d.cursor_pointer().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        window.focus(&this.focus, cx);
                        if this.open {
                            this.close(cx);
                        } else {
                            this.open_dropdown(cx);
                        }
                    }),
                )
            })
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
            .child(div().flex_shrink_0().child(icon("chevron-down", CHEVRON_SIZE * s, fg)))
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_cell.set(bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            );

        let dropdown = self.open.then(|| {
            let list_bg = color(cx, "dropdown.listBackground");
            let list_border = color(cx, "settings.dropdownListBorder");
            let shadow_color = color(cx, "widget.shadow");
            let focus_bg = color(cx, "quickInputList.focusBackground");
            let focus_fg = color(cx, "quickInputList.focusForeground");
            let hover_bg = color(cx, "list.hoverBackground");

            let description = self.active_description().map(str::to_string);
            let details_h = if description.is_some() { DETAILS_EST_HEIGHT * s } else { 0.0 };
            let b = self.box_bounds.get();
            let viewport_h = f32::from(window.viewport_size().height);
            let fit = |room: f32| ((room - details_h) / (OPTION_HEIGHT * s)).floor().max(0.0) as usize;
            let below = fit(viewport_h - f32::from(b.bottom()) - DROPDOWN_MIN_BOTTOM_MARGIN * s);
            let above = fit(f32::from(b.top()) - DROPDOWN_MIN_TOP_MARGIN * s);
            let n = self.options.len();
            // `selectBoxCustom.ts`: as wide as the longest option, and at least as the box.
            let longest = self
                .options
                .iter()
                .map(|o| {
                    let run = TextRun {
                        len: o.label.len(),
                        font: window.text_style().font(),
                        color: fg,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let size = px(SELECT_FONT_SIZE * s);
                    f32::from(window.text_system().shape_line(o.label.clone().into(), size, &[run], None).width).ceil()
                })
                .fold(0.0, f32::max);
            let list_width = if toolbar { width.max(longest + (OPTION_PAD_LEFT + OPTION_PAD_RIGHT + 8.0) * s) } else { width };
            let open_above = below < MIN_VISIBLE_OPTIONS && above > below && n > below;
            let visible = n.min(if open_above { above } else { below }).max(1);

            let rows: Vec<_> = self
                .options
                .iter()
                .enumerate()
                .map(|(i, opt)| {
                    if opt.separator {
                        return div()
                            .w_full()
                            .h(px(OPTION_HEIGHT * s))
                            .flex()
                            .items_center()
                            .child(div().w_full().h(px(1.0)).bg(color(cx, "menu.separatorBackground")))
                            .into_any_element();
                    }
                    let is_focused = i == self.focused;
                    div()
                        .id(("select-option", i))
                        .debug_selector(move || format!("select-option-{i}"))
                        .w_full()
                        .h(px(OPTION_HEIGHT * s))
                        .pl(px(OPTION_PAD_LEFT * s))
                        .pr(px(OPTION_PAD_RIGHT * s))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .when(is_focused, |d| d.bg(focus_bg).text_color(focus_fg))
                        .when(!is_focused, |d| d.hover(move |st| st.bg(hover_bg)))
                        .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                            let next = if *over { Some(i) } else if this.hovered == Some(i) { None } else { this.hovered };
                            if this.hovered != next {
                                this.hovered = next;
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.choose(i, cx);
                            }),
                        )
                        .child(div().flex_none().whitespace_nowrap().child(opt.label.clone()))
                        .when(!opt.detail.is_empty(), |d| {
                            d.child(
                                div()
                                    .min_w_0()
                                    .pl(px(OPTION_DETAIL_PAD_LEFT * s))
                                    .opacity(0.7)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(opt.detail.clone()),
                            )
                        })
                        .child(div().flex_1())
                        .when(!opt.decorator.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .pr(px(OPTION_DECORATOR_PAD_RIGHT * s))
                                    .whitespace_nowrap()
                                    .child(opt.decorator.clone()),
                            )
                        })
                        .into_any_element()
                })
                .collect();

            let mut panel = div()
                .id("select-dropdown")
                .debug_selector(|| "select-dropdown".into())
                .absolute()
                .left_0()
                .w(px(list_width))
                .bg(list_bg)
                .text_color(fg)
                .text_size(px(SELECT_FONT_SIZE * s))
                .border_1()
                .border_color(list_border)
                .rounded(px(DROPDOWN_RADIUS * s))
                .shadow(vec![BoxShadow {
                    color: shadow_color,
                    offset: point(px(0.0), px(2.0 * s)),
                    blur_radius: px(DROPDOWN_SHADOW_BLUR * s),
                    spread_radius: px(0.0),
                    inset: false,
                }])
                .overflow_hidden()
                .occlude()
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down_out(cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                    // Trigger's own mouse-down handler toggles closed; avoid closing then immediately re-opening.
                    if !this.box_bounds.get().contains(&ev.position) {
                        this.close(cx);
                    }
                }))
                .child(
                    div()
                        .id("select-options")
                        .w_full()
                        .h(px(visible as f32 * OPTION_HEIGHT * s))
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .children(rows),
                )
                .when_some(description, |d, desc| {
                    d.child(
                        div()
                            .debug_selector(|| "select-details".into())
                            .w_full()
                            .py(px(DETAILS_PAD_Y * s))
                            .px(px(DETAILS_PAD_X * s))
                            .border_t_1()
                            .border_color(list_border)
                            .child(desc),
                    )
                });

            panel = if open_above { panel.bottom(px(height)) } else { panel.top(px(height)) };
            deferred(panel).with_priority(1)
        });

        div()
            .relative()
            .w(px(width))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(trigger)
            .children(dropdown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use edoctsur_theme::Theme;
    use gpui::{Modifiers, TestAppContext};
    use std::cell::RefCell;

    fn set_theme(cx: &mut TestAppContext) {
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
    }

    fn sample_options() -> Vec<SelectOption> {
        vec![
            SelectOption { label: "Alpha".into(), description: "First option".into(), ..Default::default() },
            SelectOption { label: "Beta".into(), description: "Second option".into(), ..Default::default() },
            SelectOption { label: "Gamma".into(), description: String::new(), ..Default::default() },
        ]
    }

    #[gpui::test]
    fn select_box_keyboard(cx: &mut TestAppContext) {
        set_theme(cx);
        let events = Rc::new(RefCell::new(Vec::new()));
        let (sb, vcx) = cx.add_window_view(|_, cx| SelectBox::new(sample_options(), 0, cx));
        let events_sub = events.clone();
        vcx.update(|window, cx| {
            cx.subscribe(&sb, move |_, ev: &SelectBoxEvent, _| {
                events_sub.borrow_mut().push(*ev);
            })
            .detach();
            window.focus(&sb.focus_handle(cx), cx);
        });
        vcx.run_until_parked();

        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(sb.read_with(vcx, |s, _| s.open), "Enter should open the dropdown");

        vcx.simulate_keystrokes("down down enter");
        vcx.run_until_parked();
        assert_eq!(sb.read_with(vcx, |s, _| s.selected()), 2);
        assert!(!sb.read_with(vcx, |s, _| s.open));
        assert_eq!(*events.borrow(), vec![SelectBoxEvent::Changed(2)]);

        // Opening, moving, and pressing Escape leaves selection unchanged.
        vcx.simulate_keystrokes("enter up escape");
        vcx.run_until_parked();
        assert_eq!(sb.read_with(vcx, |s, _| s.selected()), 2);
        assert!(!sb.read_with(vcx, |s, _| s.open));
        assert_eq!(*events.borrow(), vec![SelectBoxEvent::Changed(2)]);
    }

    #[gpui::test]
    fn select_box_click_option(cx: &mut TestAppContext) {
        set_theme(cx);
        let events = Rc::new(RefCell::new(Vec::new()));
        let (sb, vcx) = cx.add_window_view(|_, cx| SelectBox::new(sample_options(), 0, cx));
        let events_sub = events.clone();
        vcx.update(|_, cx| {
            cx.subscribe(&sb, move |_, ev: &SelectBoxEvent, _| {
                events_sub.borrow_mut().push(*ev);
            })
            .detach();
        });
        vcx.run_until_parked();

        let box_bounds = vcx.debug_bounds("select-box").expect("select box should render");
        vcx.simulate_click(box_bounds.center(), Modifiers::none());
        vcx.run_until_parked();
        assert!(sb.read_with(vcx, |s, _| s.open), "clicking box should open dropdown");

        let opt1 = vcx.debug_bounds("select-option-1").expect("option 1 should render");
        vcx.simulate_click(opt1.center(), Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(sb.read_with(vcx, |s, _| s.selected()), 1);
        assert!(!sb.read_with(vcx, |s, _| s.open));
        assert_eq!(*events.borrow(), vec![SelectBoxEvent::Changed(1)]);

        // Re-open and click outside to close without changing selection.
        vcx.simulate_click(box_bounds.center(), Modifiers::none());
        vcx.run_until_parked();
        assert!(sb.read_with(vcx, |s, _| s.open));
        vcx.simulate_click(point(px(500.0), px(300.0)), Modifiers::none());
        vcx.run_until_parked();
        assert!(!sb.read_with(vcx, |s, _| s.open));
        assert_eq!(sb.read_with(vcx, |s, _| s.selected()), 1);
    }
}
