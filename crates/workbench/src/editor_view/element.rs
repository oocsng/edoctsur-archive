//! Painting and mouse handling. Only the visible lines are shaped; gpui caches shaped lines between frames.
use super::gutter::{glyph_icon_size, gutter_width, line_numbers_width};
use super::syntax::{Run, line_runs};
use super::text::Display;
use super::{BLINK_MS, Drag, EditorFont, EditorView, Link, Reveal, scrollbar_slider_radius, scrollbar_width};
use crate::code_actions::{BulbKind, BulbLines, BulbPlace, bulb_place};
use crate::colors::{ThemeGlobal, color, color_or, hsla, rgba_or};
use crate::exthost::decorations::{self, Inject, ResolvedDeco};
use crate::word_highlight::HighlightKind;
use crate::hover::{HoverAnchor, HoverContent, HoverDiagnostic, extract_hover_contents, hover_supported};
use crate::lsp::{DocId, LanguageServersGlobal};
use crate::references::{GotoKind, Request, found};
use crate::scale::ui_scale;
use crate::settings::HoverSettings;
use edoctsur_editor::{Command, Selection, brackets_in, col_len, col_to_byte, indent_guides, matching_bracket, word_at};
use lsp_types::{Diagnostic, DiagnosticSeverity, DiagnosticTag};
use edoctsur_syntax::{FontStyle, TokenStyle};
use edoctsur_text::{Position, Range as TextRange};
use edoctsur_theme::{Rgba, ThemeKind};
use gpui::{
    AnyElement, App, Bounds, ContentMask, Context, DispatchPhase, ElementInputHandler, FontWeight, Hsla, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit,
    ParentElement, ScrollEvent, ShapedLine, StrikethroughStyle, Styled, StyledImage, TextAlign, TextRun, UnderlineStyle, Window, div, fill, img, point, px, quad, size,
};
use std::ops::Range;

/// One colour, no styles: line numbers, whitespace marks and measuring.
pub(super) fn shape(window: &Window, font: &EditorFont, text: &str, color: Hsla) -> ShapedLine {
    let one = Run { len: text.len(), style: TokenStyle { foreground: Rgba { r: 0, g: 0, b: 0, a: 255 }, font_style: FontStyle::NONE }, marked: false };
    let runs: Vec<TextRun> = (!text.is_empty()).then(|| TextRun { color, ..text_run(font, &one) }).into_iter().collect();
    window.text_system().shape_line(text.to_string().into(), px(font.size), &runs, None)
}

/// Bold, italic, underline and strikethrough come from the token style; composition text is underlined.
fn text_run(font: &EditorFont, r: &Run) -> TextRun {
    let color = hsla(r.style.foreground);
    let has = |s| r.style.font_style.contains(s);
    let mut f = font.font.clone();
    if has(FontStyle::BOLD) {
        f.weight = FontWeight::BOLD;
    }
    if has(FontStyle::ITALIC) {
        f.style = gpui::FontStyle::Italic;
    }
    TextRun {
        len: r.len,
        font: f,
        color,
        background_color: None,
        underline: (r.marked || has(FontStyle::UNDERLINE)).then(|| UnderlineStyle { thickness: px(1.0), color: Some(color), wavy: false }),
        strikethrough: has(FontStyle::STRIKETHROUGH).then(|| StrikethroughStyle { thickness: px(1.0), color: Some(color) }),
    }
}

struct DiagPalette {
    error: Hsla,
    warning: Hsla,
    info: Hsla,
    link: Hsla,
    unnecessary_alpha: Option<f32>,
}

impl DiagPalette {
    fn from_app(cx: &App) -> Self {
        let theme = &cx.global::<ThemeGlobal>().0;
        let get = |k| hsla(theme.color(k).unwrap_or(Rgba { r: 255, g: 0, b: 255, a: 255 }));
        Self {
            error: get("editorError.foreground"),
            warning: get("editorWarning.foreground"),
            info: get("editorInfo.foreground"),
            link: get("editorLink.activeForeground"),
            unnecessary_alpha: theme.color("editorUnnecessaryCode.opacity").map(|c| c.a as f32 / 255.0),
        }
    }
}

struct LineDiag {
    bytes: Range<usize>,
    squiggle: Option<(u8, Hsla)>,
    unnecessary: bool,
    deprecated: bool,
    link: bool,
}

/// Which line is being styled: its number, the document's line count, and the columns of the ctrl+hover link on it.
struct LineInfo {
    line: u32,
    count: u32,
    link: Option<Range<u32>>,
}

/// Shapes a decoration `before`/`after` injected text attachment without touching model text.
fn shape_inject(window: &Window, font: &EditorFont, inj: &Inject, default_fg: Hsla) -> ShapedLine {
    let mut f = font.font.clone();
    if let Some(style) = inj.font_style {
        f.style = style;
    }
    if let Some(weight) = inj.font_weight {
        f.weight = weight;
    }
    let color = inj.color.unwrap_or(default_fg);
    let mut underline = None;
    let mut strikethrough = None;
    if let Some(td) = inj.text_decoration
        && !td.none
    {
        let td_color = td.color.unwrap_or(color);
        if td.underline {
            underline = Some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(td_color),
                wavy: td.wavy,
            });
        }
        if td.line_through {
            strikethrough = Some(StrikethroughStyle {
                thickness: px(1.0),
                color: Some(td_color),
            });
        }
    }
    let run = TextRun {
        len: inj.text.len(),
        font: f,
        color,
        background_color: None,
        underline,
        strikethrough,
    };
    window
        .text_system()
        .shape_line(inj.text.clone().into(), px(font.size), &[run], None)
}

struct LineDecoRun<'a> {
    bytes: Range<usize>,
    deco: &'a ResolvedDeco,
}

