//! Rendering for the Settings editor, following Code-OSS `settingsEditor2.css` layout data.
use super::{
    ListRow, NARROW_TOTAL_WIDTH, SettingsEditor, SettingsEditorEvent, TOC_MIN_WIDTH, effective_value,
};
use crate::colors::{color, color_or, hsla, rgba_or};
use crate::controls::checkbox;
use crate::editor_view::EditorFont;
use crate::icons::icon;
use crate::markdown::{self, Block, Inline};
use crate::scale::ui_scale;
use crate::settings_editor::search::count_text;
use crate::settings_schema::{Control, SettingDef, def};
use gpui::{
    AnyElement, App, Context, FontWeight, Hsla, InteractiveElement, InteractiveText, IntoElement, MouseButton,
    MouseMoveEvent, ParentElement, Render, StatefulInteractiveElement, Styled, StyledText, TextRun, Window, canvas,
    div, font, prelude::*, px, relative, transparent_black,
};

// Code-OSS layout metrics (logical px, from settingsEditor2.css / settingsEditor2.js).
const EDITOR_MAX_WIDTH: f32 = 1400.0;
const HEADER_MARGIN_TOP: f32 = 11.0;
const HEADER_PAD_TOP: f32 = 3.0;
const HEADER_PAD_X: f32 = 24.0;
const COUNT_MARGIN_RIGHT: f32 = 3.0;
const COUNT_PAD_Y: f32 = 2.0;
const COUNT_PAD_X: f32 = 3.0;
const COUNT_RADIUS: f32 = 2.0;
const COUNT_FONT: f32 = 11.0;
const HEADER_CONTROLS_MARGIN_TOP: f32 = 10.0;
const TAB_FONT: f32 = 13.0;
// modern UI (on by default) restyles the target tabs as pills: tabs.css
const TAB_PAD_Y: f32 = 2.0;
const TAB_PAD_X: f32 = 8.0;
const TAB_RADIUS: f32 = 4.0;
// VS Code's row also holds the 25.6px-tall "Backup and Sync Settings" button
const CONTROLS_MIN_HEIGHT: f32 = 25.6;

const BODY_MARGIN_TOP: f32 = 14.0;
const TOC_PAD_LEFT: f32 = 24.0;
const TOC_ROW_HEIGHT: f32 = 22.0;
const TOC_INDENT: f32 = 12.0;

const LIST_PAD_X: f32 = 24.0;
const LIST_NARROW_PAD_LEFT: f32 = 33.0;
const LIST_LINE_HEIGHT_EM: f32 = 1.4;
const BODY_FONT: f32 = 13.0;

const GROUP_PAD: f32 = 10.0;
const GROUP_PAD_LEFT: f32 = 15.0;
const GROUP_FONT_L1: f32 = 26.0;
const GROUP_FONT_L2: f32 = 22.0;
const GROUP_FONT_L3: f32 = 18.0;

const ITEM_PAD_TOP: f32 = 12.0;
const ITEM_PAD_X: f32 = 14.0;
const ITEM_PAD_BOTTOM: f32 = 18.0;
const ITEM_BOOL_PAD_BOTTOM: f32 = 26.0;
const TITLE_PAD_BOTTOM: f32 = 2.0;
// the inline-block title sits in a strut line box; measured in VS Code: description starts 23px below the title
const TITLE_STRUT_EXTRA: f32 = 3.8;
const DESC_MARGIN_TOP: f32 = -1.0;
const VALUE_MARGIN_TOP: f32 = 9.0;

const NUMBER_MIN_WIDTH: f32 = 200.0;
const TEXT_WIDTH: f32 = 420.0;

const CODE_FONT: f32 = 11.0;
const CODE_PAD_Y: f32 = 1.0;
const CODE_PAD_X: f32 = 3.0;
const CODE_RADIUS: f32 = 4.0;

const MOD_BAR_LEFT: f32 = 5.0;
const MOD_BAR_TOP: f32 = 15.0;
const MOD_BAR_BOTTOM: f32 = 18.0;
const MOD_BAR_BOOL_BOTTOM: f32 = 23.0;
const MOD_BAR_WIDTH: f32 = 2.0;

const GEAR_SIZE: f32 = 22.0;
const GEAR_LEFT: f32 = -22.0;
const GEAR_TOP: f32 = 8.0;
const GEAR_ICON_SIZE: f32 = 16.0;

