//! Terminal grid painting, colour resolution, selection highlight, cursor and IME preedit.
use super::shell_ui::{decoration_style, ruler_lanes, ruler_marker_rect};
use super::view::{ContrastCacheKey, TerminalView};
use crate::colors::{ThemeGlobal, color, color_or, hsla, mix_srgb, rgba_or};
use crate::editor_view::EditorFont;
use crate::scale::ui_scale;
use crate::settings::CursorStyle;
use edoctsur_terminal::{Cell, Color, CursorShape, Flags};
use edoctsur_theme::{Rgba, Theme};
use gpui::{
    App, Bounds, Context, ElementInputHandler, FontWeight, Hsla, Pixels, TextAlign, TextRun,
    UnderlineStyle, Window, fill, point, px, quad, size,
};
use std::collections::HashMap;
use std::time::Instant;

/// Code-OSS `terminal.css`: "All terminals have at least 20px left padding".
pub(super) const LEFT_PADDING: f32 = 20.0;
/// Code-OSS `TerminalScrollbarWidth.ModernUI`, kept free on the right of the grid.
pub(super) const SCROLLBAR_WIDTH: f32 = 10.0;
/// Code-OSS `terminalConfiguration.ts:239-243` default for `terminal.integrated.minimumContrastRatio`.
// shortcut: setting not in schema (adding it requires golden regeneration); upgrade when schema is regenerated.
pub(super) const MINIMUM_CONTRAST_RATIO: f64 = 4.5;

const ANSI_KEYS: [&str; 16] = [
    "terminal.ansiBlack",
    "terminal.ansiRed",
    "terminal.ansiGreen",
    "terminal.ansiYellow",
    "terminal.ansiBlue",
    "terminal.ansiMagenta",
    "terminal.ansiCyan",
    "terminal.ansiWhite",
    "terminal.ansiBrightBlack",
    "terminal.ansiBrightRed",
    "terminal.ansiBrightGreen",
    "terminal.ansiBrightYellow",
    "terminal.ansiBrightBlue",
    "terminal.ansiBrightMagenta",
    "terminal.ansiBrightCyan",
    "terminal.ansiBrightWhite",
];

#[derive(Clone, Copy)]
struct TerminalPalette {
    fg: Rgba,
    bg: Rgba,
    ansi: [Rgba; 16],
}

impl TerminalPalette {
    fn from_theme(theme: &Theme) -> Self {
        Self {
            fg: resolve_color(Color::Default, true, false, theme),
            bg: resolve_color(Color::Default, false, false, theme),
            ansi: std::array::from_fn(|i| resolve_color(Color::Indexed(i as u8), true, false, theme)),
        }
    }

    fn resolve(self, color: Color, is_fg: bool, bold: bool) -> Rgba {
        match color {
            Color::Default => {
                if is_fg {
                    self.fg
                } else {
                    self.bg
                }
            }
            Color::Indexed(i) => {
                let idx = if is_fg && bold && i < 8 { i + 8 } else { i };
                match idx {
                    0..=15 => self.ansi[idx as usize],
                    16..=255 => xterm_256(idx),
                }
            }
            Color::Rgb(r, g, b) => Rgba { r, g, b, a: 255 },
        }
    }

    fn cell_colors(self, fg: Color, bg: Color, flags: Flags) -> (Rgba, Rgba) {
        let bold = flags.contains(Flags::BOLD);
        let fg_rgba = self.resolve(fg, true, bold);
        let bg_rgba = self.resolve(bg, false, false);
        if flags.contains(Flags::INVERSE) {
            (bg_rgba, fg_rgba)
        } else {
            (fg_rgba, bg_rgba)
        }
    }
}

/// Resolved visual style for one painted cell (shared by the main grid and sticky scroll overlay).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ResolvedCellStyle {
    pub fg: Rgba,
    /// Explicit cell background, or `None` when it matches the surface default background.
    pub bg: Option<Rgba>,
    pub dim: bool,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
}

fn resolve_cell_style(
    cell: &Cell,
    palette: TerminalPalette,
    default_bg: Rgba,
    sel_bg: Option<Rgba>,
    contrast_cache: &mut HashMap<ContrastCacheKey, Option<Rgba>>,
) -> ResolvedCellStyle {
    let (mut fg_rgba, bg_rgba) = palette.cell_colors(cell.fg, cell.bg, cell.flags);
    let dim = cell.flags.contains(Flags::DIM);
    if !is_contrast_excluded(cell.ch) {
        let effective_bg = match sel_bg {
            Some(sel) => mix_srgb(sel, bg_rgba, 1.0),
            None => bg_rgba,
        };
        let key = (
            (effective_bg.r, effective_bg.g, effective_bg.b),
            (fg_rgba.r, fg_rgba.g, fg_rgba.b),
            dim,
        );
        let adjusted = *contrast_cache.entry(key).or_insert_with(|| {
            let ratio = if dim { MINIMUM_CONTRAST_RATIO / 2.0 } else { MINIMUM_CONTRAST_RATIO };
            ensure_contrast_ratio(effective_bg, fg_rgba, ratio)
        });
        if let Some(adj) = adjusted {
            fg_rgba = adj;
        }
    }
    ResolvedCellStyle {
        fg: fg_rgba,
        bg: (bg_rgba != default_bg).then_some(bg_rgba),
        dim,
        bold: cell.flags.contains(Flags::BOLD),
        italic: cell.flags.contains(Flags::ITALIC),
        underline: cell.flags.contains(Flags::UNDERLINE),
        strikethrough: cell.flags.contains(Flags::STRIKETHROUGH),
    }
}

