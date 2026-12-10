//! Integrated terminal instances and view in the bottom panel.
use crate::colors::{ThemeGlobal, color_or, hsla};
use crate::editor_view::EditorFont;
use crate::scale::ui_scale;
use crate::settings::{CursorStyle, TerminalSettings};
use edoctsur_terminal::{Color, Flags, Profile, Pty, PtyEvent, Screen};
use edoctsur_theme::{Rgba, Theme};
use gpui::{
    App, AsyncApp, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla,
    IntoElement, ParentElement, Render, StrikethroughStyle, Styled, TextAlign, TextRun,
    UnderlineStyle, WeakEntity, Window, canvas, div, fill, point, prelude::*, px, quad, size,
};
use std::path::PathBuf;

/// Code-OSS `terminal.css`: "All terminals have at least 20px left padding".
const LEFT_PADDING: f32 = 20.0;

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

/// Events emitted by a `TerminalView` to its owning `Workbench`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalEvent {
    Closed(u64),
}

/// One terminal instance: its screen buffer, optional live ConPTY process, and exit/error message.
pub struct TerminalInstance {
    pub id: u64,
    pub title: String,
    pub screen: Screen,
    pub pty: Option<Pty>,
    pub exit: Option<String>,
}

/// All open terminal instances in the workbench panel.
#[derive(Default)]
pub struct Terminals {
    pub list: Vec<Entity<TerminalView>>,
    pub active: usize,
}

/// View owning a `TerminalInstance`, pumping PTY output and painting the grid.
pub struct TerminalView {
    pub instance: TerminalInstance,
    focus: FocusHandle,
    settings: TerminalSettings,
    command_line: String,
    _reader: Option<gpui::Task<()>>,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    pub(crate) fn spawn(
        id: u64,
        profile: Option<Profile>,
        cwd: PathBuf,
        settings: &TerminalSettings,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_global::<TerminalSettings>(|this, cx| {
            this.settings = cx.global::<TerminalSettings>().clone();
            cx.notify();
        })
        .detach();

        let focus = cx.focus_handle();
        let screen = Screen::new(80, 24, settings.scrollback);

        let Some(profile) = profile else {
            return Self {
                instance: TerminalInstance {
                    id,
                    title: "Terminal".to_string(),
                    screen,
                    pty: None,
                    exit: Some(
                        "The terminal process failed to launch: A native exception occurred during launch (Cannot create process, error code: 2)."
                            .to_string(),
                    ),
                },
                focus,
                settings: settings.clone(),
                command_line: String::new(),
                _reader: None,
            };
        };

        let title = profile.name.clone();
        let command_line = format_command_line(&profile);

        if !cwd.is_dir() {
            let msg = format!(
                "The terminal process failed to launch: Invalid starting directory \"{}\", review your terminal.integrated.cwd setting.",
                cwd.display()
            );
            return Self {
                instance: TerminalInstance {
                    id,
                    title,
                    screen,
                    pty: None,
                    exit: Some(msg),
                },
                focus,
                settings: settings.clone(),
                command_line,
                _reader: None,
            };
        }

        match Pty::spawn(&profile, &cwd, screen.cols(), screen.rows()) {
            Ok((pty, rx)) => {
                let reader = cx.spawn(async move |this: WeakEntity<TerminalView>, cx: &mut AsyncApp| {
                    while let Ok(first) = rx.recv().await {
                        let mut chunks = Vec::new();
                        let mut exited: Option<Option<u32>> = None;
                        match first {
                            PtyEvent::Output(bytes) => chunks.push(bytes),
                            PtyEvent::Exited(code) => exited = Some(code),
                        }
                        while let Ok(ev) = rx.try_recv() {
                            match ev {
                                PtyEvent::Output(bytes) => chunks.push(bytes),
                                PtyEvent::Exited(code) => exited = Some(code),
                            }
                        }
                        let updated = this.update(cx, |view, cx| {
                            view.apply_pty_events(chunks, exited, cx);
                        });
                        if updated.is_err() || exited.is_some() {
                            break;
                        }
                    }
                });
                Self {
                    instance: TerminalInstance {
                        id,
                        title,
                        screen,
                        pty: Some(pty),
                        exit: None,
                    },
                    focus,
                    settings: settings.clone(),
                    command_line,
                    _reader: Some(reader),
                }
            }
            Err(err) => {
                let code = err.raw_os_error().unwrap_or(2);
                let msg = format!(
                    "The terminal process failed to launch: A native exception occurred during launch (Cannot create process, error code: {code})."
                );
                Self {
                    instance: TerminalInstance {
                        id,
                        title,
                        screen,
                        pty: None,
                        exit: Some(msg),
                    },
                    focus,
                    settings: settings.clone(),
                    command_line,
                    _reader: None,
                }
            }
        }
    }