#[allow(clippy::too_many_arguments)]
fn apply_diagnostics(
    font: &EditorFont,
    runs: &[Run],
    text: &str,
    display: &Display,
    line_info: LineInfo,
    diags: &[Diagnostic],
    decos: &[ResolvedDeco],
    palette: &DiagPalette,
) -> Vec<TextRun> {
    let LineInfo { line, count: line_count, link } = line_info;
    let mut active = Vec::new();
    for d in diags {
        let Some(cols) = clamp_diagnostic_range_on_line(d.range, line, line_count, text) else {
            continue;
        };
        let b0 = display.to_display(col_to_byte(text, cols.start));
        let b1 = display.to_display(col_to_byte(text, cols.end));
        if b0 >= b1 {
            continue;
        }
        let squiggle = match d.severity {
            None | Some(DiagnosticSeverity::ERROR) => Some((0, palette.error)),
            Some(DiagnosticSeverity::WARNING) => Some((1, palette.warning)),
            Some(DiagnosticSeverity::INFORMATION) => Some((2, palette.info)),
            // shortcut: Hint diagnostics draw no squiggle (VS Code draws 2px dotted hint underlines); add when hint styling is needed.
            Some(DiagnosticSeverity::HINT) | Some(_) => None,
        };
        let unnecessary = d
            .tags
            .as_ref()
            .is_some_and(|t| t.contains(&DiagnosticTag::UNNECESSARY));
        let deprecated = d
            .tags
            .as_ref()
            .is_some_and(|t| t.contains(&DiagnosticTag::DEPRECATED));
        if squiggle.is_some() || unnecessary || deprecated {
            active.push(LineDiag {
                bytes: b0..b1,
                squiggle,
                unnecessary,
                deprecated,
                link: false,
            });
        }
    }
    if let Some(cols) = link {
        let (b0, b1) = (display.to_display(col_to_byte(text, cols.start)), display.to_display(col_to_byte(text, cols.end)));
        if b0 < b1 {
            active.push(LineDiag { bytes: b0..b1, squiggle: None, unnecessary: false, deprecated: false, link: true });
        }
    }

    let mut deco_runs: Vec<LineDecoRun<'_>> = Vec::new();
    for deco in decos {
        let has_inline_style = (!deco.whole_line && deco.background.is_some())
            || deco.color.is_some()
            || deco.font_style.is_some()
            || deco.font_weight.is_some()
            || deco.text_decoration.is_some()
            || deco.opacity.is_some();
        if !has_inline_style {
            continue;
        }
        let b0 = display.to_display(col_to_byte(text, deco.cols.start));
        let b1 = display.to_display(col_to_byte(text, deco.cols.end));
        if b0 < b1 {
            deco_runs.push(LineDecoRun { bytes: b0..b1, deco });
        }
    }

    if active.is_empty() && deco_runs.is_empty() {
        return runs.iter().map(|r| text_run(font, r)).collect();
    }

    let mut run_starts = Vec::with_capacity(runs.len() + 1);
    let mut off = 0;
    for r in runs {
        run_starts.push(off);
        off += r.len;
    }
    let mut cuts = run_starts.clone();
    cuts.push(off);
    for d in &active {
        cuts.push(d.bytes.start.min(off));
        cuts.push(d.bytes.end.min(off));
    }
    for dr in &deco_runs {
        cuts.push(dr.bytes.start.min(off));
        cuts.push(dr.bytes.end.min(off));
    }
    cuts.sort_unstable();
    cuts.dedup();

    cuts.windows(2)
        .filter(|w| w[0] < w[1])
        .map(|w| {
            let start = w[0];
            let run_idx = run_starts.partition_point(|s| *s <= start).saturating_sub(1);
            let run = &runs[run_idx];
            let mut tr = text_run(font, run);
            tr.len = w[1] - start;

            for dr in &deco_runs {
                if !dr.bytes.contains(&start) {
                    continue;
                }
                let d = dr.deco;
                if !d.whole_line && let Some(bg) = d.background {
                    tr.background_color = Some(bg);
                }
                if let Some(c) = d.color {
                    tr.color = c;
                }
                if let Some(op) = d.opacity {
                    tr.color.a *= op;
                }
                if let Some(style) = d.font_style {
                    tr.font.style = style;
                }
                if let Some(weight) = d.font_weight {
                    tr.font.weight = weight;
                }
                if let Some(td) = d.text_decoration {
                    if td.none {
                        tr.underline = None;
                        tr.strikethrough = None;
                    } else {
                        let td_col = td.color.unwrap_or(tr.color);
                        if td.underline {
                            tr.underline = Some(UnderlineStyle {
                                thickness: px(1.0),
                                color: Some(td_col),
                                wavy: td.wavy,
                            });
                        }
                        if td.line_through {
                            tr.strikethrough = Some(StrikethroughStyle {
                                thickness: px(1.0),
                                color: Some(td_col),
                            });
                        }
                    }
                }
            }

            let mut best_squiggle: Option<(u8, Hsla)> = None;
            let mut unnecessary = false;
            let mut deprecated = false;
            let mut link = false;
            for d in &active {
                if d.bytes.contains(&start) {
                    if let Some((rank, col)) = d.squiggle
                        && best_squiggle.is_none_or(|(best, _)| rank < best)
                    {
                        best_squiggle = Some((rank, col));
                    }
                    unnecessary |= d.unnecessary;
                    deprecated |= d.deprecated;
                    link |= d.link;
                }
            }
            if unnecessary && let Some(alpha) = palette.unnecessary_alpha {
                tr.color.a *= alpha;
            }
            if deprecated {
                tr.strikethrough = Some(StrikethroughStyle {
                    thickness: px(1.0),
                    color: Some(tr.color),
                });
            }
            if !run.marked && let Some((_, col)) = best_squiggle {
                tr.underline = Some(UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(col),
                    wavy: true,
                });
            }
            if link {
                tr.color = palette.link;
                tr.underline = Some(UnderlineStyle { thickness: px(1.0), color: Some(palette.link), wavy: false });
            }
            tr
        })
        .collect()
}

struct Shaped {
    line: u32,
    text: String,
    display: Display,
    shaped: ShapedLine,
    decos: Vec<ResolvedDeco>,
}

impl Shaped {
    /// x offset (px, unscrolled) of a UTF-16 column.
    fn x_at(&self, column: u32) -> f32 {
        f32::from(self.shaped.x_for_index(self.display.to_display(col_to_byte(&self.text, column))))
    }
}

impl EditorView {
    pub(super) fn paint(&mut self, b: Bounds<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let fg = color(cx, "editor.foreground");
        let font = self.font.clone();
        let line_h = font.line_height;
        let previous_bounds = self.bounds;
        let previous_scroll = self.scroll_y;
        self.bounds = b;
        let scale = ui_scale(cx);
        let scrollbar_w = scrollbar_width(scale);
        let digit_w = f32::from(shape(window, &font, "0", fg).width);
        let n = self.state.buffer.line_count();
        let gutter = gutter_width(n, digit_w, line_h, scale);
        self.gutter = gutter;
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        let view_w = (w - gutter - scrollbar_w).max(0.0);

        // Scrolling: vertical first (decides which lines exist), then horizontal from the shaped lines.
        let head = self.state.primary().head;
        match self.reveal {
            Reveal::None => {}
            Reveal::Minimal => {
                let top = self.line_top(head.line);
                if top < self.scroll_y {
                    self.scroll_y = top;
                } else if top + line_h > self.scroll_y + h {
                    self.scroll_y = top + line_h - h;
                }
            }
            Reveal::CenterIfOutside(range) => {
                let top = self.line_top(range.start.line);
                let bottom = self.line_top(range.end.line) + line_h;
                let fully_visible = top >= self.scroll_y && bottom <= self.scroll_y + h;
                if !fully_visible {
                    self.scroll_y = (top + bottom - h) * 0.5;
                }
            }
            Reveal::Center(range) => {
                let top = self.line_top(range.start.line);
                let bottom = self.line_top(range.end.line) + line_h;
                self.scroll_y = (top + bottom - h) * 0.5;
            }
            Reveal::AtTop(range) => {
                self.scroll_y = self.line_top(range.start.line);
            }
            Reveal::Marker => {
                let top = self.line_top(head.line);
                if top < self.scroll_y || top + line_h > self.scroll_y + h {
                    self.scroll_y = top - (h - line_h) * 0.5;
                }
                if let Some((under, height)) = self.zone() {
                    let line = self.line_top(under);
                    self.scroll_y = self.scroll_y.max((line + line_h + height - h).min(line));
                }
            }
        }
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll());
        if self.visible_range() != self.ext_last_visible {
            self.schedule_exthost_properties(cx);
        }
        let visible = self.lines_in_view(h);
        let (first, end) = (visible.start, visible.end);
        let tab = self.state.options.tab_size;
        // The zone is laid out in `render`, before this paint: draw again when what it sits on has moved.
        if self.marker.is_some() && (b != previous_bounds || self.scroll_y != previous_scroll) {
            let me = cx.entity();
            window.on_next_frame(move |_, cx| me.update(cx, |_, cx| cx.notify()));
        }