/// Resolves every visible cell's colour and attributes for a sticky-scroll row using the
/// exact same palette and minimum-contrast pipeline as the main terminal grid.
#[cfg(test)]
pub(super) fn sticky_scroll_row_styles(
    line: &[Cell],
    theme: &Theme,
) -> Vec<(usize, char, ResolvedCellStyle)> {
    let mut palette = TerminalPalette::from_theme(theme);
    let sticky_bg = theme
        .color("terminalStickyScroll.background")
        .or_else(|| theme.color("terminal.background"))
        .or_else(|| theme.color("panel.background"))
        .unwrap_or(palette.bg);
    palette.bg = sticky_bg;
    let mut cache = HashMap::new();
    line.iter()
        .enumerate()
        .filter(|(_, c)| c.width > 0)
        .map(|(col, cell)| (col, cell.ch, resolve_cell_style(cell, palette, sticky_bg, None, &mut cache)))
        .collect()
}

#[derive(Clone, Copy)]
struct FindHighlightColors {
    match_bg: Hsla,
    match_bg_rgba: Rgba,
    match_border: Option<Hsla>,
    active_bg: Hsla,
    active_bg_rgba: Rgba,
    active_border: Option<Hsla>,
}

#[allow(clippy::too_many_arguments)]
fn paint_cell_row(
    line: &[Cell],
    palette: TerminalPalette,
    default_bg_rgba: Rgba,
    find_spans: &[(usize, usize, bool)],
    find_colors: Option<FindHighlightColors>,
    sel_cols: Option<(usize, usize)>,
    sel_bg: Hsla,
    sel_bg_rgba: Rgba,
    suffix: Option<&str>,
    x0: Pixels,
    y: Pixels,
    m: &CellMetrics,
    base_font: &gpui::Font,
    font_size: f32,
    contrast_cache: &mut HashMap<ContrastCacheKey, Option<Rgba>>,
    window: &mut Window,
) {
    let (cell_w, cell_h) = (m.cell_w, m.cell_h);

    // Pass 1: paint non-default cell backgrounds (coalesce adjacent cells of same colour).
    let mut run_start: Option<(usize, Rgba)> = None;
    for (col_idx, cell) in line.iter().enumerate() {
        let (_, bg_rgba) = palette.cell_colors(cell.fg, cell.bg, cell.flags);
        let non_default = bg_rgba != default_bg_rgba;
        match (run_start, non_default) {
            (Some((start, col)), true) if col == bg_rgba => {
                run_start = Some((start, col));
            }
            (Some((start, col)), _) => {
                let rect = Bounds::new(
                    point(x0 + px(start as f32 * cell_w), y),
                    size(px((col_idx - start) as f32 * cell_w), px(cell_h)),
                );
                window.paint_quad(fill(rect, hsla(col)));
                run_start = non_default.then_some((col_idx, bg_rgba));
            }
            (None, true) => {
                run_start = Some((col_idx, bg_rgba));
            }
            (None, false) => {}
        }
    }
    if let Some((start, col)) = run_start {
        let rect = Bounds::new(
            point(x0 + px(start as f32 * cell_w), y),
            size(px((line.len() - start) as f32 * cell_w), px(cell_h)),
        );
        window.paint_quad(fill(rect, hsla(col)));
    }

    // Pass 1.4: paint terminal find match highlights (xtermTerminal.ts:670-692, terminalFind.css:16-21).
    if let Some(fc) = find_colors {
        for &(c0, c1, is_active) in find_spans {
            if is_active {
                continue;
            }
            let rect = Bounds::new(
                point(x0 + px(c0 as f32 * cell_w), y),
                size(px((c1 - c0) as f32 * cell_w), px(cell_h)),
            );
            window.paint_quad(fill(rect, fc.match_bg));
            if let Some(border) = fc.match_border {
                window.paint_quad(quad(rect, 0.0, gpui::transparent_black(), 1.0, border, gpui::BorderStyle::Solid));
            }
        }
        for &(c0, c1, is_active) in find_spans {
            if !is_active {
                continue;
            }
            let rect = Bounds::new(
                point(x0 + px(c0 as f32 * cell_w), y),
                size(px((c1 - c0) as f32 * cell_w), px(cell_h)),
            );
            window.paint_quad(fill(rect, fc.active_bg));
            if let Some(border) = fc.active_border {
                window.paint_quad(quad(rect, 0.0, gpui::transparent_black(), 2.0, border, gpui::BorderStyle::Solid));
            }
        }
    }

    // Pass 1.5: paint selection highlight on this line.
    if let Some((c0, c1)) = sel_cols {
        let rect = Bounds::new(
            point(x0 + px(c0 as f32 * cell_w), y),
            size(px((c1 - c0) as f32 * cell_w), px(cell_h)),
        );
        window.paint_quad(fill(rect, sel_bg));
    }

    // Pass 2: shape the row's text, then put every glyph on its cell's column.
    let mut text = String::new();
    let mut runs: Vec<TextRun> = Vec::new();
    // (first byte, column, colour, underline, strikethrough) of each painted cell.
    let mut cells: Vec<(usize, usize, Hsla, bool, bool)> = Vec::new();
    let mut trimmed_end_col = 0usize;
    for (col_idx, cell) in line.iter().enumerate() {
        if cell.width == 0 {
            continue;
        }
        if cell.ch != ' ' || cell.combining.is_some() {
            trimmed_end_col = col_idx + usize::from(cell.width);
        }
        let in_sel = sel_cols.is_some_and(|(c0, c1)| col_idx >= c0 && col_idx < c1);
        let overlay_bg = if in_sel {
            Some(sel_bg_rgba)
        } else if let Some(fc) = find_colors {
            if find_spans.iter().any(|&(c0, c1, active)| active && col_idx >= c0 && col_idx < c1) {
                Some(fc.active_bg_rgba)
            } else if find_spans.iter().any(|&(c0, c1, active)| !active && col_idx >= c0 && col_idx < c1) {
                Some(fc.match_bg_rgba)
            } else {
                None
            }
        } else {
            None
        };
        let style = resolve_cell_style(
            cell,
            palette,
            default_bg_rgba,
            overlay_bg,
            contrast_cache,
        );
        let mut fg = hsla(style.fg);
        if style.dim {
            fg.a *= 0.5;
        }
        let start = text.len();
        if cell.flags.contains(Flags::INVISIBLE) {
            text.push(' ');
        } else {
            text.push(cell.ch);
            if let Some(extra) = &cell.combining {
                text.push_str(extra);
            }
        }
        cells.push((start, col_idx, fg, style.underline, style.strikethrough));
        let mut f = base_font.clone();
        if style.bold {
            f.weight = FontWeight::BOLD;
        }
        if style.italic {
            f.style = gpui::FontStyle::Italic;
        }
        let len = text.len() - start;
        match runs.last_mut() {
            Some(prev) if prev.font == f => prev.len += len,
            _ => runs.push(TextRun {
                len,
                font: f,
                color: fg,
                background_color: None,
                underline: None,
                strikethrough: None,
            }),
        }
    }

    // Optional truncation suffix (e.g. " …" on sticky scroll's last row, Code-OSS terminalStickyScrollOverlay.ts:329).
    if let Some(sfx) = suffix {
        let sfx_fg = hsla(
            ensure_contrast_ratio(default_bg_rgba, palette.fg, MINIMUM_CONTRAST_RATIO)
                .unwrap_or(palette.fg),
        );
        for (col, ch) in (trimmed_end_col..).zip(sfx.chars()) {
            let start = text.len();
            text.push(ch);
            cells.push((start, col, sfx_fg, false, false));
            let len = text.len() - start;
            match runs.last_mut() {
                Some(prev) if prev.font == *base_font => prev.len += len,
                _ => runs.push(TextRun {
                    len,
                    font: base_font.clone(),
                    color: sfx_fg,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }),
            }
        }
    }

    for &(_, col, fg, underline, strike) in &cells {
        let x = x0 + px(col as f32 * cell_w);
        if underline {
            window.paint_quad(fill(
                Bounds::new(point(x, y + px(m.baseline + 1.0)), size(px(cell_w), px(1.0))),
                fg,
            ));
        }
        if strike {
            window.paint_quad(fill(
                Bounds::new(point(x, y + px((m.char_top + m.char_h / 2.0).round())), size(px(cell_w), px(1.0))),
                fg,
            ));
        }
    }
    if text.trim_end().is_empty() {
        return;
    }
    let layout = window.text_system().layout_line(text.as_str(), px(font_size), &runs, None);
    // Glyph x within its cell, so combining marks keep their offset from the base glyph.
    let mut cell_x0: Option<(usize, f32)> = None;
    for run in &layout.runs {
        for glyph in &run.glyphs {
            let i = cells.partition_point(|c| c.0 <= glyph.index).saturating_sub(1);
            let Some(&(_, col, fg, _, _)) = cells.get(i) else { continue };
            let gx = f32::from(glyph.position.x);
            let x0_cell = match cell_x0 {
                Some((c, x0_c)) if c == i => x0_c,
                _ => {
                    cell_x0 = Some((i, gx));
                    gx
                }
            };
            let origin = point(x0 + px(col as f32 * cell_w + gx - x0_cell), y + px(m.baseline));
            let _ = if glyph.is_emoji {
                window.paint_emoji(origin, run.font_id, glyph.id, px(font_size))
            } else {
                window.paint_glyph(origin, run.font_id, glyph.id, px(font_size), fg)
            };
        }
    }
}

