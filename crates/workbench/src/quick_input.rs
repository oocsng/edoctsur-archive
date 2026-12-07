//! Quick input overlay (`QuickInput`) serving the command palette (`>`), Quick Open (``) and Go to Line (`:`).
use crate::app::Workbench;
use crate::colors::{color, color_or};
use crate::commands::{COMMANDS, palette_label};
use crate::icons::icon;
use crate::keymap::{KEYMAP, key_label};
use crate::layout::{LIST_ROW_HEIGHT, TITLE_BAR_HEIGHT};
use crate::scale::ui_scale;
use crate::text_input::{TextInput, TextInputEvent};
use edoctsur_editor::{col_to_byte, filters::matches_words_or_substring};
use edoctsur_text::{Position, Range};
use gpui::{
    AnyElement, App, BoxShadow, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, SharedString, Size, StatefulInteractiveElement, Styled, StyledText, Subscription, TextRun, Window, div, font,
    point, prelude::*, px,
};
use std::path::PathBuf;

// source: .cache/code-oss/src/vs/platform/quickinput/browser/quickInputController.ts & media/quickInput.css
const MAX_WIDTH: f32 = 600.0;
const WIDTH_RATIO: f32 = 0.62;
const LIST_HEIGHT_RATIO: f32 = 0.4;
const HEADER_PAD_TOP: f32 = 6.0;
const HEADER_PAD_X: f32 = 6.0;
const HEADER_PAD_BOTTOM: f32 = 4.0;
const LIST_PAD_X: f32 = 6.0;
const LIST_PAD_BOTTOM: f32 = 7.0;
const ROW_PAD_X: f32 = 6.0;
const ROW_RADIUS: f32 = 3.0;
// source: Modern UI --vscode-cornerRadius-xLarge (12px) and --vscode-shadow-xl (0 0 20px)
const CORNER_RADIUS: f32 = 12.0;
const SHADOW_BLUR: f32 = 20.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuickAction {
    Run(&'static str),
    Open(PathBuf, Option<Position>),
    GotoLine(u32, Option<u32>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickItem {
    pub label: String,
    pub label_hits: Vec<(u32, u32)>,
    pub description: Option<String>,
    pub description_hits: Vec<(u32, u32)>,
    pub keybinding: Option<String>,
    pub icon: Option<SharedString>,
    pub action: QuickAction,
    pub separator: Option<SharedString>,
}

pub trait QuickProvider {
    fn items(&mut self, filter: &str, cx: &mut App) -> Vec<QuickItem>;
}

/// Session-only history of recently executed commands, most recent first.
pub struct CommandHistory {
    recent: Vec<&'static str>,
    limit: usize,
}

impl CommandHistory {
    pub fn new(limit: usize) -> Self {
        Self { recent: Vec::new(), limit }
    }

    pub fn record(&mut self, id: &'static str) {
        if self.limit == 0 {
            return;
        }
        self.recent.retain(|&x| x != id);
        self.recent.insert(0, id);
        self.recent.truncate(self.limit);
    }

    pub fn recent(&self) -> &[&'static str] {
        &self.recent
    }
}

struct CommandsProvider {
    recent: Vec<&'static str>,
}

impl QuickProvider for CommandsProvider {
    fn items(&mut self, filter: &str, _cx: &mut App) -> Vec<QuickItem> {
        let query = filter.trim_start();
        let mut recent_items: Vec<(usize, QuickItem)> = Vec::new();
        let mut other_items: Vec<QuickItem> = Vec::new();

        for cmd in COMMANDS {
            let label = palette_label(cmd);
            let label_hits = if query.is_empty() {
                Vec::new()
            } else {
                let Some(hits) = matches_words_or_substring(query, &label) else { continue };
                hits
            };
            let keybinding = KEYMAP.iter().find(|(_, id)| *id == cmd.id).map(|(k, _)| key_label(k));
            let item = QuickItem {
                label,
                label_hits,
                description: None,
                description_hits: Vec::new(),
                keybinding,
                icon: None,
                action: QuickAction::Run(cmd.id),
                separator: None,
            };
            if let Some(pos) = self.recent.iter().position(|&id| id == cmd.id) {
                recent_items.push((pos, item));
            } else {
                other_items.push(item);
            }
        }

        recent_items.sort_by_key(|(pos, _)| *pos);
        other_items.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()).then_with(|| a.label.cmp(&b.label)));

        let mut out = Vec::with_capacity(recent_items.len() + other_items.len());
        let has_recent = !recent_items.is_empty();
        for (i, (_, mut item)) in recent_items.into_iter().enumerate() {
            if i == 0 {
                item.separator = Some("recently used".into());
            }
            out.push(item);
        }
        for (i, mut item) in other_items.into_iter().enumerate() {
            if i == 0 && has_recent {
                item.separator = Some("other commands".into());
            }
            out.push(item);
        }
        out
    }
}

struct EmptyProvider;

impl QuickProvider for EmptyProvider {
    fn items(&mut self, _filter: &str, _cx: &mut App) -> Vec<QuickItem> {
        Vec::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuickMode {
    Commands,
    Files,
    GotoLine,
}

impl QuickMode {
    fn parse(raw: &str) -> (Self, &str) {
        if let Some(rest) = raw.strip_prefix('>') {
            (Self::Commands, rest)
        } else if let Some(rest) = raw.strip_prefix(':') {
            (Self::GotoLine, rest)
        } else {
            (Self::Files, raw)
        }
    }

    fn placeholder(self) -> &'static str {
        // source: .cache/code-oss/src/vs/workbench/contrib/quickaccess/browser/quickAccess.contribution.ts
        match self {
            Self::Commands => "Type the name of a command to run.",
            Self::Files => "Search files by name (append : to go to line or @ to go to symbol)",
            Self::GotoLine => "Type a line number to go to.",
        }
    }
}

pub(crate) struct QuickInput {
    pub(crate) input: Entity<TextInput>,
    pub(crate) items: Vec<QuickItem>,
    pub(crate) focus: usize,
    scroll: usize,
    visible_rows: usize,
    prev_focus: Option<FocusHandle>,
    _sub: Subscription,
}

/// Converts UTF-16 `(start, end)` hit ranges on `text` into gpui `TextRun`s.
fn highlighted_runs(text: &str, hits: &[(u32, u32)], normal_fg: Hsla, hi_fg: Hsla) -> Vec<TextRun> {
    let mut base_font = font("Segoe UI");
    base_font.weight = FontWeight::NORMAL;
    let mut bold_font = base_font.clone();
    bold_font.weight = FontWeight::BOLD;

    let make = |len: usize, hi: bool| TextRun {
        len,
        font: if hi { bold_font.clone() } else { base_font.clone() },
        color: if hi { hi_fg } else { normal_fg },
        background_color: None,
        underline: None,
        strikethrough: None,
    };

    if hits.is_empty() {
        return if text.is_empty() { Vec::new() } else { vec![make(text.len(), false)] };
    }

    let mut runs = Vec::new();
    let mut cursor = 0usize;
    for &(s, e) in hits {
        let start = col_to_byte(text, s).max(cursor).min(text.len());
        let end = col_to_byte(text, e).max(start).min(text.len());
        if start > cursor {
            runs.push(make(start - cursor, false));
        }
        if end > start {
            runs.push(make(end - start, true));
        }
        cursor = end;
    }
    if cursor < text.len() {
        runs.push(make(text.len() - cursor, false));
    }
    runs
}

/// Renders a Windows keybinding string like `"Ctrl+Shift+P"` or `"Ctrl+K Ctrl+O"` as keycap chips.
fn render_keybinding_chips(label: &str, focused: bool, s: f32, cx: &App) -> AnyElement {
    let chip_bg = if focused { gpui::transparent_black() } else { color(cx, "keybindingLabel.background") };
    let chip_fg = if focused { color(cx, "quickInputList.focusForeground") } else { color(cx, "keybindingLabel.foreground") };
    let chip_border = color(cx, "keybindingLabel.border");
    let chip_bottom = color(cx, "keybindingLabel.bottomBorder");

    let mut row = div().flex().items_center().gap(px(3.0 * s)).mr(px(8.0 * s)).flex_none();
    for (ci, chord) in label.split(' ').enumerate() {
        if ci > 0 {
            row = row.child(div().w(px(4.0 * s)));
        }
        for (ki, key) in chord.split('+').enumerate() {
            if ki > 0 {
                row = row.child(div().text_size(px(11.0 * s)).text_color(chip_fg).child("+"));
            }
            row = row.child(
                div()
                    .px(px(4.0 * s))
                    .py(px(1.0 * s))
                    .rounded(px(3.0 * s))
                    .bg(chip_bg)
                    .text_color(chip_fg)
                    .text_size(px(11.0 * s))
                    .border_1()
                    .border_color(chip_border)
                    .border_b_2()
                    .border_color(chip_bottom)
                    .child(key.to_string()),
            );
        }
    }
    row.into_any_element()
}

impl QuickInput {
    fn move_focus(&mut self, to: usize) {
        if self.items.is_empty() {
            self.focus = 0;
            self.scroll = 0;
            return;
        }
        let max_rows = self.visible_rows.max(1);
        self.focus = to.min(self.items.len() - 1);
        if self.focus < self.scroll {
            self.scroll = self.focus;
        } else if self.focus >= self.scroll + max_rows {
            self.scroll = self.focus + 1 - max_rows;
        }
    }
}

impl Workbench {
    /// Opens the Quick Input overlay with `prefix` (`">"` commands, `":"` go to line, `""` files).
    pub fn open_quick(&mut self, prefix: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_menu = None;
        let (mode, _) = QuickMode::parse(prefix);
        if let Some(q) = &mut self.quick {
            let input = q.input.clone();
            input.update(cx, |i, cx| {
                i.set_placeholder(mode.placeholder(), cx);
                i.set_text_at_end(prefix, cx);
            });
            window.focus(&input.focus_handle(cx), cx);
            self.quick_refresh(cx);
            return;
        }
        let prev_focus = window.focused(cx);
        let input = cx.new(|cx| {
            let mut ti = TextInput::new(mode.placeholder(), cx);
            ti.set_text_at_end(prefix, cx);
            ti
        });
        let sub = cx.subscribe(&input, |wb, _, _: &TextInputEvent, cx| wb.quick_refresh(cx));
        window.focus(&input.focus_handle(cx), cx);
        self.quick = Some(QuickInput {
            input,
            items: Vec::new(),
            focus: 0,
            scroll: 0,
            visible_rows: 16,
            prev_focus,
            _sub: sub,
        });
        self.quick_refresh(cx);
    }

    #[cfg(test)]
    pub(crate) fn quick_items(&self) -> &[QuickItem] {
        self.quick.as_ref().map_or(&[], |q| q.items.as_slice())
    }

    #[cfg(test)]
    pub(crate) fn quick_focus(&self) -> Option<usize> {
        self.quick.as_ref().map(|q| q.focus)
    }

    fn quick_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(q) = &self.quick else { return };
        let raw = q.input.read(cx).text();
        let (mode, filter) = QuickMode::parse(&raw);
        let placeholder = mode.placeholder();
        q.input.update(cx, |i, cx| i.set_placeholder(placeholder, cx));
        let items = match mode {
            QuickMode::Commands => {
                let mut provider = CommandsProvider { recent: self.command_history.recent().to_vec() };
                provider.items(filter, cx)
            }
            QuickMode::Files | QuickMode::GotoLine => EmptyProvider.items(filter, cx),
        };
        if let Some(q) = &mut self.quick {
            q.items = items;
            q.focus = 0;
            q.scroll = 0;
        }
        cx.notify();
    }

    fn quick_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(q) = self.quick.take()
            && let Some(prev) = q.prev_focus
        {
            window.focus(&prev, cx);
        }
        cx.notify();
    }

    fn quick_accept(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(q) = self.quick.take() else { return };
        let action = q.items.get(index).map(|i| i.action.clone());
        if let Some(prev) = q.prev_focus {
            window.focus(&prev, cx);
        }
        if let Some(action) = action {
            match action {
                QuickAction::Run(id) => {
                    self.command_history.record(id);
                    if !self.run_command(id, window, cx)
                        && let Some(view) = self.area.active_view().cloned()
                    {
                        window.focus(&view.focus_handle(cx), cx);
                        view.update(cx, |v, cx| v.run_command(id, window, cx));
                    }
                }
                QuickAction::Open(path, pos) => {
                    if let Some(pos) = pos {
                        self.open_at(path, Range { start: pos, end: pos }, window, cx);
                    } else {
                        self.open_path(path, false, window, cx);
                    }
                }
                QuickAction::GotoLine(line, col) => {
                    if let Some(view) = self.area.active_view().cloned() {
                        let pos = Position { line: line.saturating_sub(1), column: col.unwrap_or(1).saturating_sub(1) };
                        view.update(cx, |v, cx| v.select_range(Range { start: pos, end: pos }, cx));
                    }
                }
            }
        }
        cx.notify();
    }

    fn quick_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(q) = &mut self.quick else { return };
        match ev.keystroke.key.as_str() {
            "escape" => {
                self.quick_close(window, cx);
                cx.stop_propagation();
            }
            "enter" => {
                let idx = q.focus;
                self.quick_accept(idx, window, cx);
                cx.stop_propagation();
            }
            "down" => {
                if !q.items.is_empty() {
                    let next = (q.focus + 1) % q.items.len();
                    q.move_focus(next);
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "up" => {
                if !q.items.is_empty() {
                    let prev = if q.focus == 0 { q.items.len() - 1 } else { q.focus - 1 };
                    q.move_focus(prev);
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "pagedown" => {
                if !q.items.is_empty() {
                    let step = q.visible_rows.max(1);
                    let next = (q.focus + step).min(q.items.len() - 1);
                    q.move_focus(next);
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "pageup" => {
                if !q.items.is_empty() {
                    let step = q.visible_rows.max(1);
                    let prev = q.focus.saturating_sub(step);
                    q.move_focus(prev);
                    cx.notify();
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    pub(crate) fn render_quick_input(&mut self, view: Size<Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = ui_scale(cx);
        let win_w = f32::from(view.width);
        let win_h = f32::from(view.height);
        let row_h = LIST_ROW_HEIGHT * s;
        let max_rows = ((win_h * LIST_HEIGHT_RATIO) / row_h).floor().max(1.0) as usize;

        let q = self.quick.as_mut()?;
        q.visible_rows = max_rows;
        if !q.items.is_empty() {
            q.move_focus(q.focus);
        }

        let width = (win_w * WIDTH_RATIO).min(MAX_WIDTH * s);
        let left = ((win_w - width) / 2.0).max(0.0);
        let top = TITLE_BAR_HEIGHT * s;

        let bg = color(cx, "quickInput.background");
        let fg = color(cx, "quickInput.foreground");
        let border = color(cx, "widget.border");
        let focus_bg = color(cx, "quickInputList.focusBackground");
        let focus_fg = color(cx, "quickInputList.focusForeground");
        let focus_icon_fg = color(cx, "quickInputList.focusIconForeground");
        let hover_bg = color(cx, "list.hoverBackground");
        let hi_fg = color(cx, "list.highlightForeground");
        let focus_hi_fg = color_or(cx, &["quickInputList.focusHighlightForeground", "list.focusHighlightForeground", "list.highlightForeground"]);
        let group_fg = color(cx, "pickerGroup.foreground");
        let group_border = color(cx, "pickerGroup.border");
        let shadow_color = color(cx, "widget.shadow");

        let rows_count = q.items.len().min(max_rows);
        let end = (q.scroll + rows_count).min(q.items.len());
        let rows: Vec<AnyElement> = (q.scroll..end)
            .map(|i| {
                let item = &q.items[i];
                let focused = i == q.focus;
                let row_fg = if focused { focus_fg } else { fg };
                let row_hi = if focused { focus_hi_fg } else { hi_fg };
                let sep_border = item.separator.is_some() && i > 0 && !focused;
                let runs = highlighted_runs(&item.label, &item.label_hits, row_fg, row_hi);
                let sep_label = item.separator.clone();
                let kb = item.keybinding.clone();
                let desc = item.description.clone();
                let desc_runs = desc.as_deref().map(|d| highlighted_runs(d, &item.description_hits, row_fg, row_hi));
                let glyph = item.icon.clone();

                div()
                    .id(("quick-row", i))
                    .debug_selector(move || format!("quick-row:{i}"))
                    .w_full()
                    .h(px(row_h))
                    .px(px(ROW_PAD_X * s))
                    .rounded(px(ROW_RADIUS * s))
                    .flex()
                    .items_center()
                    .text_color(row_fg)
                    .when(sep_border, |d| d.border_t_1().border_color(group_border))
                    .when(focused, |d| d.bg(focus_bg))
                    .when(!focused, |d| d.hover(move |st| st.bg(hover_bg)))
                    .when_some(glyph, |d, g| {
                        let ic_fg = if focused { focus_icon_fg } else { fg };
                        d.child(div().flex_none().mr(px(6.0 * s)).child(icon(&g, 16.0 * s, ic_fg)))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .items_center()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .gap(px(6.0 * s))
                            .child(StyledText::new(item.label.clone()).with_runs(runs))
                            .when_some(desc.zip(desc_runs), |d, (t, r)| {
                                d.child(div().opacity(0.7).text_size(px(12.0 * s)).child(StyledText::new(t).with_runs(r)))
                            }),
                    )
                    .when_some(kb, |d, k| d.child(render_keybinding_chips(&k, focused, s, cx)))
                    .when_some(sep_label, |d, sep| {
                        let sep_color = if focused { focus_fg } else { group_fg };
                        d.child(div().flex_none().mr(px(4.0 * s)).text_size(px(11.0 * s)).text_color(sep_color).child(sep))
                    })
                    .on_click(cx.listener(move |wb, _, window, cx| wb.quick_accept(i, window, cx)))
                    .into_any_element()
            })
            .collect();

        let input = q.input.clone();
        let has_rows = !rows.is_empty();
        let list_h = rows.len() as f32 * row_h;

        Some(
            div()
                .id("quick-input")
                .debug_selector(|| "quick-input".into())
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .bg(bg)
                .text_color(fg)
                .border_1()
                .border_color(border)
                .rounded(px(CORNER_RADIUS * s))
                .shadow(vec![BoxShadow {
                    color: shadow_color,
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(SHADOW_BLUR * s),
                    spread_radius: px(0.0),
                    inset: false,
                }])
                .overflow_hidden()
                .occlude()
                .flex()
                .flex_col()
                .on_key_down(cx.listener(Self::quick_key_down))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down_out(cx.listener(|wb, _, window, cx| wb.quick_close(window, cx)))
                .child(
                    div()
                        .w_full()
                        .pt(px(HEADER_PAD_TOP * s))
                        .pr(px(HEADER_PAD_X * s))
                        .pb(px(HEADER_PAD_BOTTOM * s))
                        .pl(px(HEADER_PAD_X * s))
                        .child(input),
                )
                .when(has_rows, |d| {
                    d.child(
                        div()
                            .w_full()
                            .h(px(list_h + LIST_PAD_BOTTOM * s))
                            .px(px(LIST_PAD_X * s))
                            .pb(px(LIST_PAD_BOTTOM * s))
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .children(rows),
                    )
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::app::Workbench;
    use crate::colors::ThemeGlobal;
    use edoctsur_theme::Theme;
    use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};

    fn boot(cx: &mut TestAppContext) -> (Entity<Workbench>, &mut VisualTestContext) {
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        cx.update(|cx| cx.set_global(ThemeGlobal(theme)));
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();
        (wb, vcx)
    }

    #[gpui::test]
    fn palette_lists_recent_first_then_alphabetical(cx: &mut TestAppContext) {
        let (wb, vcx) = boot(cx);
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("t o g space p a n");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.layout.panel_visible), "Enter should have toggled the panel");

        // Reopen with ">": "View: Toggle Panel Visibility" is first, marked "recently used",
        // and the rest follow sorted by label under "other commands".
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">", window, cx));
        vcx.run_until_parked();
        let items: Vec<(String, Option<String>)> = wb.read_with(vcx, |wb, _| {
            wb.quick_items()
                .iter()
                .map(|i| (i.label.clone(), i.separator.as_ref().map(|s| s.to_string())))
                .collect()
        });
        assert!(items.len() > 2);
        assert_eq!(items[0].0, "View: Toggle Panel Visibility");
        assert_eq!(items[0].1.as_deref(), Some("recently used"));
        assert_eq!(items[1].1.as_deref(), Some("other commands"));
        let rest: Vec<&str> = items[1..].iter().map(|(l, _)| l.as_str()).collect();
        let mut sorted = rest.clone();
        sorted.sort_by_key(|l| l.to_lowercase());
        assert_eq!(rest, sorted);
    }

    #[gpui::test]
    fn palette_filters_and_highlights(cx: &mut TestAppContext) {
        let (wb, vcx) = boot(cx);
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("t o g space p a n");
        vcx.run_until_parked();
        let found = wb.read_with(vcx, |wb, _| {
            wb.quick_items()
                .iter()
                .find(|i| i.label == "View: Toggle Panel Visibility")
                .map(|i| i.label_hits.clone())
        });
        let hits = found.expect("View: Toggle Panel Visibility must match 'tog pan'");
        assert!(hits.iter().any(|&(s, e)| s <= 6 && e >= 9), "expected hit covering 'Tog' (6..9), got {hits:?}");
        assert!(hits.iter().any(|&(s, e)| s <= 13 && e >= 16), "expected hit covering 'Pan' (13..16), got {hits:?}");
    }

    #[gpui::test]
    fn keys_move_wrap_and_close(cx: &mut TestAppContext) {
        let (wb, vcx) = boot(cx);
        let prev_focus = wb.read_with(vcx, |wb, cx| wb.focus_handle(cx));
        wb.update_in(vcx, |wb, window, cx| {
            window.focus(&prev_focus, cx);
            wb.open_quick(">", window, cx);
        });
        vcx.run_until_parked();

        // Filter down to two or more items ("toggle" matches both Toggle Panel Visibility and Toggle Primary Side Bar Visibility)
        vcx.simulate_keystrokes("t o g g l e");
        vcx.run_until_parked();
        let count = wb.read_with(vcx, |wb, _| wb.quick_items().len());
        assert!(count >= 2, "expected at least 2 commands matching 'toggle', got {count}");
        assert_eq!(wb.read_with(vcx, |wb, _| wb.quick_focus()), Some(0));

        // Down past the last row wraps to the first
        for _ in 0..count {
            vcx.simulate_keystrokes("down");
        }
        vcx.run_until_parked();
        assert_eq!(wb.read_with(vcx, |wb, _| wb.quick_focus()), Some(0));

        // Escape closes and returns focus to the previous element
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.quick_focus().is_none()));
        let restored = wb.update_in(vcx, |_, window, _| prev_focus.is_focused(window));
        assert!(restored, "Escape must restore focus to the previous element");

        // Reopen, filter to Toggle Panel Visibility, Enter runs the focused command once
        assert!(!wb.read_with(vcx, |wb, _| wb.layout.panel_visible));
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("t o g space p a n");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |wb, _| wb.quick_focus().is_none()));
        assert!(wb.read_with(vcx, |wb, _| wb.layout.panel_visible));
    }

    #[gpui::test]
    fn palette_runs_editor_commands(cx: &mut TestAppContext) {
        let (wb, vcx) = boot(cx);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.txt");
        std::fs::write(&path, "hello\nworld").unwrap();
        let view = wb.update_in(vcx, |wb, window, cx| {
            wb.open_path(path, false, window, cx);
            wb.area.active_view().unwrap().clone()
        });
        vcx.run_until_parked();

        // Type a character into the editor
        vcx.simulate_keystrokes("x");
        vcx.run_until_parked();
        let text = |vcx: &VisualTestContext| view.read_with(vcx, |v, _| String::from_utf8(v.state.buffer.to_bytes()).unwrap());
        assert_eq!(text(vcx), "xhello\nworld");

        // Run Select All through the command palette
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("s e l e c t space a l l");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        let sel = view.read_with(vcx, |v, _| v.state.primary().range());
        assert_eq!(sel, edoctsur_text::Range { start: edoctsur_text::Position { line: 0, column: 0 }, end: edoctsur_text::Position { line: 1, column: 5 } });

        // Run Undo through the command palette
        wb.update_in(vcx, |wb, window, cx| wb.open_quick(">", window, cx));
        vcx.run_until_parked();
        vcx.simulate_keystrokes("u n d o");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert_eq!(text(vcx), "hello\nworld");
    }
}