        // Syntax: feed the edits to the token cache, then tokenize to the last visible line within the frame budget.
        self.lang.sync_edits(&mut self.state.buffer);
        if !self.lang.tokenize(&self.state.buffer, end.saturating_sub(1)) {
            let me = cx.entity();
            window.on_next_frame(move |_, cx| me.update(cx, |_, cx| cx.notify()));
        }
        let (default_style, bracket_colors, unexpected) = {
            let theme = &cx.global::<ThemeGlobal>().0;
            let rgba = |key: &str| theme.color(key).unwrap_or(Rgba { r: 255, g: 0, b: 255, a: 255 });
            (
                TokenStyle { foreground: rgba("editor.foreground"), font_style: FontStyle::NONE },
                [1, 2, 3, 4, 5, 6].map(|i| rgba(&format!("editorBracketHighlight.foreground{i}"))),
                rgba("editorBracketHighlight.unexpectedBracket.foreground"),
            )
        };
        let palette = DiagPalette::from_app(cx);
        let diags: Vec<Diagnostic> = self
            .path
            .as_deref()
            .and_then(|p| cx.try_global::<LanguageServersGlobal>().map(|g| g.0.read(cx).diagnostics().for_path(p).to_vec()))
            .unwrap_or_default();
        let kinds = self.lang.kinds();
        let config = self.lang.config.clone();
        let brackets = config.as_deref().map(|c| brackets_in(&self.state.buffer, c, &kinds, first..end)).unwrap_or_default();
        let marked_cols = self.marked_ranges();
        let lines: Vec<Shaped> = (first..end)
            .map(|line| {
                let text = self.state.buffer.line(line);
                let display = Display::new(&text, tab);
                let br: Vec<(Range<u32>, Rgba)> = brackets
                    .iter()
                    .filter(|b| b.range.start.line == line && b.range.end.line == line)
                    .map(|b| (b.range.start.column..b.range.end.column, if b.unmatched { unexpected } else { bracket_colors[b.depth as usize % 6] }))
                    .collect();
                let mk: Vec<Range<u32>> = marked_cols.iter().filter(|(l, _)| *l == line).map(|(_, r)| r.clone()).collect();
                let runs = line_runs(&text, &display, self.lang.tokens(line), self.semantic.tokens_for_line(line), default_style, &br, &mk);
                let decos = decorations::resolved(self, line, cx);
                let text_runs = apply_diagnostics(&font, &runs, &text, &display, self.line_info(line, n), &diags, &decos, &palette);
                let shaped = window.text_system().shape_line(display.text.clone().into(), px(font.size), &text_runs, None);
                Shaped { line, text, display, shaped, decos }
            })
            .collect();
        let guides = indent_guides(&self.state.buffer, tab, config.as_deref().is_some_and(|c| c.off_side), first..end, head.line);
        let widest = lines
            .iter()
            .map(|l| {
                let mut w = f32::from(l.shaped.width);
                let mut after_end_x = w;
                for d in &l.decos {
                    if let Some(after) = &d.after {
                        // A whole-line decoration's after-text goes at the line end, as in VS Code.
                        let at_eol = d.whole_line || d.cols.end == col_len(&l.text);
                        let start_x = if at_eol { after_end_x } else { l.x_at(d.cols.end) };
                        let inj_w = f32::from(shape_inject(window, &font, after, fg).width);
                        let end_x = start_x + after.margin_left_px + inj_w;
                        if at_eol {
                            after_end_x = end_x;
                        }
                        w = w.max(end_x);
                    }
                }
                w
            })
            .fold(0.0, f32::max);
        if self.reveal != Reveal::None {
            if let Some(l) = lines.iter().find(|l| l.line == head.line) {
                let x = l.x_at(head.column);
                if x < self.scroll_x {
                    self.scroll_x = (x - 30.0 * scale).max(0.0);
                } else if x + 2.0 * scale > self.scroll_x + view_w {
                    self.scroll_x = x + 2.0 * scale - view_w + 30.0 * scale;
                }
            }
            self.reveal = Reveal::None;
        }
        self.scroll_x = self.scroll_x.clamp(0.0, (widest + 32.0 * scale - view_w).max(0.0));

        let focused = self.focus.is_focused(window);
        let sels: Vec<Selection> = self.state.selections().to_vec();
        let (origin, lh) = (b.origin, px(line_h));
        let content = Bounds::new(point(origin.x + px(gutter), origin.y), size(px(view_w), b.size.height));
        let text_x = origin.x + px(gutter - self.scroll_x);
        // Every painted line at its height, worked out once so the closure does not borrow the view.
        let tops: Vec<f32> = (first..end).map(|line| self.line_top(line)).collect();
        let scroll_y = self.scroll_y;
        let y_of = move |line: u32| origin.y + px(tops[(line - first) as usize] - scroll_y);
        let blink_on = (self.last_input.elapsed().as_millis() as u64 / BLINK_MS).is_multiple_of(2);
        // Code-OSS gives lineHighlightBackground no default: themes like Dark+ leave it unset and draw only the border.
        let (hl_bg, hl_border) = (rgba_or(cx, &["editor.lineHighlightBackground"]).map_or(gpui::transparent_black(), hsla), color(cx, "editor.lineHighlightBorder"));
        let sel_bg = color(cx, if focused { "editor.selectionBackground" } else { "editor.inactiveSelectionBackground" });
        let cursor = color(cx, "editorCursor.foreground");
        let (guide, guide_active, ws) = (color(cx, "editorIndentGuide.background1"), color(cx, "editorIndentGuide.activeBackground1"), color(cx, "editorWhitespace.foreground"));
        let (match_bg, match_border) = (color(cx, "editorBracketMatch.background"), color(cx, "editorBracketMatch.border"));
        let find_range_bg = rgba_or(cx, &["editor.findRangeHighlightBackground"]).map(hsla);
        let find_cur_bg = rgba_or(cx, &["editor.findMatchBackground"]).map(hsla);
        let find_cur_border = rgba_or(cx, &["editor.findMatchBorder"]).map(hsla);
        let find_hl_bg = rgba_or(cx, &["editor.findMatchHighlightBackground"]).map(hsla);
        let find_hl_border = rgba_or(cx, &["editor.findMatchHighlightBorder"]).map(hsla);
        let (find_matches, find_current, find_in_sel) = match self.find.as_ref() {
            Some(f) => (f.state.matches.clone(), f.state.current, f.state.in_selection.clone().unwrap_or_default()),
            None => (Vec::new(), None, Vec::new()),
        };
        let matches: Vec<(TextRange, TextRange)> = config
            .as_deref()
            .map(|c| sels.iter().filter(|s| s.is_empty() && (first..end).contains(&s.head.line)).filter_map(|s| matching_bracket(&self.state.buffer, c, &kinds, s.head)).collect())
            .unwrap_or_default();
        let (dot, arrow) = (shape(window, &font, "\u{b7}", ws), shape(window, &font, "\u{2192}", ws));

        // Indexed by `HighlightKind`: background, border, overview ruler mark.
        let highlight_colors = [HighlightKind::Text, HighlightKind::Read, HighlightKind::Write].map(|kind| {
            let part = kind.theme_part();
            let get = |key: String| rgba_or(cx, &[&key]).map(hsla);
            (
                get(format!("editor.wordHighlight{part}Background")),
                get(format!("editor.wordHighlight{part}Border")),
                get(format!("editorOverviewRuler.wordHighlight{part}Foreground")),
            )
        });
        // Code-OSS dots the border in high contrast themes; dashed is the closest here.
        let high_contrast = matches!(cx.global::<ThemeGlobal>().0.kind, ThemeKind::HcDark | ThemeKind::HcLight);
        let highlight_border = if high_contrast { gpui::BorderStyle::Dashed } else { gpui::BorderStyle::Solid };