/// WCAG relative luminance (xterm.js `common/Color.ts:251-259`).
pub(super) fn relative_luminance(c: Rgba) -> f64 {
    let lin = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// WCAG contrast ratio `(Lhi + 0.05) / (Llo + 0.05)` (xterm.js `common/Color.ts`).
pub(super) fn contrast_ratio(l1: f64, l2: f64) -> f64 {
    (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05)
}

fn reduce_luminance(bg: Rgba, fg: Rgba, ratio: f64) -> Rgba {
    let bg_l = relative_luminance(bg);
    let (mut r, mut g, mut b) = (fg.r, fg.g, fg.b);
    let mut cr = contrast_ratio(relative_luminance(Rgba { r, g, b, a: 255 }), bg_l);
    while cr < ratio && (r > 0 || g > 0 || b > 0) {
        r = r.saturating_sub((f64::from(r) * 0.1).ceil() as u8);
        g = g.saturating_sub((f64::from(g) * 0.1).ceil() as u8);
        b = b.saturating_sub((f64::from(b) * 0.1).ceil() as u8);
        cr = contrast_ratio(relative_luminance(Rgba { r, g, b, a: 255 }), bg_l);
    }
    Rgba { r, g, b, a: fg.a }
}

fn increase_luminance(bg: Rgba, fg: Rgba, ratio: f64) -> Rgba {
    let bg_l = relative_luminance(bg);
    let (mut r, mut g, mut b) = (fg.r, fg.g, fg.b);
    let mut cr = contrast_ratio(relative_luminance(Rgba { r, g, b, a: 255 }), bg_l);
    while cr < ratio && (r < 255 || g < 255 || b < 255) {
        r = r.saturating_add((f64::from(255 - r) * 0.1).ceil() as u8);
        g = g.saturating_add((f64::from(255 - g) * 0.1).ceil() as u8);
        b = b.saturating_add((f64::from(255 - b) * 0.1).ceil() as u8);
        cr = contrast_ratio(relative_luminance(Rgba { r, g, b, a: 255 }), bg_l);
    }
    Rgba { r, g, b, a: fg.a }
}

/// Adjusts `fg` luminance until `ratio` against `bg` is met, or returns `None` if already met.
/// Matches xterm.js `common/Color.ts:296-360`.
pub(super) fn ensure_contrast_ratio(bg: Rgba, fg: Rgba, ratio: f64) -> Option<Rgba> {
    let bg_l = relative_luminance(bg);
    let fg_l = relative_luminance(fg);
    if contrast_ratio(bg_l, fg_l) >= ratio {
        return None;
    }
    if fg_l < bg_l {
        let a = reduce_luminance(bg, fg, ratio);
        let ar = contrast_ratio(bg_l, relative_luminance(a));
        if ar < ratio {
            let b = increase_luminance(bg, fg, ratio);
            let br = contrast_ratio(bg_l, relative_luminance(b));
            return Some(if ar > br { a } else { b });
        }
        Some(a)
    } else {
        let a = increase_luminance(bg, fg, ratio);
        let ar = contrast_ratio(bg_l, relative_luminance(a));
        if ar < ratio {
            let b = reduce_luminance(bg, fg, ratio);
            let br = contrast_ratio(bg_l, relative_luminance(b));
            return Some(if ar > br { a } else { b });
        }
        Some(a)
    }
}

/// Powerline (U+E0A4..=U+E0D6) and box/block (U+2500..=U+259F) glyphs skip contrast adjustment.
pub(super) fn is_contrast_excluded(ch: char) -> bool {
    matches!(ch as u32, 0xE0A4..=0xE0D6 | 0x2500..=0x259F)
}

fn xterm_256(idx: u8) -> Rgba {
    if idx < 232 {
        const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
        let n = idx - 16;
        Rgba {
            r: LEVELS[(n / 36) as usize],
            g: LEVELS[((n / 6) % 6) as usize],
            b: LEVELS[(n % 6) as usize],
            a: 255,
        }
    } else {
        let v = 8 + 10 * (idx - 232);
        Rgba { r: v, g: v, b: v, a: 255 }
    }
}

/// Resolves a terminal cell colour against the active theme (including bold-bright and xterm-256).
pub fn resolve_color(color: Color, is_fg: bool, bold: bool, theme: &Theme) -> Rgba {
    match color {
        Color::Default => {
            if is_fg {
                theme
                    .color("terminal.foreground")
                    .or_else(|| theme.color("foreground"))
                    .unwrap_or(Rgba { r: 204, g: 204, b: 204, a: 255 })
            } else {
                theme
                    .color("terminal.background")
                    .or_else(|| theme.color("panel.background"))
                    .unwrap_or(Rgba { r: 30, g: 30, b: 30, a: 255 })
            }
        }
        Color::Indexed(i) => {
            let idx = if is_fg && bold && i < 8 { i + 8 } else { i };
            match idx {
                0..=15 => theme
                    .color(ANSI_KEYS[idx as usize])
                    .unwrap_or(Rgba { r: 255, g: 0, b: 255, a: 255 }),
                16..=255 => xterm_256(idx),
            }
        }
        Color::Rgb(r, g, b) => Rgba { r, g, b, a: 255 },
    }
}

impl TerminalView {
    pub(super) fn resolved_font(&self, cx: &App) -> (gpui::Font, f32, f32) {
        let scale = ui_scale(cx);
        let font = if let Some(families) = &self.settings.font_family {
            let installed = cx.text_system().all_font_names();
            let real = |f: &String| {
                if f.eq_ignore_ascii_case("monospace") {
                    "Consolas".to_string()
                } else {
                    f.clone()
                }
            };
            let resolved: Vec<String> = families.iter().map(real).collect();
            let pick = resolved
                .iter()
                .position(|f| installed.iter().any(|i| i.eq_ignore_ascii_case(f)))
                .unwrap_or(0);
            let family = resolved.get(pick).cloned().unwrap_or_else(|| "Consolas".into());
            let rest: Vec<String> = resolved
                .into_iter()
                .enumerate()
                .filter(|(i, _)| *i != pick)
                .map(|(_, f)| f)
                .collect();
            let mut f = gpui::font(family);
            f.fallbacks = (!rest.is_empty()).then(|| gpui::FontFallbacks::from_fonts(rest));
            f
        } else {
            cx.try_global::<EditorFont>()
                .map(|f| f.font.clone())
                .unwrap_or_else(|| EditorFont::default().font)
        };
        let font_size = self.settings.font_size * scale;
        (font, font_size, self.settings.line_height.max(0.1))
    }

    pub(super) fn paint(&mut self, b: Bounds<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let scale = ui_scale(cx);
        let left_pad = LEFT_PADDING * scale;
        let (base_font, font_size, line_height) = self.resolved_font(cx);
        let m = CellMetrics::measure(&base_font, self.settings.font_size, scale, line_height, window, cx);
        let (cell_w, cell_h) = (m.cell_w, m.cell_h);

        self.left_pad = left_pad;
        self.cell_w = cell_w;
        self.cell_h = cell_h;

        window.handle_input(&self.focus, ElementInputHandler::new(b, cx.entity()), cx);

        // Code-OSS takes the left padding and the scrollbar (10 px with Modern UI) off the width.
        let avail_w = (f32::from(b.size.width) - left_pad - SCROLLBAR_WIDTH * scale).max(0.0);
        let avail_h = f32::from(b.size.height).max(0.0);
        if avail_w >= cell_w && avail_h >= cell_h {
            let cols = ((avail_w / cell_w).floor() as u16).max(1);
            let rows = ((avail_h / cell_h).floor() as u16).max(1);
            if cols != self.instance.screen.cols() || rows != self.instance.screen.rows() {
                self.instance.screen.resize(cols, rows);
                let trimmed = self.instance.screen.take_trimmed_lines();
                self.apply_scrollback_trim(trimmed);
                if let Some(pty) = &self.instance.pty {
                    let _ = pty.resize(cols, rows);
                }
            }
        }

        // terminal.css: the grid is bottom-aligned in the pane, so spare height goes above it.
        let grid_h = self.instance.screen.rows() as f32 * cell_h;
        let top_offset = (f32::from(b.size.height) - grid_h).max(0.0);
        let top = b.origin.y + px(top_offset);
        self.grid_top_offset = top_offset;
        self.bounds = Bounds::new(point(b.origin.x, top), size(b.size.width, px(grid_h)));

        let palette = TerminalPalette::from_theme(&cx.global::<ThemeGlobal>().0);
        let default_bg_rgba = palette.bg;
        let default_bg = hsla(default_bg_rgba);
        window.paint_quad(fill(b, default_bg));

        let now = Instant::now();
        let focused = self.focus.is_focused(window);
        self.blink.set_focused(focused, now);
        let cur_pos = self.instance.screen.cursor();
        if cur_pos != self.last_cursor {
            self.last_cursor = cur_pos;
            self.blink.restart(now);
        }
        self.sync_blink_timer(cx);

        let sel_bg_rgba = if focused {
            rgba_or(cx, &["terminal.selectionBackground", "editor.selectionBackground"])
        } else {
            rgba_or(
                cx,
                &[
                    "terminal.inactiveSelectionBackground",
                    "terminal.selectionBackground",
                    "editor.selectionBackground",
                ],
            )
        }
        .unwrap_or(Rgba { r: 38, g: 79, b: 120, a: 255 });
        let sel_bg = hsla(sel_bg_rgba);

        // Code-OSS `xtermTerminal.ts:670-692`: terminal.findMatch* theme colours.
        let find_colors = self.find.as_ref().filter(|w| !w.state.matches.is_empty()).map(|_| {
            let active_bg_rgba = rgba_or(cx, &["terminal.findMatchBackground", "editor.findMatchBackground"])
                .unwrap_or(Rgba { r: 81, g: 92, b: 106, a: 255 });
            let match_raw = rgba_or(cx, &["terminal.findMatchHighlightBackground", "editor.findMatchHighlightBackground"])
                .unwrap_or(Rgba { r: 234, g: 92, b: 0, a: 85 });
            let match_bg_rgba = mix_srgb(match_raw, default_bg_rgba, 1.0);
            let active_border = rgba_or(cx, &["terminal.findMatchBorder"]).filter(|c| c.a > 0).map(hsla);
            let match_border = rgba_or(cx, &["terminal.findMatchHighlightBorder"]).filter(|c| c.a > 0).map(hsla);
            FindHighlightColors {
                match_bg: hsla(match_bg_rgba),
                match_bg_rgba,
                match_border,
                active_bg: hsla(active_bg_rgba),
                active_bg_rgba,
                active_border,
            }
        });

        let scrollback_len = self.instance.screen.scrollback_len();
        if self.instance.screen.modes().alt_screen {
            self.scroll_offset = 0;
        } else if self.scroll_offset > scrollback_len {
            self.scroll_offset = scrollback_len;
        }

        let screen = &self.instance.screen;
        let top_line = scrollback_len.saturating_sub(self.scroll_offset);
        let visible_rows = screen.rows() as usize;
        let cols = screen.cols();

        let mut row_find_spans: Vec<(usize, usize, bool)> = Vec::new();
        for row_idx in 0..visible_rows {
            let line_idx = top_line + row_idx;
            let line = screen.line(line_idx);
            let y = top + px(row_idx as f32 * cell_h);
            row_find_spans.clear();
            if let Some(w) = self.find.as_ref()
                && !w.state.matches.is_empty()
            {
                let active_idx = w.state.active_visible.then_some(w.state.current).flatten();
                for (i, m) in w.state.matches.iter().enumerate() {
                    if let Some((c0, c1)) = m.cols_on_line(line_idx, cols) {
                        row_find_spans.push((c0, c1, active_idx == Some(i)));
                    }
                }
            }
            let sel_cols = self.selection.and_then(|(start, end)| {
                if line_idx >= start.0 && line_idx <= end.0 {
                    let c0 = if line_idx == start.0 { start.1 } else { 0 };
                    let c1 = if line_idx == end.0 { end.1 } else { cols };
                    (c1 > c0).then_some((usize::from(c0), usize::from(c1)))
                } else {
                    None
                }
            });
            paint_cell_row(
                line,
                palette,
                default_bg_rgba,
                &row_find_spans,
                find_colors,
                sel_cols,
                sel_bg,
                sel_bg_rgba,
                None,
                b.origin.x + px(left_pad),
                y,
                &m,
                &base_font,
                font_size,
                &mut self.contrast_cache,
                window,
            );
        }

        // Paint IME composition (marked text) at the cursor when at the bottom.
        if !self.marked_text.is_empty() && self.scroll_offset == 0 {
            let (col, row) = screen.cursor();
            let x = b.origin.x + px(left_pad + col as f32 * cell_w);
            let y = top + px(row as f32 * cell_h);
            let fg_hsla = hsla(palette.fg);
            let run = TextRun {
                len: self.marked_text.len(),
                font: base_font.clone(),
                color: fg_hsla,
                background_color: None,
                underline: Some(UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(fg_hsla),
                    wavy: false,
                }),
                strikethrough: None,
            };
            let shaped = window
                .text_system()
                .shape_line(self.marked_text.clone().into(), px(font_size), &[run], None);
            let preedit_w = f32::from(shaped.width).max(cell_w);
            window.paint_quad(fill(Bounds::new(point(x, y), size(px(preedit_w), px(cell_h))), default_bg));
            let _ = shaped.paint(point(x, y + px(m.char_top)), px(m.char_box), TextAlign::Left, None, window, cx);
        }

        // Paint cursor when the shell is alive, cursor is visible, and viewport is at the bottom.
        let blink_enabled = self.effective_cursor_blinking();
        let blink_shown = self.blink.is_visible(now, blink_enabled);
        let screen = &self.instance.screen;
        if self.instance.pty.is_some() && screen.cursor_visible() && self.scroll_offset == 0 && (!focused || blink_shown) {
            let (col, row) = screen.cursor();
            let cursor_color = color_or(cx, &["terminalCursor.foreground", "terminal.foreground", "foreground"]);
            let x = b.origin.x + px(left_pad + col as f32 * cell_w);
            let y = top + px(row as f32 * cell_h);
            let cursor_rect = Bounds::new(point(x, y), size(px(cell_w), px(cell_h)));
            if !focused {
                window.paint_quad(quad(
                    cursor_rect,
                    0.0,
                    gpui::transparent_black(),
                    1.0,
                    cursor_color,
                    gpui::BorderStyle::Solid,
                ));
            } else {
                let style = match screen.cursor_style() {
                    Some(CursorShape::Block) => CursorStyle::Block,
                    Some(CursorShape::Underline) => CursorStyle::Underline,
                    Some(CursorShape::Bar) => CursorStyle::Line,
                    None => self.settings.cursor_style,
                };
                match style {
                    CursorStyle::Block => {
                        window.paint_quad(fill(cursor_rect, cursor_color));
                        // The character under the block, redrawn so it stays readable.
                        if let Some(cell) = screen.line(scrollback_len + row as usize).get(col as usize)
                            && cell.ch != ' '
                            && !cell.flags.contains(Flags::INVISIBLE)
                        {
                            let text = cell.text();
                            let run = TextRun {
                                len: text.len(),
                                font: base_font.clone(),
                                color: color_or(cx, &["terminalCursor.background", "terminal.background", "panel.background"]),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            };
                            let shaped = window.text_system().shape_line(text.to_string().into(), px(font_size), &[run], None);
                            let _ = shaped.paint(point(x, y + px(m.char_top)), px(m.char_box), TextAlign::Left, None, window, cx);
                        }
                    }
                    CursorStyle::Line => {
                        let line_rect = Bounds::new(point(x, y), size(px(1.0 * scale), px(cell_h)));
                        window.paint_quad(fill(line_rect, cursor_color));
                    }
                    CursorStyle::Underline => {
                        let ul_h = (1.0 * scale).max(1.0);
                        let ul_rect = Bounds::new(point(x, y + px(cell_h - ul_h)), size(px(cell_w), px(ul_h)));
                        window.paint_quad(fill(ul_rect, cursor_color));
                    }
                }
            }
        }

        // Paint overview ruler in the 10px right scrollbar strip (`xtermTerminal.ts:59-63,679-690`, `OverviewRulerRenderer.ts`).
        let screen = &self.instance.screen;
        let show_shell_ruler = !screen.modes().alt_screen
            && self.settings.shell_integration_decorations_enabled.show_overview_ruler()
            && screen.command_detection().seen_shell_integration;
        let show_find_ruler = !screen.modes().alt_screen
            && self.find.as_ref().is_some_and(|w| !w.state.matches.is_empty());
        if show_shell_ruler || show_find_ruler {
            let ruler_w = SCROLLBAR_WIDTH * scale;
            let ruler_h = f32::from(b.size.height);
            let ruler_x = b.origin.x + b.size.width - px(ruler_w);
            let border_color = color(cx, "terminalOverviewRuler.border");
            window.paint_quad(fill(
                Bounds::new(point(ruler_x, b.origin.y), size(px(1.0), b.size.height)),
                border_color,
            ));
            let total_lines = (screen.scrollback_len() + usize::from(screen.rows())).max(1);
            if show_shell_ruler {
                let cd = screen.command_detection();
                for cmd in &cd.commands {
                    if let Some(line) = cmd.command_start_marker.and_then(|m| screen.marker_line(m)) {
                        let st = decoration_style(cmd.exit_code);
                        let (mx, my, mw, mh) = ruler_marker_rect(line, total_lines, ruler_h, ruler_w, st.is_error);
                        let c = color(cx, st.color_key);
                        window.paint_quad(fill(
                            Bounds::new(point(ruler_x + px(mx), b.origin.y + px(my)), size(px(mw), px(mh))),
                            c,
                        ));
                    }
                }
                if let Some(line) = cd.current.command_start_marker.and_then(|m| screen.marker_line(m)) {
                    let st = decoration_style(None);
                    let (mx, my, mw, mh) = ruler_marker_rect(line, total_lines, ruler_h, ruler_w, st.is_error);
                    let c = color(cx, st.color_key);
                    window.paint_quad(fill(
                        Bounds::new(point(ruler_x + px(mx), b.origin.y + px(my)), size(px(mw), px(mh))),
                        c,
                    ));
                }
            }
            if let Some(w) = self.find.as_ref().filter(|_| show_find_ruler) {
                let lanes = ruler_lanes(ruler_w);
                let total = total_lines as f32;
                let marker_h = (ruler_h / total).clamp(3.0, 8.0);
                let marker_w = lanes.center_w.max(2.0);
                let match_col = color_or(
                    cx,
                    &[
                        "terminalOverviewRuler.findMatchForeground",
                        "editorOverviewRuler.findMatchForeground",
                    ],
                );
                let mut prev_line: Option<usize> = None;
                for m in &w.state.matches {
                    let line = m.start.0;
                    if prev_line == Some(line) {
                        continue;
                    }
                    prev_line = Some(line);
                    let my = ((ruler_h - 1.0) * (line as f32 / total))
                        .round()
                        .min((ruler_h - marker_h).max(0.0));
                    window.paint_quad(fill(
                        Bounds::new(point(ruler_x + px(lanes.center_x), b.origin.y + px(my)), size(px(marker_w), px(marker_h))),
                        match_col,
                    ));
                }
                if let Some(active) = w.state.active_match() {
                    let active_col = color_or(
                        cx,
                        &[
                            "terminalOverviewRuler.cursorForeground",
                            "terminalOverviewRuler.findMatchForeground",
                        ],
                    );
                    let my = ((ruler_h - 1.0) * (active.start.0 as f32 / total))
                        .round()
                        .min((ruler_h - marker_h).max(0.0));
                    window.paint_quad(fill(
                        Bounds::new(point(ruler_x + px(lanes.center_x), b.origin.y + px(my)), size(px(marker_w), px(marker_h))),
                        active_col,
                    ));
                }
            }
        }
    }

    /// Paints sticky-scroll rows with each cell's original ANSI colours, minimum contrast, and attributes
    /// (Code-OSS `terminalStickyScrollOverlay.ts` renders serialized cells into an overlay xterm).
    pub(super) fn paint_sticky_scroll(
        &mut self,
        b: Bounds<Pixels>,
        start_line: usize,
        line_count: usize,
        truncated: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scale = ui_scale(cx);
        let left_pad = LEFT_PADDING * scale;
        let (base_font, font_size, line_height) = self.resolved_font(cx);
        let m = CellMetrics::measure(&base_font, self.settings.font_size, scale, line_height, window, cx);
        let theme = &cx.global::<ThemeGlobal>().0;
        let mut palette = TerminalPalette::from_theme(theme);
        let sticky_bg_rgba = rgba_or(
            cx,
            &["terminalStickyScroll.background", "terminal.background", "panel.background"],
        )
        .unwrap_or(palette.bg);
        palette.bg = sticky_bg_rgba;

        let total = self.instance.screen.scrollback_len() + usize::from(self.instance.screen.rows());
        let rows = line_count.min(total.saturating_sub(start_line));
        for row_idx in 0..rows {
            let line = self.instance.screen.line(start_line + row_idx);
            let y = b.origin.y + px(row_idx as f32 * m.cell_h);
            let suffix = (truncated && row_idx + 1 == rows).then_some(" …");
            paint_cell_row(
                line,
                palette,
                sticky_bg_rgba,
                &[],
                None,
                None,
                gpui::transparent_black(),
                sticky_bg_rgba,
                suffix,
                b.origin.x + px(left_pad),
                y,
                &m,
                &base_font,
                font_size,
                &mut self.contrast_cache,
                window,
            );
        }
    }
}