const NO_RESULTS_MARGIN_TOP: f32 = 20.0;
const NO_RESULTS_PAD_X: f32 = 24.0;

fn opt_color(cx: &App, key: &str) -> Hsla {
    rgba_or(cx, &[key]).map_or_else(transparent_black, hsla)
}

fn render_inline_nodes(
    inlines: &[Inline],
    base_bold: bool,
    row_idx: usize,
    cx: &mut Context<SettingsEditor>,
) -> AnyElement {
    let fg = color(cx, "foreground");
    let link_fg = color(cx, "textLink.foreground");
    let pre_fg = color(cx, "textPreformat.foreground");
    let pre_bg = opt_color(cx, "textPreformat.background");
    let ui_font = font("Segoe UI");
    let code_font = cx
        .try_global::<EditorFont>()
        .map(|f| f.font.clone())
        .unwrap_or_else(|| font("Consolas"));

    let mut text = String::new();
    let mut runs = Vec::with_capacity(inlines.len());
    let mut clickable_ranges = Vec::new();
    let mut targets: Vec<&'static str> = Vec::new();

    for span in inlines {
        if span.text.is_empty() {
            continue;
        }
        if span.code
            && span.text.starts_with('#')
            && span.text.ends_with('#')
            && span.text.len() > 2
        {
            let target_key = &span.text[1..span.text.len() - 1];
            if let Some(target_def) = def(target_key) {
                let label = format!("{}: {}", target_def.category, target_def.label);
                let start = text.len();
                text.push_str(&label);
                let end = text.len();
                clickable_ranges.push(start..end);
                targets.push(target_def.key.as_str());
                runs.push(TextRun {
                    len: label.len(),
                    font: ui_font.clone(),
                    color: link_fg,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            } else {
                let label = fallback_link_label(target_key);
                text.push_str(&label);
                runs.push(TextRun {
                    len: label.len(),
                    font: ui_font.clone(),
                    color: link_fg,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            }
            continue;
        }

        if span.code {
            text.push_str(&span.text);
            runs.push(TextRun {
                len: span.text.len(),
                font: code_font.clone(),
                color: pre_fg,
                background_color: (pre_bg.a > 0.0).then_some(pre_bg),
                underline: None,
                strikethrough: None,
            });
            continue;
        }

        let mut f = ui_font.clone();
        if base_bold || span.bold {
            f.weight = FontWeight::BOLD;
        }
        if span.italic {
            f.style = gpui::FontStyle::Italic;
        }
        let color = if span.link.is_some() { link_fg } else { fg };
        text.push_str(&span.text);
        runs.push(TextRun {
            len: span.text.len(),
            font: f,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }

    let styled = StyledText::new(text).with_runs(runs);
    if clickable_ranges.is_empty() {
        div().w_full().min_w_0().child(styled).into_any_element()
    } else {
        let entity = cx.entity().downgrade();
        div()
            .w_full()
            .min_w_0()
            .child(
                InteractiveText::new(("setting-md", row_idx), styled).on_click(
                    clickable_ranges,
                    move |range_ix, _, cx| {
                        if let Some(&target) = targets.get(range_ix) {
                            let _ = entity.update(cx, |this, cx| this.reveal_setting(target, cx));
                        }
                    },
                ),
            )
            .into_any_element()
    }
}

fn render_markdown_blocks(blocks: &[Block], row_idx: usize, cx: &mut Context<SettingsEditor>) -> AnyElement {
    let s = ui_scale(cx);
    let children: Vec<AnyElement> = blocks
        .iter()
        .enumerate()
        .map(|(bi, block)| match block {
            Block::Paragraph(inlines) => render_inline_nodes(inlines, false, row_idx * 16 + bi, cx),
            Block::Heading(_, inlines) => render_inline_nodes(inlines, true, row_idx * 16 + bi, cx),
            Block::List { ordered, start, items } => {
                let rows: Vec<AnyElement> = items
                    .iter()
                    .enumerate()
                    .map(|(ii, item)| {
                        let marker = if *ordered {
                            format!("{}. ", start + ii as u64)
                        } else {
                            "\u{2022} ".to_string()
                        };
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_start()
                            .child(div().flex_shrink_0().child(marker))
                            .child(div().flex_1().min_w_0().child(render_markdown_blocks(item, row_idx * 16 + ii, cx)))
                            .into_any_element()
                    })
                    .collect();
                div().w_full().flex().flex_col().pl(px(16.0 * s)).gap(px(2.0 * s)).children(rows).into_any_element()
            }
            Block::Quote(inner) => div()
                .w_full()
                .pl(px(8.0 * s))
                .border_l_2()
                .border_color(color(cx, "settings.headerBorder"))
                .child(render_markdown_blocks(inner, row_idx * 16 + bi, cx))
                .into_any_element(),
            Block::Code { code, .. } => div()
                .w_full()
                .text_size(px(CODE_FONT * s))
                .py(px(CODE_PAD_Y * s))
                .px(px(CODE_PAD_X * s))
                .rounded(px(CODE_RADIUS * s))
                .bg(opt_color(cx, "textPreformat.background"))
                .text_color(color(cx, "textPreformat.foreground"))
                .child(code.clone())
                .into_any_element(),
            Block::Rule => div().w_full().h(px(1.0)).bg(color(cx, "settings.headerBorder")).into_any_element(),
            // Only a readme has these.
            Block::Images(_) | Block::Table(_) => div().into_any_element(),
        })
        .collect();

    div().w_full().min_w_0().flex().flex_col().gap(px(4.0 * s)).children(children).into_any_element()
}

impl SettingsEditor {
    fn render_description(&self, sdef: &SettingDef, row_idx: usize, cx: &mut Context<Self>) -> AnyElement {
        if sdef.markdown {
            let blocks = markdown::parse(&sdef.description);
            render_markdown_blocks(&blocks, row_idx, cx)
        } else {
            div().w_full().min_w_0().child(sdef.description.clone()).into_any_element()
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let desc_fg = color(cx, "descriptionForeground");
        let count_badge = self.is_searching().then(|| {
            let label = count_text(self.search_results.len());
            div()
                .debug_selector(|| "settings-search-count".into())
                .absolute()
                .right(px(COUNT_MARGIN_RIGHT * s))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .child(
                    div()
                        .py(px(COUNT_PAD_Y * s))
                        .px(px(COUNT_PAD_X * s))
                        .rounded(px(COUNT_RADIUS * s))
                        .text_size(px(COUNT_FONT * s))
                        .text_color(desc_fg)
                        .child(label),
                )
        });

        let search_row = div()
            .relative()
            .w_full()
            .child(self.query.clone())
            .children(count_badge);

        // Single "User" tab (workspace settings are not supported yet).
        let user_tab = div()
            .id("settings-tab-user")
            .debug_selector(|| "settings-tab-user".into())
            .text_size(px(TAB_FONT * s))
            .font_weight(FontWeight::SEMIBOLD)
            .py(px(TAB_PAD_Y * s))
            .px(px(TAB_PAD_X * s))
            .rounded(px(TAB_RADIUS * s))
            .bg(color(cx, "modernTab.activeBackground"))
            .text_color(color(cx, "modernTab.activeForeground"))
            .cursor_pointer()
            .child("User");

        let controls_row = div()
            .w_full()
            .mt(px(HEADER_CONTROLS_MARGIN_TOP * s))
            .min_h(px(CONTROLS_MIN_HEIGHT * s))
            .flex()
            .items_center()
            .child(user_tab);

        div()
            .w_full()
            .flex_none()
            .mt(px(HEADER_MARGIN_TOP * s))
            .pt(px(HEADER_PAD_TOP * s))
            .px(px(HEADER_PAD_X * s))
            .flex()
            .flex_col()
            .child(search_row)
            .child(controls_row)
    }

    fn render_toc(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let fg = color(cx, "foreground");
        let hover_bg = opt_color(cx, "list.hoverBackground");
        let active_fg = color(cx, "settings.headerForeground");

        let items: Vec<AnyElement> = self
            .toc_entries
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let selected = self.selected_toc == entry.id;
                let indent = f32::from(entry.level.saturating_sub(1)) * TOC_INDENT * s;
                let id_str = entry.id.clone();
                let sel_tag = format!("settings-toc-{}", entry.id);
                div()
                    .id(("settings-toc", i))
                    .debug_selector(move || sel_tag.clone())
                    .w_full()
                    .h(px(TOC_ROW_HEIGHT * s))
                    .pl(px(indent))
                    .pr(px(8.0 * s))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .hover(move |st| st.bg(hover_bg))
                    .when(selected, |d| d.font_weight(FontWeight::BOLD).text_color(active_fg).opacity(1.0))
                    .when(!selected, |d| d.text_color(fg).opacity(0.9))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_toc(&id_str, cx);
                    }))
                    .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(entry.label.clone()))
                    .into_any_element()
            })
            .collect();

        div()
            .id("settings-toc")
            .debug_selector(|| "settings-toc".into())
            .w(px(self.toc_width * s))
            .flex_none()
            .h_full()
            .pl(px(TOC_PAD_LEFT * s))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .children(items)
    }

    fn render_group_title(&self, label: &str, level: u8, cx: &App) -> AnyElement {
        let s = ui_scale(cx);
        let font_size = match level {
            1 => GROUP_FONT_L1,
            2 => GROUP_FONT_L2,
            _ => GROUP_FONT_L3,
        };
        div()
            .w_full()
            .py(px(GROUP_PAD * s))
            .pl(px(GROUP_PAD_LEFT * s))
            .pr(px(GROUP_PAD * s))
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(font_size * s))
            .text_color(color(cx, "settings.headerForeground"))
            .child(label.to_string())
            .into_any_element()
    }

    fn render_setting_item(&self, row_idx: usize, key: &str, commonly_used: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(sdef) = self.setting_def(key) else {
            return div().into_any_element();
        };
        let key_owned = key.to_owned();
        let s = ui_scale(cx);
        let is_bool = matches!(sdef.control, Control::Bool);
        let has_policy = self.has_policy(key);
        let is_modified = self.user.contains_key(key);
        let is_hovered = self.hovered_row == Some(row_idx);
        let is_focused = self.focused_row == Some(row_idx);
        let show_gear = is_hovered || is_focused;

        let fg = color(cx, "foreground");
        let header_fg = color(cx, "settings.headerForeground");
        let hover_bg = opt_color(cx, "settings.rowHoverBackground");
        let focused_bg = opt_color(cx, "settings.focusedRowBackground");
        let focused_border = opt_color(cx, "settings.focusedRowBorder");
        let mod_color = color(cx, "settings.modifiedItemIndicator");
        let link_fg = color(cx, "textLink.foreground");
        let link_active = color(cx, "textLink.activeForeground");
        let toolbar_hover = opt_color(cx, "toolbar.hoverBackground");

        let desc_fg = color(cx, "descriptionForeground");
        let policy_sel = if commonly_used {
            format!("setting-policy-cu-{key}")
        } else {
            format!("setting-policy-{key}")
        };
        let policy_indicator = has_policy.then(|| {
            div()
                .id(("setting-policy", row_idx))
                .debug_selector(move || policy_sel.clone())
                .ml(px(8.0 * s))
                .flex()
                .items_center()
                .gap(px(4.0 * s))
                .text_size(px(12.0 * s))
                .font_weight(FontWeight::NORMAL)
                .text_color(desc_fg)
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.search("@hasPolicy", cx);
                }))
                .child(icon("briefcase", 14.0 * s, desc_fg))
                .child(crate::policy::MANAGED_BY_ORG_LABEL)
        });

        let title_row = div()
            .w_full()
            .pb(px((TITLE_PAD_BOTTOM + TITLE_STRUT_EXTRA) * s))
            .flex()
            .items_baseline()
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().text_color(fg).opacity(0.9).child(format!("{}: ", sdef.category)))
            .child(div().text_color(header_fg).child(sdef.label.clone()))
            .children(policy_indicator);

        let desc = self.render_description(sdef, row_idx, cx);
        let desc_sel = if commonly_used { format!("setting-desc-cu-{key}") } else { format!("setting-desc-{key}") };
        let validation_err = self.validation_errors.get(key).cloned();
        let err_bg = color(cx, "inputValidation.errorBackground");
        let err_border = color(cx, "inputValidation.errorBorder");
        let err_fg = color_or(cx, &["inputValidation.errorForeground", "foreground"]);
        // under the control at its width, over the rows below but clipped to the list
        // (Code-OSS: absolute, z-index 1 inside the tree's scroll container)
        let render_error = |msg: String| {
            let err_sel = format!("setting-error-{key_owned}");
            canvas(
                move |bounds, window, cx| {
                    let err_sel = err_sel.clone();
                    let mut el = div()
                        .debug_selector(move || err_sel.clone())
                        .w(bounds.size.width)
                        .p(px(5.0 * s))
                        .bg(err_bg)
                        .border_1()
                        .border_color(err_border)
                        .text_color(err_fg)
                        .child(msg)
                        .into_any_element();
                    el.layout_as_root(
                        gpui::size(gpui::AvailableSpace::Definite(bounds.size.width), gpui::AvailableSpace::MinContent),
                        window,
                        cx,
                    );
                    let origin = bounds.origin - gpui::point(px(0.0), px(s));
                    let mask = window.content_mask();
                    window.defer_draw(el, origin, 1, Some(mask));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top(relative(1.0))
            .left_0()
            .w_full()
            .h(px(0.0))
        };

        let body: AnyElement = match &sdef.control {
            Control::Bool => {
                let checked = effective_value(sdef, &self.user, &self.policy).as_bool().unwrap_or(false);
                let bool_sel = if commonly_used { format!("setting-bool-cu-{key}") } else { format!("setting-bool-{key}") };
                let toggle_key = key_owned.clone();
                let cb = checkbox(("setting-bool", row_idx), checked, cx)
                    .debug_selector(move || bool_sel.clone())
                    .when(has_policy, |d| d.opacity(0.5))
                    .when(!has_policy, |d| {
                        d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_bool(&toggle_key, cx);
                            }))
                    });
                div()
                    .w_full()
                    .min_w_0()
                    .mt(px(DESC_MARGIN_TOP * s))
                    .flex()
                    .items_start()
                    .child(cb)
                    .child(
                        div()
                            .debug_selector(move || desc_sel.clone())
                            .flex_1()
                            .min_w_0()
                            .text_color(fg)
                            .opacity(if has_policy { 0.5 } else { 0.9 })
                            .child(desc),
                    )
                    .into_any_element()
            }
            Control::Number { .. } => {
                let control = self.text_inputs.get(&(commonly_used, key_owned.clone())).cloned();
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .debug_selector(move || desc_sel.clone())
                            .w_full()
                            .min_w_0()
                            .mt(px(DESC_MARGIN_TOP * s))
                            .text_color(fg)
                            .opacity(0.9)
                            .child(desc),
                    )
                    .child(
                        div()
                            .mt(px(VALUE_MARGIN_TOP * s))
                            .relative()
                            .w(px(NUMBER_MIN_WIDTH * s))
                            .min_w(px(NUMBER_MIN_WIDTH * s))
                            .when(has_policy, |d| d.opacity(0.6))
                            .children(control)
                            .children(validation_err.map(render_error)),
                    )
                    .into_any_element()
            }
            Control::Text => {
                let control = self.text_inputs.get(&(commonly_used, key_owned.clone())).cloned();
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .debug_selector(move || desc_sel.clone())
                            .w_full()
                            .min_w_0()
                            .mt(px(DESC_MARGIN_TOP * s))
                            .text_color(fg)
                            .opacity(0.9)
                            .child(desc),
                    )
                    .child(
                        div()
                            .relative()
                            .mt(px(VALUE_MARGIN_TOP * s))
                            .w(px(TEXT_WIDTH * s))
                            .when(has_policy, |d| d.opacity(0.6))
                            .children(control)
                            .children(validation_err.map(render_error)),
                    )
                    .into_any_element()
            }
            Control::Enum { .. } | Control::ColorTheme | Control::IconTheme | Control::DefaultProfile => {
                let control = self.select_boxes.get(&(commonly_used, key_owned.clone())).cloned();
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .debug_selector(move || desc_sel.clone())
                            .w_full()
                            .min_w_0()
                            .mt(px(DESC_MARGIN_TOP * s))
                            .text_color(fg)
                            .opacity(0.9)
                            .child(desc),
                    )
                    .child(div().mt(px(VALUE_MARGIN_TOP * s)).children(control))
                    .into_any_element()
            }
            Control::Complex => {
                let edit_sel = if commonly_used {
                    format!("setting-edit-json-cu-{key}")
                } else {
                    format!("setting-edit-json-{key}")
                };
                let edit_key = key_owned.clone();
                let edit_link = (!has_policy).then(|| {
                    div()
                        .id(("setting-edit-json", row_idx))
                        .debug_selector(move || edit_sel.clone())
                        .mt(px(VALUE_MARGIN_TOP * s))
                        .text_color(link_fg)
                        .opacity(0.9)
                        .cursor_pointer()
                        .hover(move |st| st.text_color(link_active).underline())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(SettingsEditorEvent::EditInSettingsJson { key: edit_key.clone() });
                        }))
                        .child("Edit in settings.json")
                });
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .debug_selector(move || desc_sel.clone())
                            .w_full()
                            .min_w_0()
                            .mt(px(DESC_MARGIN_TOP * s))
                            .text_color(fg)
                            .opacity(0.9)
                            .child(desc),
                    )
                    .children(edit_link)
                    .into_any_element()
            }
        };

        let mod_bar = is_modified.then(|| {
            let bottom = if is_bool { MOD_BAR_BOOL_BOTTOM } else { MOD_BAR_BOTTOM };
            let mod_sel = format!("setting-modified-{key_owned}");
            div()
                .debug_selector(move || mod_sel.clone())
                .absolute()
                .left(px(MOD_BAR_LEFT * s))
                .top(px(MOD_BAR_TOP * s))
                .bottom(px(bottom * s))
                .w(px(MOD_BAR_WIDTH * s))
                .bg(mod_color)
        });

        let gear_sel = if commonly_used { format!("setting-gear-cu-{key}") } else { format!("setting-gear-{key}") };
        let gear_key = key_owned.clone();
        let gear = div()
            .id(("setting-gear", row_idx))
            .debug_selector(move || gear_sel.clone())
            .absolute()
            .left(px(GEAR_LEFT * s))
            .top(px(GEAR_TOP * s))
            .w(px(GEAR_SIZE * s))
            .h(px(GEAR_SIZE * s))
            .rounded(px(3.0 * s))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .opacity(if show_gear { 1.0 } else { 0.0 })
            .hover(move |st| st.bg(toolbar_hover))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |_, ev: &gpui::ClickEvent, _, cx| {
                cx.emit(SettingsEditorEvent::OpenGearMenu { key: gear_key.clone(), at: ev.position() });
            }))
            .child(icon("gear", GEAR_ICON_SIZE * s, fg));

        let pad_bottom = if is_bool { ITEM_BOOL_PAD_BOTTOM } else { ITEM_PAD_BOTTOM };
        let row_bg = if is_focused {
            focused_bg
        } else if is_hovered {
            hover_bg
        } else {
            transparent_black()
        };

        let row_sel = if commonly_used { format!("setting-row-cu-{key}") } else { format!("setting-row-{key}") };
        div()
            .id(("setting-row", row_idx))
            .debug_selector(move || row_sel.clone())
            .relative()
            .w_full()
            .min_w_0()
            .pt(px(ITEM_PAD_TOP * s))
            .px(px(ITEM_PAD_X * s))
            .pb(px(pad_bottom * s))
            .bg(row_bg)
            .border_1()
            .border_color(if is_focused { focused_border } else { transparent_black() })
            .flex()
            .flex_col()
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                let next = if *over {
                    Some(row_idx)
                } else if this.hovered_row == Some(row_idx) {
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
                cx.listener(move |this, _, _, cx| {
                    if this.focused_row != Some(row_idx) {
                        this.focused_row = Some(row_idx);
                        cx.notify();
                    }
                }),
            )
            .children(mod_bar)
            .child(gear)
            .child(title_row)
            .child(body)
            .into_any_element()
    }

    fn render_list(&self, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let pad_left = if narrow { LIST_NARROW_PAD_LEFT } else { LIST_PAD_X };
        let body_size = BODY_FONT * s;
        let line_h = body_size * LIST_LINE_HEIGHT_EM;

        let children: Vec<AnyElement> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| match row {
                ListRow::GroupTitle { label, level, .. } => self.render_group_title(label, *level, cx),
                ListRow::Setting { key, commonly_used } => self.render_setting_item(i, key, *commonly_used, cx),
            })
            .collect();

        div()
            .id("settings-list")
            .debug_selector(|| "settings-list".into())
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .pl(px(pad_left * s))
            .pr(px(LIST_PAD_X * s))
            .text_size(px(body_size))
            .line_height(px(line_h))
            .flex()
            .flex_col()
            .children(children)
    }
}