        window.handle_input(&self.focus, ElementInputHandler::new(b, cx.entity()), cx);
        window.with_content_mask(Some(ContentMask { bounds: content }), |window| {
            for l in &lines {
                let y = y_of(l.line);
                for d in &l.decos {
                    if d.whole_line && let Some(bg) = d.background {
                        let row = Bounds::new(point(content.origin.x, y), size(px(view_w), lh));
                        window.paint_quad(fill(row, bg));
                    }
                }
                if sels.iter().any(|s| s.is_empty() && s.head.line == l.line) {
                    let row = Bounds::new(point(content.origin.x, y), size(px(view_w), lh));
                    window.paint_quad(fill(row, hl_bg));
                    window.paint_quad(quad(row, 0.0, gpui::transparent_black(), 2.0 * scale, hl_border, gpui::BorderStyle::Solid));
                }
                for s in sels.iter().filter(|s| !s.is_empty() && s.start().line <= l.line && l.line <= s.end().line) {
                    let from = if l.line == s.start().line { l.x_at(s.start().column) } else { 0.0 };
                    let mut to = if l.line == s.end().line { l.x_at(s.end().column) } else { l.x_at(col_len(&l.text)) };
                    if l.line < s.end().line {
                        to += digit_w; // the selected line break
                    }
                    window.paint_quad(fill(Bounds::new(point(text_x + px(from), y), size(px(to - from), lh)), sel_bg));
                }
                if let Some(g) = guides.get((l.line - first) as usize) {
                    for level in 0..g.levels {
                        let x = text_x + px(level as f32 * tab as f32 * digit_w);
                        window.paint_quad(fill(Bounds::new(point(x, y), size(px(1.0), lh)), if g.active == Some(level) { guide_active } else { guide }));
                    }
                }
                for (r, kind) in self.highlights.items.iter().filter(|(r, _)| r.start.line == l.line) {
                    let (x0, x1) = (l.x_at(r.start.column), l.x_at(r.end.column));
                    let rect = Bounds::new(point(text_x + px(x0), y), size(px(x1 - x0), lh));
                    let (bg, border, _) = highlight_colors[*kind as usize];
                    if let Some(bg) = bg {
                        window.paint_quad(fill(rect, bg));
                    }
                    if let Some(border) = border {
                        window.paint_quad(quad(rect, 0.0, gpui::transparent_black(), 1.0, border, highlight_border));
                    }
                }
                if let Some(bg) = find_range_bg {
                    for r in find_in_sel.iter().filter(|r| r.start.line <= l.line && l.line <= r.end.line) {
                        let from = if l.line == r.start.line { l.x_at(r.start.column) } else { 0.0 };
                        let mut to = if l.line == r.end.line { l.x_at(r.end.column) } else { l.x_at(col_len(&l.text)) };
                        if l.line < r.end.line {
                            to += digit_w;
                        }
                        window.paint_quad(fill(Bounds::new(point(text_x + px(from), y), size(px(to - from), lh)), bg));
                    }
                }
                for (idx, r) in find_matches.iter().enumerate().filter(|(_, r)| r.start.line <= l.line && l.line <= r.end.line) {
                    let from = if l.line == r.start.line { l.x_at(r.start.column) } else { 0.0 };
                    let to = if l.line == r.end.line { l.x_at(r.end.column) } else { l.x_at(col_len(&l.text)) };
                    let rect = Bounds::new(point(text_x + px(from), y), size(px(to - from), lh));
                    let (bg, border) = if Some(idx) == find_current { (find_cur_bg, find_cur_border) } else { (find_hl_bg, find_hl_border) };
                    if let Some(bc) = border {
                        window.paint_quad(quad(rect, 0.0, bg.unwrap_or_else(gpui::transparent_black), 1.0, bc, gpui::BorderStyle::Solid));
                    } else if let Some(bg) = bg {
                        window.paint_quad(fill(rect, bg));
                    }
                }
                for r in matches.iter().flat_map(|(a, b)| [a, b]).filter(|r| r.start.line == l.line && r.end.line == l.line) {
                    let (x0, x1) = (l.x_at(r.start.column), l.x_at(r.end.column));
                    window.paint_quad(quad(Bounds::new(point(text_x + px(x0), y), size(px(x1 - x0), lh)), 0.0, match_bg, 1.0, match_border, gpui::BorderStyle::Solid));
                }
                // Inline decoration backgrounds live in the text runs; gpui paints them only on request.
                let _ = l.shaped.paint_background(point(text_x, y), lh, TextAlign::Left, None, window, cx);
                for d in &l.decos {
                    if let Some(border) = d.border {
                        let rect = if d.whole_line {
                            Bounds::new(point(content.origin.x, y), size(px(view_w), lh))
                        } else {
                            let (x0, x1) = (l.x_at(d.cols.start), l.x_at(d.cols.end));
                            Bounds::new(point(text_x + px(x0), y), size(px((x1 - x0).max(0.0)), lh))
                        };
                        if f32::from(rect.size.width) > 0.0 {
                            window.paint_quad(quad(rect, border.radius, gpui::transparent_black(), border.width, border.color, gpui::BorderStyle::Solid));
                        }
                    }
                }
                let _ = l.shaped.paint(point(text_x, y), lh, TextAlign::Left, None, window, cx);
                let line_cols = col_len(&l.text);
                let mut after_eol_x = f32::from(l.shaped.width);
                for d in &l.decos {
                    if let Some(before) = &d.before {
                        let shaped_inj = shape_inject(window, &font, before, fg);
                        let start = if d.whole_line { 0.0 } else { l.x_at(d.cols.start) };
                        let x = text_x + px(start + before.margin_left_px);
                        if let Some(bg) = before.background {
                            window.paint_quad(fill(Bounds::new(point(x, y), size(shaped_inj.width, lh)), bg));
                        }
                        let _ = shaped_inj.paint(point(x, y), lh, TextAlign::Left, None, window, cx);
                    }
                    if let Some(after) = &d.after {
                        let shaped_inj = shape_inject(window, &font, after, fg);
                        let at_eol = d.whole_line || d.cols.end == line_cols;
                        let base_x = if at_eol { after_eol_x } else { l.x_at(d.cols.end) };
                        let x_px = base_x + after.margin_left_px;
                        let x = text_x + px(x_px);
                        if let Some(bg) = after.background {
                            window.paint_quad(fill(Bounds::new(point(x, y), size(shaped_inj.width, lh)), bg));
                        }
                        let _ = shaped_inj.paint(point(x, y), lh, TextAlign::Left, None, window, cx);
                        if at_eol {
                            after_eol_x = x_px + f32::from(shaped_inj.width);
                        }
                    }
                }
                // renderWhitespace "selection": spaces and tabs inside a selection
                for s in sels.iter().filter(|s| !s.is_empty() && s.start().line <= l.line && l.line <= s.end().line) {
                    let from = if l.line == s.start().line { s.start().column } else { 0 };
                    let to = if l.line == s.end().line { s.end().column } else { u32::MAX };
                    let mut col = 0;
                    for (byte, c) in l.text.char_indices() {
                        if col >= to {
                            break;
                        }
                        if col >= from && (c == ' ' || c == '\t') {
                            let x = f32::from(l.shaped.x_for_index(l.display.to_display(byte)));
                            let _ = (if c == ' ' { &dot } else { &arrow }).paint(point(text_x + px(x), y), lh, TextAlign::Left, None, window, cx);
                        }
                        col += c.len_utf16() as u32;
                    }
                }
                if focused && blink_on {
                    for s in sels.iter().filter(|s| s.head.line == l.line) {
                        window.paint_quad(fill(Bounds::new(point(text_x + px(l.x_at(s.head.column)), y), size(px(2.0 * scale), lh)), cursor));
                    }
                }
            }
        });

        // Line numbers, right-aligned in their column after the glyph margin.
        let numbers_right = origin.x + px(line_h + line_numbers_width(n, digit_w));
        for l in &lines {
            let active = l.line == head.line;
            let num = shape(window, &font, &(l.line + 1).to_string(), color(cx, if active { "editorLineNumber.activeForeground" } else { "editorLineNumber.foreground" }));
            let _ = num.paint(point(numbers_right - num.width, y_of(l.line)), lh, TextAlign::Left, None, window, cx);
        }

        // The light bulb: over the text where there is room, else in the glyph margin of the cursor's line.
        let mut bulb_bounds = None;
        if let Some(bulb) = self.code_actions.bulb
            && bulb.line < n
        {
            let text = |line: u32| self.state.buffer.line(line);
            let has_glyph = decorations::resolved(self, bulb.line, cx).iter().any(|d| d.gutter_icon.is_some());
            let space_width = f32::from(shape(window, &font, " ", fg).width) / scale;
            // No folding yet, so no line is ever folded.
            let folded = |_| false;
            let doc = BulbLines { count: n, text: &text, folded: &folded };
            let column = self.state.primary().head.column;
            let icon_size = (16.0 * scale).min(line_h);
            // (rect, offset of the glyph inside it)
            let spot = match bulb_place(&doc, bulb.line, column, tab, space_width, has_glyph) {
                BulbPlace::Gutter => {
                    let line = self.state.primary().start().line;
                    (first..end).contains(&line).then(|| {
                        (Bounds::new(point(origin.x, y_of(line)), size(px(line_h), lh)), px((line_h - icon_size) * 0.5))
                    })
                }
                BulbPlace::At { line, column } => lines.iter().find(|l| l.line == line).map(|l| {
                    let at = point(text_x + px(l.x_at(column)), y_of(line));
                    (Bounds::new(at, size(px(icon_size), px(icon_size))), px(0.0))
                }),
                BulbPlace::Hidden => None,
            };
            let (name, bulb_fg) = match bulb.kind {
                BulbKind::QuickFix => ("lightbulb", color(cx, "editorLightBulb.foreground")),
                BulbKind::AutoFix => (
                    "lightbulb-autofix",
                    color_or(cx, &["editorLightBulbAutoFix.foreground", "editorLightBulb.foreground"]),
                ),
            };
            if let Some((rect, offset)) = spot
                && let Some(ch) = crate::icons::codepoint(name)
            {
                bulb_bounds = Some(rect);
                const LEAD: &str = "\u{200b}";
                let glyph = ch.to_string();
                let run = |len: usize, family: gpui::SharedString| TextRun {
                    len,
                    font: gpui::Font {
                        family,
                        features: Default::default(),
                        weight: FontWeight::NORMAL,
                        style: gpui::FontStyle::Normal,
                        fallbacks: None,
                    },
                    color: bulb_fg,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let runs = [run(LEAD.len(), "Segoe UI".into()), run(glyph.len(), "codicon".into())];
                let shaped = window.text_system().shape_line(format!("{LEAD}{glyph}").into(), px(icon_size), &runs, None);
                window.with_content_mask(Some(ContentMask { bounds: b }), |window| {
                    let _ = shaped.paint(point(rect.origin.x + offset, rect.origin.y + offset), px(icon_size), TextAlign::Left, None, window, cx);
                });
            }
        }
        self.code_actions.bulb_bounds = bulb_bounds;

        // Overview ruler, under the slider: the centre of Code-OSS's three lanes (1 px, then 4 | 5 | 4).
        let scroll_height = self.max_scroll() + h;
        for (r, kind) in &self.highlights.items {
            let Some(mark) = highlight_colors[*kind as usize].2 else { continue };
            let top = self.line_top(r.start.line);
            let (y1, y2) = (top * h / scroll_height, (top + line_h) * h / scroll_height);
            let half = ((y2 - y1) / 2.0).max(2.0 * scale);
            let center = ((y1 + y2) / 2.0).clamp(half, (h - half).max(half));
            let at = point(b.right() - px(scrollbar_w - 5.0 * scale), origin.y + px(center - half));
            window.paint_quad(fill(Bounds::new(at, size(px(5.0 * scale), px(half * 2.0))), mark));
        }

        if let Some(slider) = self.slider_bounds(scale) {
            let key = match (&self.drag, self.slider_hover) {
                (Some(Drag::Slider(_)), _) => "scrollbarSlider.activeBackground",
                (_, true) => "scrollbarSlider.hoverBackground",
                _ => "scrollbarSlider.background",
            };
            window.paint_quad(quad(slider, scrollbar_slider_radius(scale), color(cx, key), 0.0, gpui::transparent_black(), gpui::BorderStyle::Solid));
        }

        self.listen_mouse(b, window, cx);
        if let Some(t) = self.input_at.take() {
            eprintln!("edoctsur: input to end of paint {:.2} ms", t.elapsed().as_secs_f64() * 1000.0);
        }
    }