/// Cell size and text placement, measured the way VS Code's xterm.js gets them from Chromium:
/// at the unscaled font size, Chromium rounds the ascent and descent to whole CSS pixels; xterm.js
/// then floors the character width and ceils the character height in device pixels (UI scale
/// included), and the cell height is that height times lineHeight.
struct CellMetrics {
    cell_w: f32,
    cell_h: f32,
    char_h: f32,
    /// The scaled font's unrounded ascent + descent.
    char_box: f32,
    /// Space above the character box when lineHeight is above 1.
    char_top: f32,
    /// Baseline from the top of the cell.
    baseline: f32,
}

impl CellMetrics {
    fn measure(font: &gpui::Font, css_size: f32, ui_scale: f32, line_height: f32, window: &Window, cx: &App) -> Self {
        let ts = cx.text_system();
        let id = ts.resolve_font(font);
        let size = px(css_size);
        let dpr = ui_scale * window.scale_factor();
        let w = ts.advance(id, size, 'W').map_or(css_size * 0.6, |a| f32::from(a.width));
        let (ascent, descent) = (f32::from(ts.ascent(id, size)).abs(), f32::from(ts.descent(id, size)).abs());
        let (mut asc, mut desc) = (ascent.round(), descent.round());
        // Blink: a descent rounded down borrows one pixel from the ascent.
        if desc < descent && asc >= 1.0 {
            asc -= 1.0;
            desc += 1.0;
        }
        let sf = window.scale_factor();
        let cell_w = ((w * dpr).floor() / sf).max(1.0 / sf);
        let char_h_dev = ((asc + desc) * dpr).ceil();
        let cell_h = ((char_h_dev * line_height).floor() / sf).max(1.0 / sf);
        let char_h = char_h_dev / sf;
        let char_top = if line_height == 1.0 { 0.0 } else { ((cell_h - char_h) / 2.0).round() };
        // xterm.js draws glyphs on the ideographic baseline at the bottom of the character box.
        let descent_px = descent * dpr / sf;
        Self { cell_w, cell_h, char_h, char_box: (ascent + descent) * ui_scale, char_top, baseline: char_top + char_h - descent_px }
    }
}