    fn apply_pty_events(&mut self, chunks: Vec<Vec<u8>>, exited: Option<Option<u32>>, cx: &mut Context<Self>) {
        let mut changed = false;
        for bytes in chunks {
            if !bytes.is_empty() {
                self.instance.screen.advance(&bytes);
                changed = true;
            }
        }
        let responses = self.instance.screen.take_responses();
        if !responses.is_empty()
            && let Some(pty) = &self.instance.pty
        {
            let _ = pty.write(&responses);
        }
        if let Some(code_opt) = exited {
            self.instance.pty = None;
            if code_opt == Some(0) {
                cx.emit(TerminalEvent::Closed(self.instance.id));
            } else {
                let code = code_opt.unwrap_or(1);
                self.instance.exit = Some(format!(
                    "The terminal process \"{}\" terminated with exit code: {code}.",
                    self.command_line
                ));
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    pub(crate) fn kill(&mut self) {
        self._reader = None;
        if let Some(pty) = self.instance.pty.take() {
            pty.kill();
        }
    }

    fn resolved_font(&self, cx: &App) -> (gpui::Font, f32, f32) {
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

    fn paint(&mut self, b: Bounds<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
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

        let screen = &self.instance.screen;
        let base_line = screen.scrollback_len();
        let visible_rows = screen.rows() as usize;

        for row_idx in 0..visible_rows {
            let line = screen.line(base_line + row_idx);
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

        // Paint cursor when the shell is alive and cursor is visible.
        if self.instance.pty.is_some() && screen.cursor_visible() {
            let (col, row) = screen.cursor();
            let focused = self.focus.is_focused(window);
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
                    CursorStyle::Block => window.paint_quad(fill(cursor_rect, cursor_color)),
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

impl Render for TerminalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = ui_scale(cx);
        let bg: Hsla = hsla(resolve_color(Color::Default, false, false, &cx.global::<ThemeGlobal>().0));
        let fg: Hsla = hsla(resolve_color(Color::Default, true, false, &cx.global::<ThemeGlobal>().0));
        let exit_msg = self.instance.exit.clone();
        let me = cx.entity();
        div()
            .id(("terminal-view", self.instance.id))
            .debug_selector(|| "terminal-view".into())
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        me.update(cx, |view, cx| view.paint(bounds, window, cx));
                    },
                )
                .flex_1()
                .min_h_0()
                .size_full(),
            )
            .when_some(exit_msg, |d, msg| {
                d.child(
                    div()
                        .debug_selector(|| "terminal-exit-message".into())
                        .px(px(LEFT_PADDING * s))
                        .py(px(6.0 * s))
                        .text_size(px(13.0 * s))
                        .text_color(fg)
                        .child(msg),
                )
            })
    }
}

fn format_command_line(profile: &Profile) -> String {
    let path = profile.path.display().to_string();
    if profile.args.is_empty() {
        path
    } else {
        let args = profile
            .args
            .iter()
            .map(|a| format!("'{a}'"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{path} {args}")
    }
}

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
            Color::Default => if is_fg { self.fg } else { self.bg },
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Workbench;
    use crate::colors::ThemeGlobal;
    use crate::scale::UiScale;
    use edoctsur_theme::Theme;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    fn load_dark_2026() -> Theme {
        Theme::load(
            &crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap()
    }

    fn cmd_exe_path() -> PathBuf {
        let root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        root.join("System32").join("cmd.exe")
    }

    fn write_settings(dir: &std::path::Path, json: &serde_json::Value) {
        std::fs::write(dir.join("settings.json"), serde_json::to_string_pretty(json).unwrap()).unwrap();
    }

    fn fake_cmd_settings(extra: Option<(&str, serde_json::Value)>) -> serde_json::Value {
        let cmd = cmd_exe_path();
        let mut obj = serde_json::json!({
            "terminal.integrated.defaultProfile.windows": "Test Cmd",
            "terminal.integrated.profiles.windows": {
                "Test Cmd": {
                    "path": cmd.to_string_lossy(),
                    "args": ["/d", "/q", "/k"]
                }
            }
        });
        if let Some((k, v)) = extra {
            obj.as_object_mut().unwrap().insert(k.to_string(), v);
        }
        obj
    }

    fn setup_workbench_with_settings(
        cx: &mut TestAppContext,
        settings: serde_json::Value,
    ) -> (tempfile::TempDir, Entity<Workbench>, &mut VisualTestContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        write_settings(dir.path(), &settings);
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(load_dark_2026()));
            cx.set_global(UiScale(1.0));
        });
        let user_dir = dir.path().to_path_buf();
        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(None, window, cx);
            wb.user_dir_override = Some(user_dir);
            wb.run_command("workbench.action.togglePanel", window, cx);
            wb
        });
        vcx.run_until_parked();
        (dir, wb, vcx)
    }

