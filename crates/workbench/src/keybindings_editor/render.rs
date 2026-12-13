//! Rendering for the Keyboard Shortcuts editor, following Code-OSS `keybindingsEditor.css` and `keybindings.css` layout data.
use super::define::{DEFINE_MESSAGE, DefineWidget};
use super::search::RowMatch;
use super::{KeybindingsEditor, KeybindingsEditorEvent};
use crate::colors::{color, hsla, rgba_or};
use crate::icons::icon;
use crate::keybinding_rows::KeybindingRow;
use crate::keymap::key_label;
use crate::scale::ui_scale;
use gpui::{
    AnyElement, App, BoxShadow, Context, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, StyledText, TextRun, Window, div, font,
    point, prelude::*, px, relative, transparent_black,
};
use std::ops::Range;

// Code-OSS layout metrics (logical px, from keybindingsEditor.css and keybindings.css).
const EDITOR_PAD_TOP: f32 = 11.0;
const EDITOR_PAD_LEFT: f32 = 27.0;
const HEADER_PAD_RIGHT: f32 = 10.0;
const HEADER_PAD_BOTTOM: f32 = 11.0;

const TOGGLES_RIGHT: f32 = 10.0;
const TOGGLES_MARGIN_TOP: f32 = 4.0;
const TOGGLE_W: f32 = 16.0;
const TOGGLE_H: f32 = 18.0;
const TOGGLE_PAD: f32 = 2.0;
const TOGGLE_MARGIN_RIGHT: f32 = 4.0;
const RECORDING_BADGE_PAD: f32 = 4.0;
const RECORDING_BADGE_MARGIN_RIGHT: f32 = 8.0;

const HEADER_ROW_HEIGHT: f32 = 30.0;
const DATA_ROW_HEIGHT: f32 = 24.0;
const DATA_ROW_TWO_LINE_HEIGHT: f32 = 40.0;
const ACTIONS_COL_WIDTH: f32 = 40.0;
const ACTIONS_PAD_LEFT: f32 = 20.0;
const CELL_PAD_LEFT: f32 = 10.0;
const ACTION_ICON_SIZE: f32 = 16.0;
const ACTION_ICON_MARGIN_TOP: f32 = 3.0;
const SUBTITLE_MARGIN_TOP: f32 = 2.0;

const COL_WEIGHT_COMMAND: f32 = 0.30;
const COL_WEIGHT_KEYBINDING: f32 = 0.20;
const COL_WEIGHT_WHEN: f32 = 0.35;
const COL_WEIGHT_SOURCE: f32 = 0.15;

const FONT_SIZE: f32 = 13.0;
const CHIP_FONT_SIZE: f32 = 11.0;

const DEFINE_PAD: f32 = 10.0;
const DEFINE_RADIUS: f32 = 8.0;
const DEFINE_CONTENT_WIDTH: f32 = 400.0;
const DEFINE_INPUT_MARGIN_TOP: f32 = 10.0;
const DEFINE_INPUT_HEIGHT: f32 = 26.0;
const DEFINE_CHIP_MARGIN_X: f32 = 4.0;
const DEFINE_SHADOW_BLUR: f32 = 8.0;

fn opt_color(cx: &App, key: &str) -> Hsla {
    rgba_or(cx, &[key]).map_or_else(transparent_black, hsla)
}

struct SimpleTooltip(SharedString);

impl Render for SimpleTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        div()
            .px(px(8.0 * s))
            .py(px(4.0 * s))
            .bg(color(cx, "editorHoverWidget.background"))
            .border_1()
            .border_color(color(cx, "editorHoverWidget.border"))
            .text_color(color(cx, "editorHoverWidget.foreground"))
            .font_family("Segoe UI")
            .text_size(px(12.0 * s))
            .child(self.0.clone())
    }
}

fn tooltip(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    let label = label.into();
    move |_, cx| cx.new(|_| SimpleTooltip(label.clone())).into()
}

fn highlight_text(text: &str, matches: &[Range<usize>], fg: Hsla, highlight_fg: Hsla) -> AnyElement {
    highlight_text_in(text, matches, fg, highlight_fg, font("Segoe UI"))
}