    /// Renders decoration `gutterIconPath` overlays in the glyph margin for visible lines.
    pub(super) fn render_gutter_icons(&self, cx: &App) -> Vec<AnyElement> {
        if self.decorations.is_empty() {
            return Vec::new();
        }
        let line_h = self.font.line_height.max(1.0);
        let h = f32::from(self.bounds.size.height);
        let visible = self.lines_in_view(h);
        let (first, end) = (visible.start, if h > 0.0 { visible.end } else { self.state.buffer.line_count() });
        let mut out = Vec::new();
        for line in first..end {
            let decos = decorations::resolved(self, line, cx);
            if let Some(d) = decos.into_iter().find(|d| d.gutter_icon.is_some())
                && let Some(path) = d.gutter_icon
            {
                let icon_size = glyph_icon_size(d.gutter_icon_size.as_deref(), line_h);
                let offset = (line_h - icon_size) * 0.5;
                let top = self.line_top(line) - self.scroll_y + offset;
                let fit = if d.gutter_icon_size.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("cover")) {
                    ObjectFit::Cover
                } else {
                    ObjectFit::Contain
                };
                out.push(
                    div()
                        .absolute()
                        .left(px(offset))
                        .top(px(top))
                        .w(px(icon_size))
                        .h(px(icon_size))
                        .child(img(path).w(px(icon_size)).h(px(icon_size)).object_fit(fit))
                        .into_any_element(),
                );
            }
        }
        out
    }

    /// The IME composition on every cursor's line (UTF-16 columns): all cursors compose the same text.
    fn marked_ranges(&self) -> Vec<(u32, Range<u32>)> {
        let Some(m) = self.marked else { return vec![] };
        let sels = self.state.selections();
        if sels.len() < 2 {
            return vec![(m.start.line, m.start.column..m.end.column)];
        }
        let len = m.end.column - m.start.column;
        sels.iter().map(|s| (s.head.line, s.head.column.saturating_sub(len)..s.head.column)).collect()
    }

    fn listen_mouse(&self, b: Bounds<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let line_h = self.font.line_height;
        let me = cx.entity();
        window.on_mouse_event({
            let me = me.clone();
            move |ev: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left && b.contains(&ev.position) {
                    me.update(cx, |v, cx| {
                        if !v.hover.contains_point(ev.position) && !v.zone_contains(ev.position, cx) {
                            v.mouse_down(ev, window, cx);
                        }
                    });
                }
            }
        });
        window.on_mouse_event({
            let me = me.clone();
            move |ev: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    me.update(cx, |v, cx| v.mouse_move(ev, window, cx));
                }
            }
        });
        window.on_mouse_event({
            let me = me.clone();
            move |ev: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
                    me.update(cx, |v, cx| {
                        if v.drag.take().is_some() {
                            cx.notify();
                        }
                    });
                }
            }
        });
        window.on_mouse_event(move |ev: &ScrollEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && b.contains(&ev.position) {
                let d = ev.delta.pixel_delta(px(line_h));
                // wheel up is positive; the system's lines-per-notch setting (3 by default) is already in the delta
                me.update(cx, |v, cx| {
                    if !v.hover.contains_point(ev.position) && !v.zone_contains(ev.position, cx) {
                        v.scroll_by(-f32::from(d.x), -f32::from(d.y), cx);
                    }
                });
            }
        });
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.hover.hide(cx);
        self.suggest_close(cx);
        self.hints_close(cx);
        self.rename_close(cx);
        window.focus(&self.focus, cx);
        if self.code_actions.bulb_bounds.is_some_and(|r| r.contains(&ev.position)) {
            self.code_actions_open(cx);
            return;
        }
        self.code_actions_close_menu(cx);
        let b = self.bounds;
        if f32::from(ev.position.x - b.origin.x) >= f32::from(b.size.width) - scrollbar_width(ui_scale(cx)) {
            self.scrollbar_down(f32::from(ev.position.y - b.origin.y), cx);
            return;
        }
        self.marked = None;
        let pos = self.position_at(ev.position, window);
        let st = &mut self.state;
        let anchor = match ev.click_count {
            1 if ev.modifiers.alt => {
                let mut all = vec![Selection::caret(pos)];
                all.extend_from_slice(st.selections());
                st.exec(Command::SetCursors(all));
                self.last_input = std::time::Instant::now();
                cx.notify();
                return;
            }
            1 if ev.modifiers.secondary(cx) => {
                self.link = None;
                self.go_to(GotoKind::Definition, pos, cx);
                return;
            }
            1 if ev.modifiers.shift => st.primary().anchor,
            1 => pos,
            2 => {
                let line = st.buffer.line(pos.line);
                let (a, z) = word_at(&line, pos.column, &st.options.word_separators).unwrap_or((pos.column, pos.column));
                self.drag = Some(Drag::Text(Position { line: pos.line, column: a }));
                self.select_to(Position { line: pos.line, column: a }, Position { line: pos.line, column: z }, cx);
                return;
            }
            _ => {
                let a = Position { line: pos.line, column: 0 };
                let z = if pos.line + 1 < st.buffer.line_count() { Position { line: pos.line + 1, column: 0 } } else { Position { line: pos.line, column: st.buffer.line_len(pos.line) } };
                self.drag = Some(Drag::Text(a));
                self.select_to(a, z, cx);
                return;
            }
        };
        self.drag = Some(Drag::Text(anchor));
        self.select_to(anchor, pos, cx);
    }

    fn scrollbar_down(&mut self, y: f32, cx: &mut Context<Self>) {
        let Some((track, top, len)) = self.slider(ui_scale(cx)) else { return };
        if y >= top && y <= top + len {
            self.drag = Some(Drag::Slider(y - top));
        } else {
            // a click on the track pages towards it
            self.scroll_by(0.0, if y < top { -track } else { track }, cx);
        }
    }

    fn mouse_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let b = self.bounds;
        let y = f32::from(ev.position.y - b.origin.y);
        if ev.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
        }
        match self.drag {
            Some(Drag::Text(anchor)) => {
                // dragging past an edge scrolls
                let over = if y < 0.0 { y } else { (y - f32::from(b.size.height)).max(0.0) };
                if over != 0.0 {
                    self.scroll_by(0.0, over / 2.0, cx);
                }
                let head = self.position_at(ev.position, window);
                self.select_to(anchor, head, cx);
            }
            Some(Drag::Slider(grab)) => {
                if let Some((track, _, len)) = self.slider(ui_scale(cx)) {
                    let top = (y - grab).clamp(0.0, track - len);
                    self.scroll_y = top / (track - len).max(1.0) * self.max_scroll();
                    cx.notify();
                }
            }
            Some(Drag::Zone { y: from, lines }) => self.marker_sash_drag(f32::from(ev.position.y), from, lines, cx),
            None => {
                let scale = ui_scale(cx);
                let over = self.slider_bounds(scale).is_some_and(|r| r.contains(&ev.position));
                if over != self.slider_hover {
                    self.slider_hover = over;
                    cx.notify();
                }
                if ev.modifiers.secondary(cx) {
                    self.update_link(ev.position, window, cx);
                } else {
                    self.clear_link(cx);
                }
                self.update_hover_on_move(ev.position, window, cx);
            }
        }
    }

    fn hover_anchor_at(&self, p: gpui::Point<gpui::Pixels>, window: &Window, scale: f32) -> Option<HoverAnchor> {
        let b = self.bounds;
        let scrollbar_w = scrollbar_width(scale);
        let rel_x = f32::from(p.x - b.origin.x);
        let rel_y = f32::from(p.y - b.origin.y);
        if rel_x < self.gutter
            || rel_x >= f32::from(b.size.width) - scrollbar_w
            || rel_y < 0.0
            || rel_y >= f32::from(b.size.height)
        {
            return None;
        }
        let line_h = self.font.line_height;
        let y_doc = rel_y + self.scroll_y;
        if y_doc < 0.0 {
            return None;
        }
        let line = self.line_at(y_doc);
        // Inside the zone is nobody's text.
        if y_doc >= self.line_top(line) + line_h || line >= self.state.buffer.line_count() {
            return None;
        }
        let text = self.state.buffer.line(line);
        if text.is_empty() {
            return None;
        }
        let x_line = rel_x - self.gutter + self.scroll_x;
        if x_line < 0.0 {
            return None;
        }
        let d = Display::new(&text, self.state.options.tab_size);
        let shaped = shape(window, &self.font, &d.text, gpui::transparent_black());
        if x_line > f32::from(shaped.width) {
            return None;
        }
        let disp_idx = shaped
            .index_for_x(px(x_line))
            .unwrap_or_else(|| shaped.closest_index_for_x(px(x_line)));
        let orig = d.to_orig(disp_idx);
        let line_cols = col_len(&text);
        let col = col_len(&text[..orig]).min(line_cols);
        let (col_start, col_end) = word_at(&text, col, &self.state.options.word_separators)
            .filter(|(a, z)| a < z)
            .unwrap_or((col, (col + 1).min(line_cols)));
        let word_x = f32::from(shaped.x_for_index(d.to_display(col_to_byte(&text, col_start))));
        Some(HoverAnchor {
            position: Position { line, column: col },
            col_start,
            col_end,
            left: self.gutter + word_x - self.scroll_x,
            top: self.line_top(line) - self.scroll_y,
            line_height: line_h,
        })
    }

    fn line_info(&self, line: u32, count: u32) -> LineInfo {
        LineInfo { line, count, link: self.link.as_ref().filter(|l| l.active && l.line == line).map(|l| l.cols.clone()) }
    }

    pub(super) fn clear_link(&mut self, cx: &mut Context<Self>) {
        if self.link.take().is_some_and(|l| l.active) {
            cx.notify();
        }
    }

    /// Ctrl held over a word: ask for its definition, and underline the word if there is one.
    fn update_link(&mut self, pos: gpui::Point<gpui::Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(anchor) = self.hover_anchor_at(pos, window, ui_scale(cx)) else { return self.clear_link(cx) };
        let (line, cols) = (anchor.position.line, anchor.col_start..anchor.col_end);
        if self.link.as_ref().is_some_and(|l| l.line == line && l.cols == cols) {
            return;
        }
        self.clear_link(cx);
        let Some(Request { stamp, reply }) = self.begin_goto(GotoKind::Definition, anchor.position, cx) else { return };
        let same = cols.clone();
        let task = cx.spawn(async move |this, cx| {
            let reply = reply.await;
            let _ = this.update(cx, |v, cx| {
                if found(&reply)
                    && v.is_current(stamp, cx)
                    && let Some(l) = v.link.as_mut().filter(|l| l.line == line && l.cols == same)
                {
                    l.active = true;
                    cx.notify();
                }
            });
        });
        self.link = Some(Link { line, cols, active: false, _task: task });
    }

    fn update_hover_on_move(&mut self, pos: gpui::Point<gpui::Pixels>, window: &Window, cx: &mut Context<Self>) {
        if self.hover.contains_point(pos) {
            return;
        }
        let scale = ui_scale(cx);
        let Some(anchor) = self.hover_anchor_at(pos, window, scale) else {
            self.hover.hide(cx);
            return;
        };
        if self.hover.matches_active(&anchor) || self.hover.matches_pending(&anchor) {
            return;
        }
        self.schedule_hover(anchor, cx);
    }

    fn schedule_hover(&mut self, anchor: HoverAnchor, cx: &mut Context<Self>) {
        let generation = self.hover.start_pending(anchor.clone(), cx);
        let delay = std::time::Duration::from_millis(
            cx.try_global::<HoverSettings>().copied().unwrap_or_default().delay_ms,
        );
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let req = match this.update(cx, |v, cx| v.begin_hover_after_delay(generation, &anchor, cx)) {
                Ok(Some(r)) => r,
                _ => return,
            };
            let InFlightHover {
                mut lsp,
                mut ext,
                buf_version,
            } = req;
            let mut lsp_contents: Vec<HoverContent> = Vec::new();
            let mut ext_contents: Vec<HoverContent> = Vec::new();
            while lsp.is_some() || ext.is_some() {
                enum Next {
                    Lsp(
                        DocId,
                        i32,
                        Result<Option<lsp_types::Hover>, edoctsur_lsp::client::RpcError>,
                    ),
                    Ext(Vec<lsp_types::Hover>),
                }
                let next = std::future::poll_fn(|wcx| {
                    if let Some((doc, ver, pending)) = lsp.as_mut()
                        && let std::task::Poll::Ready(res) = std::pin::Pin::new(pending).poll(wcx)
                    {
                        let (doc, ver) = (*doc, *ver);
                        lsp = None;
                        return std::task::Poll::Ready(Next::Lsp(doc, ver, res));
                    }
                    if let Some(ext_task) = ext.as_mut()
                        && let std::task::Poll::Ready(hovers) = std::pin::Pin::new(ext_task).poll(wcx)
                    {
                        ext = None;
                        return std::task::Poll::Ready(Next::Ext(hovers));
                    }
                    std::task::Poll::Pending
                })
                .await;
                let lsp_check = match next {
                    Next::Lsp(doc, ver, reply) => {
                        if let Ok(Some(hover)) = reply {
                            lsp_contents = extract_hover_contents(&hover);
                        }
                        Some((doc, ver))
                    }
                    Next::Ext(hovers) => {
                        ext_contents = hovers
                            .iter()
                            .flat_map(extract_hover_contents)
                            .collect();
                        None
                    }
                };
                let mut merged = Vec::with_capacity(lsp_contents.len() + ext_contents.len());
                merged.extend(lsp_contents.iter().cloned());
                merged.extend(ext_contents.iter().cloned());
                let _ = this.update(cx, |v, cx| {
                    v.finish_hover_contents(generation, &anchor, lsp_check, buf_version, merged, cx);
                });
            }
        });
        self.hover.set_task(task);
    }

    fn diagnostics_at_pos(&self, pos: Position, cx: &App) -> Vec<HoverDiagnostic> {
        let Some(path) = self.path.as_deref() else {
            return Vec::new();
        };
        let Some(lsp) = cx.try_global::<LanguageServersGlobal>() else {
            return Vec::new();
        };
        lsp.0
            .read(cx)
            .diagnostics()
            .at(path, pos)
            .into_iter()
            .map(HoverDiagnostic::from_lsp)
            .collect()
    }

    fn decoration_hovers_at(&self, pos: Position) -> Vec<HoverContent> {
        self.decorations
            .hover_messages_at(pos)
            .into_iter()
            .map(HoverContent::Markdown)
            .collect()
    }

    fn begin_hover_after_delay(
        &mut self,
        generation: u64,
        anchor: &HoverAnchor,
        cx: &mut Context<Self>,
    ) -> Option<InFlightHover> {
        if self.hover.generation() != generation {
            return None;
        }
        let diagnostics = self.diagnostics_at_pos(anchor.position, cx);
        let deco_hovers = self.decoration_hovers_at(anchor.position);
        if !diagnostics.is_empty() || !deco_hovers.is_empty() {
            self.hover.show(anchor.clone(), diagnostics, deco_hovers, cx);
            self.hover_status_start(anchor.position, cx);
        }

        let lsp = self
            .lsp_doc
            .zip(self.path.as_deref())
            .and_then(|(doc, path)| {
                let lsp = cx.try_global::<LanguageServersGlobal>()?.0.clone();
                lsp.update(cx, |s, _| s.flush(doc));
                let (client, caps, lsp_version) = lsp.read(cx).server_for(doc)?;
                if !hover_supported(&caps) {
                    return None;
                }
                let params = lsp_types::HoverParams {
                    text_document_position_params: lsp_types::TextDocumentPositionParams {
                        text_document: lsp_types::TextDocumentIdentifier {
                            uri: edoctsur_lsp::uri::path_to_uri(path),
                        },
                        position: lsp_types::Position {
                            line: anchor.position.line,
                            character: anchor.position.column,
                        },
                    },
                    work_done_progress_params: Default::default(),
                };
                let pending = client.request::<lsp_types::request::HoverRequest>(params);
                Some((doc, lsp_version, pending))
            });

        let has_ext_hover = cx
            .try_global::<crate::exthost::ExtHostGlobal>()
            .is_some_and(|g| {
                let svc = g.0.read(cx);
                let scheme = self
                    .ext_doc
                    .uri
                    .get("scheme")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("file");
                svc.is_running()
                    && !svc
                        .providers()
                        .matching(
                            crate::exthost::languages::ProviderKind::Hover,
                            scheme,
                            self.path.as_deref(),
                            &self.ext_doc.lang,
                        )
                        .is_empty()
            });
        let ext = has_ext_hover
            .then(|| crate::exthost::languages::hover(&self.ext_doc, anchor.position, cx));

        if lsp.is_none() && ext.is_none() {
            return None;
        }
        Some(InFlightHover {
            lsp,
            ext,
            buf_version: self.state.buffer.version(),
        })
    }

    fn finish_hover_contents(
        &mut self,
        generation: u64,
        anchor: &HoverAnchor,
        lsp_check: Option<(DocId, i32)>,
        buf_version: u64,
        contents: Vec<HoverContent>,
        cx: &mut Context<Self>,
    ) {
        if self.hover.generation() != generation || self.state.buffer.version() != buf_version {
            return;
        }
        if let Some((doc, lsp_version)) = lsp_check {
            let current_lsp_version = cx
                .try_global::<LanguageServersGlobal>()
                .and_then(|g| g.0.read(cx).server_for(doc).map(|(_, _, v)| v));
            if current_lsp_version != Some(lsp_version) {
                return;
            }
        }
        let mut all = self.decoration_hovers_at(anchor.position);
        all.extend(contents);
        let contents = all;
        if contents.is_empty() {
            return;
        }
        let diagnostics = self.diagnostics_at_pos(anchor.position, cx);
        self.hover.show(anchor.clone(), diagnostics, contents, cx);
    }

    #[cfg(test)]
    pub(crate) fn line_text_runs(&self, line: u32, cx: &App) -> Vec<TextRun> {
        let n = self.state.buffer.line_count();
        let tab = self.state.options.tab_size;
        let (default_style, bracket_colors, unexpected) = {
            let theme = &cx.global::<ThemeGlobal>().0;
            let rgba = |key: &str| theme.color(key).unwrap_or(Rgba { r: 255, g: 0, b: 255, a: 255 });
            (
                TokenStyle { foreground: rgba("editor.foreground"), font_style: FontStyle::NONE },
                [1, 2, 3, 4, 5, 6].map(|i| rgba(&format!("editorBracketHighlight.foreground{i}"))),
                rgba("editorBracketHighlight.unexpectedBracket.foreground"),
            )
        };
        let palette = DiagPalette::from_app(cx);
        let diags: Vec<Diagnostic> = self
            .path
            .as_deref()
            .and_then(|p| cx.try_global::<LanguageServersGlobal>().map(|g| g.0.read(cx).diagnostics().for_path(p).to_vec()))
            .unwrap_or_default();
        let kinds = self.lang.kinds();
        let config = self.lang.config.clone();
        let brackets = config
            .as_deref()
            .map(|c| brackets_in(&self.state.buffer, c, &kinds, line..(line + 1).min(n)))
            .unwrap_or_default();
        let marked_cols = self.marked_ranges();
        let text = self.state.buffer.line(line);
        let display = Display::new(&text, tab);
        let br: Vec<(Range<u32>, Rgba)> = brackets
            .iter()
            .filter(|b| b.range.start.line == line && b.range.end.line == line)
            .map(|b| (b.range.start.column..b.range.end.column, if b.unmatched { unexpected } else { bracket_colors[b.depth as usize % 6] }))
            .collect();
        let mk: Vec<Range<u32>> = marked_cols.iter().filter(|(l, _)| *l == line).map(|(_, r)| r.clone()).collect();
        let runs = line_runs(&text, &display, self.lang.tokens(line), self.semantic.tokens_for_line(line), default_style, &br, &mk);
        let decos = decorations::resolved(self, line, cx);
        apply_diagnostics(&self.font, &runs, &text, &display, self.line_info(line, n), &diags, &decos, &palette)
    }
}