    fn screen_text(screen: &Screen) -> String {
        let total = screen.scrollback_len() + screen.rows() as usize;
        let mut out = String::new();
        for i in 0..total {
            for cell in screen.line(i) {
                if cell.width > 0 {
                    out.push(cell.ch);
                }
            }
            out.push('\n');
        }
        out
    }

    fn wait_until(vcx: &mut VisualTestContext, timeout: Duration, mut pred: impl FnMut(&mut VisualTestContext) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            vcx.run_until_parked();
            if pred(vcx) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        vcx.run_until_parked();
        pred(vcx)
    }

    fn cleanup_terminals(wb: &Entity<Workbench>, vcx: &mut VisualTestContext) {
        wb.update(vcx, |wb, cx| {
            while !wb.terminals.list.is_empty() {
                wb.kill_terminal(0, cx);
            }
        });
        vcx.run_until_parked();
    }

    #[gpui::test]
    fn terminal_tab_creates_first_terminal(cx: &mut TestAppContext) {
        let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
        assert!(wb.read_with(vcx, |wb, _| wb.terminals.list.is_empty()));

        let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
        vcx.simulate_click(tab.center(), Modifiers::none());
        vcx.run_until_parked();

        let (count, title) = wb.read_with(vcx, |wb, cx| {
            let count = wb.terminals.list.len();
            let title = wb.terminals.list.first().map(|v| v.read(cx).instance.title.clone());
            (count, title)
        });
        cleanup_terminals(&wb, vcx);
        assert_eq!(count, 1);
        assert_eq!(title.as_deref(), Some("Test Cmd"));
    }

    #[gpui::test]
    fn output_reaches_screen(cx: &mut TestAppContext) {
        let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
        let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
        vcx.simulate_click(tab.center(), Modifiers::none());
        vcx.run_until_parked();

        let view = wb.read_with(vcx, |wb, _| wb.terminals.list[0].clone());
        view.update(vcx, |v, _| {
            v.instance.pty.as_ref().expect("pty should be running").write(b"echo b2-ok\r").unwrap();
        });

        let saw_output = wait_until(vcx, Duration::from_secs(5), |vcx| {
            view.read_with(vcx, |v, _| screen_text(&v.instance.screen).contains("b2-ok"))
        });
        cleanup_terminals(&wb, vcx);
        assert!(saw_output, "expected 'b2-ok' on terminal screen within 5s");
    }

    #[gpui::test]
    fn exit_zero_closes(cx: &mut TestAppContext) {
        let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
        let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
        vcx.simulate_click(tab.center(), Modifiers::none());
        vcx.run_until_parked();

        let view = wb.read_with(vcx, |wb, _| wb.terminals.list[0].clone());
        view.update(vcx, |v, _| {
            v.instance.pty.as_ref().expect("pty should be running").write(b"exit\r").unwrap();
        });

        let closed = wait_until(vcx, Duration::from_secs(5), |vcx| {
            wb.read_with(vcx, |wb, _| wb.terminals.list.is_empty())
        });
        cleanup_terminals(&wb, vcx);
        assert!(closed, "exit 0 should close the terminal and empty the list");
    }

    #[gpui::test]
    fn exit_nonzero_keeps_message(cx: &mut TestAppContext) {
        let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
        let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
        vcx.simulate_click(tab.center(), Modifiers::none());
        vcx.run_until_parked();

        let view = wb.read_with(vcx, |wb, _| wb.terminals.list[0].clone());
        view.update(vcx, |v, _| {
            v.instance.pty.as_ref().expect("pty should be running").write(b"exit 3\r").unwrap();
        });

        let expected = format!(
            "The terminal process \"{} '/d', '/q', '/k'\" terminated with exit code: 3.",
            cmd_exe_path().display()
        );
        let got_msg = wait_until(vcx, Duration::from_secs(5), |vcx| {
            view.read_with(vcx, |v, _| v.instance.exit.is_some())
        });
        let (count, exit_msg) = wb.read_with(vcx, |wb, cx| {
            (wb.terminals.list.len(), view.read(cx).instance.exit.clone())
        });
        cleanup_terminals(&wb, vcx);
        assert!(got_msg, "expected exit message within 5s");
        assert_eq!(count, 1, "non-zero exit must keep the terminal open");
        assert_eq!(exit_msg.as_deref(), Some(expected.as_str()));
    }

