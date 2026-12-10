//! Terminal grid painting, colour resolution, selection highlight, cursor and IME preedit.
use super::view::TerminalView;
use crate::colors::{ThemeGlobal, color_or, hsla};
use crate::editor_view::EditorFont;
use crate::scale::ui_scale;
use crate::settings::CursorStyle;
use edoctsur_terminal::{Color, Flags};
use edoctsur_theme::{Rgba, Theme};
use gpui::{
    App, Bounds, Context, ElementInputHandler, FontWeight, StrikethroughStyle, TextAlign, TextRun,
    UnderlineStyle, Window, fill, point, px, quad, size,
};

/// Code-OSS `terminal.css`: "All terminals have at least 20px left padding".
pub(super) const LEFT_PADDING: f32 = 20.0;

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
        // shortcut: terminal.integrated.minimumContrastRatio (4.5 in VS Code) is not applied, so some dim colours look darker than in VS Code. Upgrade if the side-by-side check shows it in normal use.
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
        let line_height = (self.settings.font_size * self.settings.line_height).max(1.0) * scale;
        (font, font_size, line_height)
    }

    pub(super) fn paint(&mut self, b: Bounds<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let scale = ui_scale(cx);
        let left_pad = LEFT_PADDING * scale;
        let (base_font, font_size, cell_h) = self.resolved_font(cx);

        let measure_run = TextRun {
            len: 1,
            font: base_font.clone(),
            color: gpui::white(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let measured_w = f32::from(
            window
                .text_system()
                .shape_line("0".into(), px(font_size), &[measure_run], None)
                .width,
        );
        let cell_w = if measured_w > 0.0 { measured_w } else { (font_size * 0.6).max(1.0) };

        self.bounds = b;
        self.left_pad = left_pad;
        self.cell_w = cell_w;
        self.cell_h = cell_h;

        window.handle_input(&self.focus, ElementInputHandler::new(b, cx.entity()), cx);

        let avail_w = (f32::from(b.size.width) - left_pad).max(0.0);
        let avail_h = f32::from(b.size.height).max(0.0);
        if avail_w >= cell_w && avail_h >= cell_h {
            let cols = ((avail_w / cell_w).floor() as u16).max(1);
            let rows = ((avail_h / cell_h).floor() as u16).max(1);
            if cols != self.instance.screen.cols() || rows != self.instance.screen.rows() {
                self.instance.screen.resize(cols, rows);
                if let Some(pty) = &self.instance.pty {
                    let _ = pty.resize(cols, rows);
                }
            }
        }

        let palette = TerminalPalette::from_theme(&cx.global::<ThemeGlobal>().0);
        let default_bg_rgba = palette.bg;
        let default_bg = hsla(default_bg_rgba);
        window.paint_quad(fill(b, default_bg));

        let focused = self.focus.is_focused(window);
        let sel_bg = if focused {
            color_or(cx, &["terminal.selectionBackground", "editor.selectionBackground"])
        } else {
            color_or(
                cx,
                &[
                    "terminal.inactiveSelectionBackground",
                    "terminal.selectionBackground",
                    "editor.selectionBackground",
                ],
            )
        };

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

        for row_idx in 0..visible_rows {
            let line_idx = top_line + row_idx;
            let line = screen.line(line_idx);
            let y = b.origin.y + px(row_idx as f32 * cell_h);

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
                            point(b.origin.x + px(left_pad + start as f32 * cell_w), y),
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
                    point(b.origin.x + px(left_pad + start as f32 * cell_w), y),
                    size(px((line.len() - start) as f32 * cell_w), px(cell_h)),
                );
                window.paint_quad(fill(rect, hsla(col)));
            }

            // Pass 1.5: paint selection highlight on this line.
            if let Some((start, end)) = self.selection
                && line_idx >= start.0
                && line_idx <= end.0
            {
                let c0 = if line_idx == start.0 { start.1 } else { 0 };
                let c1 = if line_idx == end.0 { end.1 } else { cols };
                if c1 > c0 {
                    let rect = Bounds::new(
                        point(b.origin.x + px(left_pad + c0 as f32 * cell_w), y),
                        size(px((c1 - c0) as f32 * cell_w), px(cell_h)),
                    );
                    window.paint_quad(fill(rect, sel_bg));
                }
            }

            // Pass 2: build styled text runs and paint row text.
            let mut text = String::new();
            let mut runs: Vec<TextRun> = Vec::new();
            let mut has_visible = false;
            for cell in line {
                if cell.width == 0 {
                    continue;
                }
                let (fg_rgba, _) = palette.cell_colors(cell.fg, cell.bg, cell.flags);
                let mut fg_hsla = hsla(fg_rgba);
                if cell.flags.contains(Flags::DIM) {
                    fg_hsla.a *= 0.5;
                }
                let invisible = cell.flags.contains(Flags::INVISIBLE);
                let start_len = text.len();
                if invisible {
                    text.push(' ');
                } else {
                    text.push(cell.ch);
                    if let Some(extra) = &cell.combining {
                        text.push_str(extra);
                    }
                    if cell.ch != ' ' || cell.combining.is_some() {
                        has_visible = true;
                    }
                }
                let byte_len = text.len() - start_len;
                let bold = cell.flags.contains(Flags::BOLD);
                let italic = cell.flags.contains(Flags::ITALIC);
                let underline = cell.flags.contains(Flags::UNDERLINE);
                let strike = cell.flags.contains(Flags::STRIKETHROUGH);
                if underline || strike {
                    has_visible = true;
                }
                let mut f = base_font.clone();
                if bold {
                    f.weight = FontWeight::BOLD;
                }
                if italic {
                    f.style = gpui::FontStyle::Italic;
                }
                let run = TextRun {
                    len: byte_len,
                    font: f,
                    color: fg_hsla,
                    background_color: None,
                    underline: underline.then(|| UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(fg_hsla),
                        wavy: false,
                    }),
                    strikethrough: strike.then(|| StrikethroughStyle {
                        thickness: px(1.0),
                        color: Some(fg_hsla),
                    }),
                };
                if let Some(prev) = runs.last_mut()
                    && prev.font == run.font
                    && prev.color == run.color
                    && prev.underline == run.underline
                    && prev.strikethrough == run.strikethrough
                {
                    prev.len += byte_len;
                } else {
                    runs.push(run);
                }
            }
            if has_visible && !text.is_empty() {
                let shaped = window.text_system().shape_line(text.into(), px(font_size), &runs, None);
                let _ = shaped.paint(
                    point(b.origin.x + px(left_pad), y),
                    px(cell_h),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }

        // Paint IME composition (marked text) at the cursor when at the bottom.
        if !self.marked_text.is_empty() && self.scroll_offset == 0 {
            let (col, row) = screen.cursor();
            let x = b.origin.x + px(left_pad + col as f32 * cell_w);
            let y = b.origin.y + px(row as f32 * cell_h);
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
            let _ = shaped.paint(point(x, y), px(cell_h), TextAlign::Left, None, window, cx);
        }

        // Paint cursor when the shell is alive, cursor is visible, and viewport is at the bottom.
        if self.instance.pty.is_some() && screen.cursor_visible() && self.scroll_offset == 0 {
            let (col, row) = screen.cursor();
            let cursor_color = color_or(cx, &["terminalCursor.foreground", "terminal.foreground", "foreground"]);
            let x = b.origin.x + px(left_pad + col as f32 * cell_w);
            let y = b.origin.y + px(row as f32 * cell_h);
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
                match self.settings.cursor_style {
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
                            let _ = shaped.paint(point(x, y), px(cell_h), TextAlign::Left, None, window, cx);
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
    }
}