struct InFlightHover {
    lsp: Option<(DocId, i32, edoctsur_lsp::client::Pending<Option<lsp_types::Hover>>)>,
    ext: Option<gpui::Task<Vec<lsp_types::Hover>>>,
    buf_version: u64,
}

pub(crate) fn clamp_diagnostic_range_on_line(
    range: lsp_types::Range,
    line: u32,
    line_count: u32,
    text: &str,
) -> Option<Range<u32>> {
    if line_count == 0 {
        return None;
    }
    let a = (range.start.line, range.start.character);
    let b = (range.end.line, range.end.character);
    let (start, end) = if a <= b { (range.start, range.end) } else { (range.end, range.start) };

    let last = line_count - 1;
    let start_line = start.line.min(last);
    let end_line = end.line.min(last);
    if line < start_line || line > end_line {
        return None;
    }

    let len = col_len(text);
    if start_line == end_line {
        if len == 0 {
            return None;
        }
        let mut s = start.character.min(len);
        let mut e = end.character.max(start.character).min(len);
        if s == e {
            if s < len {
                let b = col_to_byte(text, s);
                let step = text[b..].chars().next().map_or(1, |c| c.len_utf16() as u32);
                e = (s + step).min(len);
            } else {
                let step = text.chars().next_back().map_or(1, |c| c.len_utf16() as u32);
                s = len.saturating_sub(step);
            }
        }
        Some(s..e)
    } else if line == start_line {
        let s = start.character.min(len);
        (s < len).then_some(s..len)
    } else if line == end_line {
        let e = end.character.min(len);
        (e > 0).then_some(0..e)
    } else {
        (len > 0).then_some(0..len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::test_support::{count_method, wait_until_vcx, with_syntax, write_script};
    use crate::lsp::{LanguageServers, LanguageServersGlobal};
    use edoctsur_editor::EditorState;
    use edoctsur_lsp::uri::path_to_uri;
    use gpui::{AppContext, TestAppContext};
    use lsp_types::{Position as LspPos, Range as LspRange};
    use serde_json::json;
    use std::fs;

    #[test]
    fn range_past_end_of_line_is_clamped_not_dropped() {
        let text = "let x = 1;";
        let r = LspRange::new(LspPos::new(0, 4), LspPos::new(0, 99));
        assert_eq!(clamp_diagnostic_range_on_line(r, 0, 1, text), Some(4..10));

        // Entirely past end of line clamps to the last character, never dropped.
        let past = LspRange::new(LspPos::new(0, 50), LspPos::new(0, 60));
        assert_eq!(clamp_diagnostic_range_on_line(past, 0, 1, text), Some(9..10));

        // Zero-width at end of line clamps to the last character.
        let eol = LspRange::new(LspPos::new(0, 10), LspPos::new(0, 10));
        assert_eq!(clamp_diagnostic_range_on_line(eol, 0, 1, text), Some(9..10));

        // Range past the last line of the document clamps to the last line.
        let past_doc = LspRange::new(LspPos::new(5, 0), LspPos::new(5, 3));
        assert_eq!(clamp_diagnostic_range_on_line(past_doc, 0, 1, text), Some(0..3));
    }

    #[gpui::test]
    fn squiggle_runs_carry_the_severity_colour(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let content = "let err = warn + info + hint + un + dep;\n";
        fs::write(&file, content).unwrap();
        let uri = path_to_uri(&file);

        let (cmd, log) = write_script(
            dir.path(),
            "diag.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"send": {
                    "jsonrpc": "2.0",
                    "method": "textDocument/publishDiagnostics",
                    "params": {
                        "uri": uri.as_str(),
                        "diagnostics": [
                            {"range": {"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 7}}, "severity": 1, "message": "err"},
                            {"range": {"start": {"line": 0, "character": 10}, "end": {"line": 0, "character": 14}}, "severity": 2, "message": "warn"},
                            {"range": {"start": {"line": 0, "character": 17}, "end": {"line": 0, "character": 21}}, "severity": 3, "message": "info"},
                            {"range": {"start": {"line": 0, "character": 24}, "end": {"line": 0, "character": 28}}, "severity": 4, "message": "hint"},
                            {"range": {"start": {"line": 0, "character": 31}, "end": {"line": 0, "character": 33}}, "severity": 4, "tags": [1], "message": "unused"},
                            {"range": {"start": {"line": 0, "character": 36}, "end": {"line": 0, "character": 39}}, "severity": 4, "tags": [2], "message": "deprecated"}
                        ]
                    }
                }},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        wait_until_vcx(vcx, |vcx| {
            count_method(&log, "textDocument/didOpen") == 1
                && servers.read_with(vcx, |s, _| s.diagnostics().for_path(&file).len() == 6)
        });

        let (runs, err_c, warn_c, info_c, unnec_alpha) = view.read_with(vcx, |v, cx| {
            let runs = v.line_text_runs(0, cx);
            let theme = &cx.global::<ThemeGlobal>().0;
            let err_c = hsla(theme.color("editorError.foreground").unwrap());
            let warn_c = hsla(theme.color("editorWarning.foreground").unwrap());
            let info_c = hsla(theme.color("editorInfo.foreground").unwrap());
            let unnec_alpha = theme.color("editorUnnecessaryCode.opacity").map(|c| c.a as f32 / 255.0);
            (runs, err_c, warn_c, info_c, unnec_alpha)
        });

        let run_at = |byte_offset: usize| -> &TextRun {
            let mut pos = 0;
            for r in &runs {
                if byte_offset >= pos && byte_offset < pos + r.len {
                    return r;
                }
                pos += r.len;
            }
            panic!("no run at byte {byte_offset}; runs = {runs:?}");
        };

        // err at 4..7
        assert_eq!(
            run_at(4).underline,
            Some(UnderlineStyle { thickness: px(1.0), color: Some(err_c), wavy: true })
        );
        // warn at 10..14
        assert_eq!(
            run_at(10).underline,
            Some(UnderlineStyle { thickness: px(1.0), color: Some(warn_c), wavy: true })
        );
        // info at 17..21
        assert_eq!(
            run_at(17).underline,
            Some(UnderlineStyle { thickness: px(1.0), color: Some(info_c), wavy: true })
        );
        // hint at 24..28 draws nothing
        assert_eq!(run_at(24).underline, None);
        // unnecessary at 31..33 is dimmed by editorUnnecessaryCode.opacity
        if let Some(alpha) = unnec_alpha {
            assert!(run_at(31).color.a <= alpha + 0.02, "expected unnecessary alpha <= {alpha}, got {}", run_at(31).color.a);
        }
        // deprecated at 36..39 is struck through
        assert!(run_at(36).strikethrough.is_some());

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn background_paints_under_text(cx: &mut TestAppContext) {
        use crate::exthost::decorations::decode_fast_ranges;
        use crate::exthost::{ExtHostGlobal, ExtHostService};
        use edoctsur_exthost::host::StartError;

        with_syntax(cx);
        let svc = ExtHostService::with_starter(|_| Err(StartError::CodeOssNotFound));
        let eh = cx.new(|_| svc);
        cx.update(|cx| cx.set_global(ExtHostGlobal(eh.clone())));

        // "tiếng_việt   " -> "tiếng_việt" is 10 UTF-16 cols, plus 1 space = col 11, then 3 trailing spaces at cols 11..14.
        let line = "ti\u{1EBF}ng_vi\u{1EC7}t    \n";
        let buffer = edoctsur_text::Buffer::from_bytes(line.as_bytes()).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), None, cx));

        eh.update(vcx, |s, _| {
            s.decorations_mut().register(
                "TextEditorDecorationType1".into(),
                json!({ "backgroundColor": "rgba(255,0,0,0.3)" }),
            );
        });
        view.update(vcx, |v, cx| {
            let ranges = decode_fast_ranges(json!([1, 12, 1, 15]).as_array().unwrap());
            v.decorations.set("TextEditorDecorationType1".into(), ranges);
            cx.notify();
        });
        vcx.run_until_parked();

        let (runs, expected_bg, text) = view.read_with(vcx, |v, cx| {
            let runs = v.line_text_runs(0, cx);
            let bg = hsla(Rgba { r: 255, g: 0, b: 0, a: 77 });
            (runs, bg, v.state.buffer.line(0))
        });

        let b11 = col_to_byte(&text, 11);
        let b14 = col_to_byte(&text, 14);
        let run_at = |byte_offset: usize| -> &TextRun {
            let mut pos = 0;
            for r in &runs {
                if byte_offset >= pos && byte_offset < pos + r.len {
                    return r;
                }
                pos += r.len;
            }
            panic!("no run at byte {byte_offset}; runs = {runs:?}");
        };

        assert_eq!(run_at(0).background_color, None);
        for b in b11..b14 {
            assert_eq!(run_at(b).background_color, Some(expected_bg));
        }
    }

    #[gpui::test]
    fn after_text_is_injected_without_moving_model_columns(cx: &mut TestAppContext) {
        use crate::exthost::decorations::decode_decoration_options;
        use crate::exthost::{ExtHostGlobal, ExtHostService};
        use edoctsur_exthost::host::StartError;
        use gpui::Modifiers;

        with_syntax(cx);
        let svc = ExtHostService::with_starter(|_| Err(StartError::CodeOssNotFound));
        let eh = cx.new(|_| svc);
        cx.update(|cx| cx.set_global(ExtHostGlobal(eh.clone())));

        let buffer = edoctsur_text::Buffer::from_bytes(b"let x = 1;\n").unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), None, cx));
        vcx.run_until_parked();

        let xs_before: Vec<f32> = (0..=10)
            .map(|col| {
                vcx.update(|window, cx| {
                    view.read(cx).point_at(window, Position { line: 0, column: col }).0
                })
            })
            .collect();

        eh.update(vcx, |s, _| {
            s.decorations_mut().register(
                "ErrorLens".into(),
                json!({
                    "after": {
                        "contentText": " \u{2716} msg",
                        "color": "#ff4444",
                        "margin": "0 0 0 12px"
                    }
                }),
            );
        });
        view.update(vcx, |v, cx| {
            let ranges = decode_decoration_options(
                json!([{
                    "range": { "startLineNumber": 1, "startColumn": 1, "endLineNumber": 1, "endColumn": 11 }
                }])
                .as_array()
                .unwrap(),
            );
            v.decorations.set("ErrorLens".into(), ranges);
            cx.notify();
        });
        vcx.run_until_parked();

        // Resolved decoration carries the injected after text.
        let decos = view.read_with(vcx, |v, cx| decorations::resolved(v, 0, cx));
        assert_eq!(decos.len(), 1);
        assert_eq!(decos[0].after.as_ref().unwrap().text, " \u{2716} msg");

        // Every real column has the exact same x as without the decoration.
        let xs_after: Vec<f32> = (0..=10)
            .map(|col| {
                vcx.update(|window, cx| {
                    view.read(cx).point_at(window, Position { line: 0, column: col }).0
                })
            })
            .collect();
        assert_eq!(xs_before, xs_after);

        // Clicking well to the right of the real line end (over the injected after text)
        // still places the caret at end-of-line column 10.
        let click_pt = view.read_with(vcx, |v, _| {
            let b = v.editor_bounds();
            let lh = v.font_line_height();
            point(b.origin.x + px(xs_after[10] + 60.0), b.origin.y + px(lh * 0.5))
        });
        vcx.simulate_mouse_down(click_pt, MouseButton::Left, Modifiers::none());
        vcx.simulate_mouse_up(click_pt, MouseButton::Left, Modifiers::none());
        vcx.run_until_parked();

        let head = view.read_with(vcx, |v, _| v.state.primary().head);
        assert_eq!(head, Position { line: 0, column: 10 });
    }
}