    #[gpui::test]
    fn launch_failure_message(cx: &mut TestAppContext) {
        // 1. Missing executable path
        let bad_exe_settings = serde_json::json!({
            "terminal.integrated.defaultProfile.windows": "Missing",
            "terminal.integrated.profiles.windows": {
                "Missing": {
                    "path": "C:\\nonexistent_edoctsur_dir_999\\no_such_shell.exe"
                }
            }
        });
        let (_dir1, wb1, vcx1) = setup_workbench_with_settings(cx, bad_exe_settings);
        let tab1 = vcx1.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
        vcx1.simulate_click(tab1.center(), Modifiers::none());
        vcx1.run_until_parked();
        let exit1 = wb1.read_with(vcx1, |wb, cx| wb.terminals.list.first().and_then(|v| v.read(cx).instance.exit.clone()));
        cleanup_terminals(&wb1, vcx1);
        assert_eq!(
            exit1.as_deref(),
            Some("The terminal process failed to launch: A native exception occurred during launch (Cannot create process, error code: 2).")
        );

        // 2. Missing cwd
        let bad_cwd = "C:\\nonexistent_edoctsur_cwd_999";
        let bad_cwd_settings = fake_cmd_settings(Some(("terminal.integrated.cwd", serde_json::json!(bad_cwd))));
        let (_dir2, wb2, vcx2) = setup_workbench_with_settings(cx, bad_cwd_settings);
        let tab2 = vcx2.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
        vcx2.simulate_click(tab2.center(), Modifiers::none());
        vcx2.run_until_parked();
        let exit2 = wb2.read_with(vcx2, |wb, cx| wb.terminals.list.first().and_then(|v| v.read(cx).instance.exit.clone()));
        cleanup_terminals(&wb2, vcx2);
        assert_eq!(
            exit2.as_deref(),
            Some(format!("The terminal process failed to launch: Invalid starting directory \"{bad_cwd}\", review your terminal.integrated.cwd setting.").as_str())
        );
    }

    #[test]
    fn ansi_colors_from_theme() {
        let theme = load_dark_2026();
        // Color::Indexed(1) -> terminal.ansiRed (#cd3131 in Dark 2026)
        assert_eq!(
            resolve_color(Color::Indexed(1), true, false, &theme),
            Rgba { r: 0xcd, g: 0x31, b: 0x31, a: 255 }
        );
        // Bold text in 0-7 uses bright variant (8-15)
        assert_eq!(
            resolve_color(Color::Indexed(1), true, true, &theme),
            resolve_color(Color::Indexed(9), true, false, &theme)
        );
        // xterm 256-colour cube: 16..=231
        // index 16 => (0, 0, 0)
        assert_eq!(resolve_color(Color::Indexed(16), true, false, &theme), Rgba { r: 0, g: 0, b: 0, a: 255 });
        // index 196 => 196 - 16 = 180 = 5*36 + 0*6 + 0 => (255, 0, 0)
        assert_eq!(resolve_color(Color::Indexed(196), true, false, &theme), Rgba { r: 255, g: 0, b: 0, a: 255 });
        // index 231 => 215 = 5*36 + 5*6 + 5 => (255, 255, 255)
        assert_eq!(resolve_color(Color::Indexed(231), true, false, &theme), Rgba { r: 255, g: 255, b: 255, a: 255 });
        // Grey ramp: 232..=255 => 8 + 10 * (i - 232)
        assert_eq!(resolve_color(Color::Indexed(232), true, false, &theme), Rgba { r: 8, g: 8, b: 8, a: 255 });
        assert_eq!(resolve_color(Color::Indexed(255), true, false, &theme), Rgba { r: 238, g: 238, b: 238, a: 255 });
        // Default background falls back to panel.background when terminal.background is unset
        let bg = resolve_color(Color::Default, false, false, &theme);
        let expected_bg = theme.color("terminal.background").or_else(|| theme.color("panel.background")).unwrap();
        assert_eq!(bg, expected_bg);
    }
}