impl Render for SettingsEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_focused_input(window, cx);
        let s = ui_scale(cx);
        let fg = color(cx, "foreground");
        let sash_border = color(cx, "settings.sashBorder");
        let sash_hover = color(cx, "sash.hoverBorder");

        let bounds = self.editor_bounds.get();
        let raw_w = f32::from(bounds.size.width);
        let eff_w = if raw_w > 0.0 { raw_w } else { f32::from(window.viewport_size().width) };
        let logical_w = eff_w / s.max(0.01);
        let narrow = logical_w > 0.0 && logical_w < NARROW_TOTAL_WIDTH;        let no_results = self.is_searching() && self.search_results.is_empty();

        let bounds_cell = self.editor_bounds.clone();
        let this = cx.entity().downgrade();

        let body: AnyElement = if no_results {
            div()
                .debug_selector(|| "settings-no-results".into())
                .w_full()
                .mt(px(NO_RESULTS_MARGIN_TOP * s))
                .px(px(NO_RESULTS_PAD_X * s))
                .text_color(fg)
                .child("No Settings Found")
                .into_any_element()
        } else {
            let show_toc = !narrow;
            let sash = show_toc.then(|| {
                div()
                    .id("settings-toc-sash")
                    .w(px(4.0 * s))
                    .flex_none()
                    .h_full()
                    .cursor_col_resize()
                    .flex()
                    .justify_center()
                    .hover(move |st| st.bg(sash_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.resizing_toc = true;
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(div().w(px(1.0)).h_full().bg(sash_border))
            });

            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .mt(px(BODY_MARGIN_TOP * s))
                .flex()
                .flex_row()
                .children(show_toc.then(|| self.render_toc(cx)))
                .children(sash)
                .child(self.render_list(narrow, cx))
                .into_any_element()
        };

        div()
            .id("settings-editor")
            .debug_selector(|| "settings-editor".into())
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(color(cx, "editor.background"))
            .text_color(fg)
            .flex()
            .justify_center()
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if !this.resizing_toc {
                    return;
                }
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.resizing_toc = false;
                    return;
                }
                let s = ui_scale(cx).max(0.01);
                let b = this.editor_bounds.get();
                let max_w = ((f32::from(b.size.width) / s) - 300.0).max(TOC_MIN_WIDTH);
                let next = ((f32::from(ev.position.x - b.origin.x)) / s).clamp(TOC_MIN_WIDTH, max_w);
                if (this.toc_width - next).abs() > 0.5 {
                    this.toc_width = next;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.resizing_toc {
                        this.resizing_toc = false;
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .max_w(px(EDITOR_MAX_WIDTH * s))
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_header(cx))
                    .child(body)
                    .child(
                        canvas(
                            move |bounds, _, cx| {
                                // the TOC decision reads last frame's width: re-render once it changes
                                if bounds_cell.replace(bounds).size.width != bounds.size.width {
                                    let this = this.clone();
                                    cx.defer(move |cx| {
                                        this.update(cx, |_, cx| cx.notify()).ok();
                                    });
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    ),
            )
    }
}

/// "Category: Label" for a setting link whose target isn't in our schema, e.g. `files.autoSave` -> "Files: Auto Save".
fn fallback_link_label(key: &str) -> String {
    let title = |part: &str| -> String {
        crate::settings_editor::search::key_to_label(part)
            .split(' ')
            .map(|w| {
                let mut c = w.chars();
                c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
            })
            .collect::<Vec<String>>()
            .join(" ")
    };
    match key.rsplit_once('.') {
        Some((cat, last)) => format!("{}: {}", cat.split('.').map(title).collect::<Vec<_>>().join(" › "), title(last)),
        None => title(key),
    }
}

#[cfg(test)]
mod link_label_tests {
    #[test]
    fn fallback_link_label() {
        assert_eq!(super::fallback_link_label("files.autoSave"), "Files: Auto Save");
        assert_eq!(super::fallback_link_label("window.autoDetectColorScheme"), "Window: Auto Detect Color Scheme");
        assert_eq!(super::fallback_link_label("editor.find.loop"), "Editor › Find: Loop");
    }
}