fn highlight_text_in(text: &str, matches: &[Range<usize>], fg: Hsla, highlight_fg: Hsla, normal_font: gpui::Font) -> AnyElement {
    if matches.is_empty() {
        return div()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(text.to_string())
            .into_any_element();
    }
    let mut bold_font = normal_font.clone();
    bold_font.weight = FontWeight::BOLD;

    let mut runs = Vec::new();
    let mut cursor = 0usize;
    for r in matches {
        let start = r.start.min(text.len());
        let end = r.end.min(text.len());
        if start > cursor {
            runs.push(TextRun {
                len: start - cursor,
                font: normal_font.clone(),
                color: fg,
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
        if end > start {
            runs.push(TextRun {
                len: end - start,
                font: bold_font.clone(),
                color: highlight_fg,
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
        cursor = end;
    }
    if cursor < text.len() {
        runs.push(TextRun {
            len: text.len() - cursor,
            font: normal_font,
            color: fg,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }

    div()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(StyledText::new(text.to_string()).with_runs(runs))
        .into_any_element()
}

/// Renders a Windows keybinding string like `"Ctrl+Shift+P"` or `"Ctrl+K Ctrl+S"` as keycap chips.
pub(crate) fn render_keybinding_chips(label: &str, s: f32, cx: &App) -> AnyElement {
    let chip_bg = color(cx, "keybindingLabel.background");
    let chip_fg = color(cx, "keybindingLabel.foreground");
    let chip_border = color(cx, "keybindingLabel.border");
    let chip_bottom = color(cx, "keybindingLabel.bottomBorder");

    let mut row = div().flex().items_center().gap(px(3.0 * s)).flex_none();
    for (ci, chord) in label.split(' ').enumerate() {
        if ci > 0 {
            row = row.child(div().w(px(6.0 * s)));
        }
        for (ki, key) in chord.split('+').enumerate() {
            if ki > 0 {
                row = row.child(div().text_size(px(CHIP_FONT_SIZE * s)).text_color(chip_fg).child("+"));
            }
            let key_owned = key.to_string();
            let sel = format!("keycap:{key_owned}");
            row = row.child(
                div()
                    .debug_selector(move || sel.clone())
                    .px(px(4.0 * s))
                    .py(px(1.0 * s))
                    .rounded(px(3.0 * s))
                    .bg(chip_bg)
                    .text_color(chip_fg)
                    .text_size(px(CHIP_FONT_SIZE * s))
                    .border_1()
                    .border_color(chip_border)
                    .border_b_2()
                    .border_color(chip_bottom)
                    .child(key_owned),
            );
        }
    }
    row.into_any_element()
}

impl KeybindingsEditor {
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let fg = color(cx, "foreground");
        let active_bg = color(cx, "inputOption.activeBackground");
        let active_border = color(cx, "inputOption.activeBorder");
        let active_fg = color(cx, "inputOption.activeForeground");
        let hover_bg = opt_color(cx, "inputOption.hoverBackground");

        let recording_badge = self.recording.then(|| {
            div()
                .debug_selector(|| "kb-recording-badge".into())
                .p(px(RECORDING_BADGE_PAD * s))
                .mr(px(RECORDING_BADGE_MARGIN_RIGHT * s))
                .rounded(px(2.0 * s))
                .bg(color(cx, "badge.background"))
                .text_color(color(cx, "badge.foreground"))
                .text_size(px(11.0 * s))
                .line_height(px(11.0 * s))
                .child("Recording Keys")
        });

        let toggle = |id: &'static str, sel: &'static str, codicon: &'static str, tip: &'static str, active: bool| {
            let icon_fg = if active { active_fg } else { fg };
            div()
                .id(id)
                .debug_selector(move || sel.into())
                .w(px(TOGGLE_W * s))
                .h(px(TOGGLE_H * s))
                .p(px(TOGGLE_PAD * s))
                .mr(px(TOGGLE_MARGIN_RIGHT * s))
                .rounded(px(3.0 * s))
                .border_1()
                .border_color(if active { active_border } else { transparent_black() })
                .when(active, |d| d.bg(active_bg))
                .hover(move |st| st.bg(if active { active_bg } else { hover_bg }))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(!crate::context_menu::menu_open(cx), |d| d.tooltip(tooltip(tip)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(codicon, 14.0 * s, icon_fg))
        };

        let record_btn = toggle(
            "kb-record-keys",
            "kb-record-keys",
            "record-keys",
            "Record Keys (Alt+K)",
            self.recording,
        )
        .on_click(cx.listener(|this, _, window, cx| {
            this.toggle_recording(window, cx);
        }));

        let sort_btn = toggle(
            "kb-sort-precedence",
            "kb-sort-precedence",
            "sort-precedence",
            "Sort by Precedence (Highest first) (Alt+P)",
            self.by_precedence,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.toggle_by_precedence(cx);
        }));

        let overlay = div()
            .absolute()
            .right(px(TOGGLES_RIGHT * s))
            .top_0()
            .mt(px(TOGGLES_MARGIN_TOP * s))
            .flex()
            .items_center()
            .children(recording_badge)
            .child(record_btn)
            .child(sort_btn);

        div()
            .w_full()
            .flex_none()
            .pr(px(HEADER_PAD_RIGHT * s))
            .pb(px(HEADER_PAD_BOTTOM * s))
            .child(div().relative().w_full().child(self.query.clone()).child(overlay))
    }

    fn render_table_header(&self, cx: &App) -> impl IntoElement {
        let s = ui_scale(cx);
        let header_bg = opt_color(cx, "keybindingTable.headerBackground");
        let fg = color(cx, "foreground");

        let col = |title: &'static str, weight: f32| {
            div()
                .w(relative(weight))
                .min_w_0()
                .pl(px(CELL_PAD_LEFT * s))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(title)
        };

        div()
            .debug_selector(|| "kb-table-header".into())
            .w_full()
            .flex_none()
            .h(px(HEADER_ROW_HEIGHT * s))
            .bg(header_bg)
            .text_color(fg)
            .text_size(px(FONT_SIZE * s))
            .font_weight(FontWeight::BOLD)
            .flex()
            .items_center()
            .child(div().w(px(ACTIONS_COL_WIDTH * s)).flex_none().pl(px(ACTIONS_PAD_LEFT * s)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .child(col("Command", COL_WEIGHT_COMMAND))
                    .child(col("Keybinding", COL_WEIGHT_KEYBINDING))
                    .child(col("When", COL_WEIGHT_WHEN))
                    .child(col("Source", COL_WEIGHT_SOURCE)),
            )
    }

    fn render_data_row(
        &self,
        visible_idx: usize,
        row: &KeybindingRow,
        m: &RowMatch,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = ui_scale(cx);
        let selected = self.selected == visible_idx;
        let hovered = self.hovered_row == Some(visible_idx);
        let two_line = row.label.is_some() && !m.command_matches.is_empty();
        let row_h = if two_line { DATA_ROW_TWO_LINE_HEIGHT } else { DATA_ROW_HEIGHT };

        let bg = if selected {
            color(cx, "list.activeSelectionBackground")
        } else if hovered {
            opt_color(cx, "list.hoverBackground")
        } else if visible_idx % 2 == 1 {
            opt_color(cx, "keybindingTable.rowsBackground")
        } else {
            transparent_black()
        };
        let fg = if selected {
            color(cx, "list.activeSelectionForeground")
        } else {
            color(cx, "foreground")
        };
        let highlight_fg = color(cx, "list.highlightForeground");

        let is_bound = row.keys.is_some();
        let show_action = hovered || selected;
        let row_for_action = row.clone();
        let action_icon = show_action.then(|| {
            let (codicon, tip) = if is_bound {
                ("edit", "Change Keybinding")
            } else {
                ("add", "Add Keybinding")
            };
            div()
                .id(("kb-row-action", visible_idx))
                .mt(px(ACTION_ICON_MARGIN_TOP * s))
                .w(px(ACTION_ICON_SIZE * s))
                .h(px(ACTION_ICON_SIZE * s))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(!crate::context_menu::menu_open(cx), |d| d.tooltip(tooltip(tip)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.select_row(visible_idx, cx);
                        this.open_define(row_for_action.clone(), !is_bound, window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(icon(codicon, ACTION_ICON_SIZE * s, fg))
        });

        let command_tooltip = match &row.label {
            Some(label) => format!("{label} ({})", row.command),
            None => row.command.clone(),
        };
        let command_cell = {
            // the command id is `.command-id.code`: editor font at 90%
            let code_font = cx
                .try_global::<crate::editor_view::EditorFont>()
                .map_or_else(|| font("Consolas"), |f| f.font.clone());
            let command_id = || {
                div()
                    .font_family(code_font.family.clone())
                    .text_size(px(FONT_SIZE * 0.9 * s))
                    .child(highlight_text_in(&row.command, &m.command_matches, fg, highlight_fg, code_font.clone()))
            };
            let primary = match &row.label {
                Some(label) => div().child(highlight_text(label, &m.label_matches, fg, highlight_fg)),
                None => command_id(),
            };
            let secondary = two_line.then(|| command_id().mt(px(SUBTITLE_MARGIN_TOP * s)));
            div()
                .id(("kb-cmd-cell", visible_idx))
                .w(relative(COL_WEIGHT_COMMAND))
                .min_w_0()
                .pl(px(CELL_PAD_LEFT * s))
                .overflow_hidden()
                .flex()
                .flex_col()
                .justify_center()
                .when(!crate::context_menu::menu_open(cx), |d| d.tooltip(tooltip(command_tooltip)))
                .child(primary)
                .children(secondary)
        };

        let keybinding_cell = {
            let chips = row.keys.as_deref().map(|k| render_keybinding_chips(&key_label(k), s, cx));
            div()
                .w(relative(COL_WEIGHT_KEYBINDING))
                .min_w_0()
                .pl(px(CELL_PAD_LEFT * s))
                .overflow_hidden()
                .flex()
                .items_center()
                .children(chips)
        };

        let editing_when = self
            .when_edit
            .as_ref()
            .filter(|we| selected && we.row == *row)
            .map(|we| we.input.clone());

        let when_cell = if let Some(input) = editing_when {
            div()
                .id(("kb-when-edit", visible_idx))
                .debug_selector(|| "kb-when-input".into())
                .w(relative(COL_WEIGHT_WHEN))
                .min_w_0()
                .pl(px(CELL_PAD_LEFT * s))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(input)
        } else {
            let (when_el, when_tip) = match &row.when {
                Some(w) if !w.is_empty() => (
                    highlight_text(w, &m.when_matches, fg, highlight_fg),
                    w.clone(),
                ),
                _ => (
                    div().opacity(0.7).child("-").into_any_element(),
                    "No when context".to_string(),
                ),
            };
            div()
                .id(("kb-when-cell", visible_idx))
                .w(relative(COL_WEIGHT_WHEN))
                .min_w_0()
                .pl(px(CELL_PAD_LEFT * s))
                .overflow_hidden()
                .when(!crate::context_menu::menu_open(cx), |d| d.tooltip(tooltip(when_tip)))
                .child(when_el)
        };

        let source_text = row.source_text().to_string();
        let source_selector = format!("keybinding-source:{source_text}");
        let source_cell = div()
            .debug_selector(move || source_selector.clone())
            .w(relative(COL_WEIGHT_SOURCE))
            .min_w_0()
            .pl(px(CELL_PAD_LEFT * s))
            .overflow_hidden()
            .child(highlight_text(&source_text, &m.source_matches, fg, highlight_fg));

        let row_for_dbl = row.clone();
        let row_clone = row.clone();
        div()
            .id(("kb-row", visible_idx))
            .debug_selector(move || format!("kb-row-{visible_idx}"))
            .w_full()
            .h(px(row_h * s))
            .bg(bg)
            .text_color(fg)
            .text_size(px(FONT_SIZE * s))
            .flex()
            .items_center()
            .cursor_pointer()
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                let next = if *over {
                    Some(visible_idx)
                } else if this.hovered_row == Some(visible_idx) {
                    None
                } else {
                    this.hovered_row
                };
                if this.hovered_row != next {
                    this.hovered_row = next;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.select_row(visible_idx, cx);
                    if ev.click_count == 2 {
                        let add = row_for_dbl.keys.is_none();
                        this.open_define(row_for_dbl.clone(), add, window, cx);
                    } else {
                        window.focus(&this.focus, cx);
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.select_row(visible_idx, cx);
                    cx.emit(KeybindingsEditorEvent::OpenContextMenu {
                        row: row_clone.clone(),
                        at: ev.position,
                    });
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .w(px(ACTIONS_COL_WIDTH * s))
                    .flex_none()
                    .h_full()
                    .pl(px(ACTIONS_PAD_LEFT * s))
                    .flex()
                    .items_start()
                    .children(action_icon),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .child(command_cell)
                    .child(keybinding_cell)
                    .child(when_cell)
                    .child(source_cell),
            )
            .into_any_element()
    }
    fn render_define_widget(&self, w: &DefineWidget, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let bg = color(cx, "editorWidget.background");
        let border = color(cx, "editorWidget.border");
        let fg = color(cx, "foreground");
        let shadow_color = color(cx, "widget.shadow");
        let input_bg = color(cx, "input.background");
        let input_fg = color(cx, "input.foreground");
        let focus_border = color(cx, "focusBorder");
        let link_fg = color(cx, "textLink.foreground");

        let user_key = w.user_key().unwrap_or_default();

        let chips_row = (!w.keys.is_empty()).then(|| {
            let mut row = div()
                .debug_selector(|| "kb-define-chips".into())
                .mt(px(DEFINE_INPUT_MARGIN_TOP * s))
                .w(px(DEFINE_CONTENT_WIDTH * s))
                .flex()
                .items_center()
                .justify_center();
            for (i, part) in w.keys.iter().enumerate() {
                if i > 0 {
                    row = row.child(
                        div()
                            .mx(px(DEFINE_CHIP_MARGIN_X * s))
                            .text_size(px(FONT_SIZE * s))
                            .text_color(fg)
                            .child("chord to"),
                    );
                }
                row = row.child(
                    div()
                        .mx(px(DEFINE_CHIP_MARGIN_X * s))
                        .child(render_keybinding_chips(&key_label(part), s, cx)),
                );
            }
            row
        });

        let existing_line = w.existing_message().map(|msg| {
            let quoted = format!("\"{user_key}\"");
            div()
                .id("kb-define-existing")
                .debug_selector(|| "kb-define-existing".into())
                .mt(px(DEFINE_INPUT_MARGIN_TOP * s))
                .w(px(DEFINE_CONTENT_WIDTH * s))
                .flex()
                .justify_center()
                .text_size(px(FONT_SIZE * s))
                .text_color(link_fg)
                .underline()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.close_define(window, cx);
                        this.search(&quoted, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(msg)
        });

        let card = div()
            .debug_selector(|| "kb-define-widget".into())
            .p(px(DEFINE_PAD * s))
            .rounded(px(DEFINE_RADIUS * s))
            .bg(bg)
            .text_color(fg)
            .border_1()
            .border_color(border)
            .shadow(vec![BoxShadow {
                color: shadow_color,
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(DEFINE_SHADOW_BLUR * s),
                spread_radius: px(0.0),
                inset: false,
            }])
            .flex()
            .flex_col()
            .items_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w(px(DEFINE_CONTENT_WIDTH * s))
                    .text_size(px(FONT_SIZE * s))
                    .flex()
                    .justify_center()
                    .child(DEFINE_MESSAGE),
            )
            .child(
                div()
                    .debug_selector(|| "kb-define-input".into())
                    .mt(px(DEFINE_INPUT_MARGIN_TOP * s))
                    .w(px(DEFINE_CONTENT_WIDTH * s))
                    .h(px(DEFINE_INPUT_HEIGHT * s))
                    .px(px(6.0 * s))
                    .bg(input_bg)
                    .text_color(input_fg)
                    .text_size(px(FONT_SIZE * s))
                    .border_1()
                    .border_color(focus_border)
                    .rounded(px(2.0 * s))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(user_key),
            )
            .children(chips_row)
            .children(existing_line);

        div()
            .id("kb-define-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close_define(window, cx);
                    cx.stop_propagation();
                }),
            )
            .child(card)
            .into_any_element()
    }
}

impl Render for KeybindingsEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let rows: Vec<AnyElement> = self
            .filtered
            .iter()
            .enumerate()
            .filter_map(|(vi, m)| self.rows.get(m.index).map(|row| self.render_data_row(vi, row, m, cx)))
            .collect();
        let define_overlay = self.define.as_ref().map(|w| self.render_define_widget(w, cx));

        div()
            .id("keybindings-editor")
            .debug_selector(|| "keybindings-editor".into())
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .pt(px(EDITOR_PAD_TOP * s))
            .pl(px(EDITOR_PAD_LEFT * s))
            .bg(color(cx, "editor.background"))
            .text_color(color(cx, "foreground"))
            .flex()
            .flex_col()
            .capture_key_down(cx.listener(Self::on_capture_key_down))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .child(self.render_header(cx))
            .child(self.render_table_header(cx))
            .child(
                div()
                    .id("kb-table-body")
                    .debug_selector(|| "kb-table-body".into())
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .children(rows),
            )
            .children(define_overlay)
    }
}
