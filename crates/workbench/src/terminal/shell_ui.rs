//! Shell integration UI helpers: gutter decorations, overview ruler lanes, sticky scroll,
//! command navigation, tooltip formatting, and HTML output export.
//! Constants and wording match Code-OSS `decorationAddon.ts`, `decorationStyles.ts`,
//! `OverviewRulerRenderer.ts`, `terminalStickyScrollOverlay.ts`, and `base/common/date.ts`.

use edoctsur_terminal::{Color, CommandRef, Flags, Screen, TerminalCommand};
use edoctsur_theme::{Rgba, Theme};

use super::element::resolve_color;

/// Code-OSS `decorationStyles.ts:15-18`.
pub(super) const DECORATION_DEFAULT_DIMENSION: f32 = 16.0;
pub(super) const DEFAULT_TERMINAL_FONT_SIZE: f32 = 14.0;

/// Code-OSS `terminalStickyScrollConfiguration.ts`: default ignored commands.
pub(super) const STICKY_SCROLL_IGNORED_COMMANDS: &[&str] = &[
    "clear",
    "cls",
    "clear-host",
    "agent",
    "agy",
    "copilot",
    "claude",
    "codex",
    "gemini",
];

/// Code-OSS `terminalStickyScrollOverlay.ts`: sticky scroll max viewport fraction (0.4).
pub(super) const STICKY_SCROLL_PERCENTAGE_CAP: f32 = 0.4;

/// Visual appearance of a command gutter/overview decoration (`decorationStyles.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DecorationStyle {
    pub codicon: &'static str,
    pub color_key: &'static str,
    pub hoverable: bool,
    pub is_error: bool,
}

/// Maps a command's exit code to its Code-OSS codicon, theme color key, hoverability, and error lane.
/// Source: Code-OSS `decorationStyles.ts`, `terminalColorRegistry.ts:40-57`, `terminalIcons.ts`.
pub(crate) fn decoration_style(exit_code: Option<i32>) -> DecorationStyle {
    match exit_code {
        None => DecorationStyle {
            codicon: "circle",
            color_key: "terminalCommandDecoration.defaultBackground",
            hoverable: false,
            is_error: false,
        },
        Some(0) => DecorationStyle {
            codicon: "circle-filled",
            color_key: "terminalCommandDecoration.successBackground",
            hoverable: true,
            is_error: false,
        },
        Some(_) => DecorationStyle {
            codicon: "error-small",
            color_key: "terminalCommandDecoration.errorBackground",
            hoverable: true,
            is_error: true,
        },
    }
}

/// Code-OSS `decorationAddon.ts`: scale factor `min(fontSize / 14, 1)`.
pub(crate) fn decoration_scale(font_size: f32) -> f32 {
    (font_size / DEFAULT_TERMINAL_FONT_SIZE).min(1.0)
}

/// Formats relative time matching Code-OSS `base/common/date.ts:fromNow(date, true)`.
pub(crate) fn format_from_now(timestamp_ms: u64, now_ms: u64) -> String {
    let seconds = now_ms.saturating_sub(timestamp_ms) / 1000;
    if seconds < 30 {
        return "now".to_string();
    }
    if seconds < 60 {
        return if seconds == 1 {
            "1 sec ago".to_string()
        } else {
            format!("{seconds} secs ago")
        };
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return if minutes == 1 {
            "1 min ago".to_string()
        } else {
            format!("{minutes} mins ago")
        };
    }
    let hours = minutes / 60;
    if hours < 24 {
        return if hours == 1 {
            "1 hr ago".to_string()
        } else {
            format!("{hours} hrs ago")
        };
    }
    const DAY: u64 = 24 * 60 * 60;
    let (size, unit) = match seconds {
        s if s < 7 * DAY => (DAY, "day"),
        s if s < 30 * DAY => (7 * DAY, "wk"),
        s if s < 365 * DAY => (30 * DAY, "mo"),
        _ => (365 * DAY, "yr"),
    };
    let n = (seconds + size / 2) / size;
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {unit}{plural} ago")
}

/// Formats duration matching Code-OSS `base/common/date.ts:getDurationString(ms)`.
pub(crate) fn format_duration(ms: u64) -> String {
    let seconds = ms as f64 / 1000.0;
    if seconds < 1.0 {
        return format!("{ms}ms");
    }
    if seconds < 60.0 {
        let secs = (ms as f64).round() / 1000.0;
        return format!("{secs}s");
    }
    if seconds < 3600.0 {
        let mins = (ms as f64 / 60_000.0).round() as u64;
        return format!("{mins} mins");
    }
    if seconds < 86_400.0 {
        let hrs = (ms as f64 / 3_600_000.0).round() as u64;
        return format!("{hrs} hrs");
    }
    let days = (ms as f64 / 86_400_000.0).round() as u64;
    format!("{days} days")
}

/// Formats the hover tooltip for a command gutter decoration.
/// Source: Code-OSS `decorationStyles.ts:31-70`.
pub(crate) fn decoration_tooltip(cmd: &TerminalCommand, now_ms: u64) -> String {
    let mut out = String::from("Show Command Actions\n\n---\n\n");
    let from_now = format_from_now(cmd.timestamp, now_ms);
    match (cmd.duration_ms, cmd.exit_code) {
        (Some(dur), Some(code)) if code != 0 => {
            let dur_text = format_duration(dur);
            if code == -1 {
                out.push_str(&format!("Command executed {from_now}, took {dur_text} and failed"));
            } else {
                out.push_str(&format!(
                    "Command executed {from_now}, took {dur_text} and failed (Exit Code {code})"
                ));
            }
        }
        (Some(dur), _) => {
            let dur_text = format_duration(dur);
            out.push_str(&format!("Command executed {from_now} and took {dur_text}"));
        }
        (None, Some(code)) if code != 0 => {
            if code == -1 {
                out.push_str(&format!("Command executed {from_now} and failed"));
            } else {
                out.push_str(&format!("Command executed {from_now} and failed (Exit Code {code})"));
            }
        }
        (None, _) => {
            out.push_str(&format!("Command executed {from_now}"));
        }
    }
    out
}

/// Overview ruler lane geometry (`OverviewRulerRenderer.ts:106-125`).
/// Border is 1px on the left; three lanes have `outer = floor((W - 1) / 3)`, `center = ceil((W - 1) / 3)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RulerLanes {
    pub left_x: f32,
    pub left_w: f32,
    pub center_x: f32,
    pub center_w: f32,
    pub right_x: f32,
    pub right_w: f32,
}

pub(crate) fn ruler_lanes(width: f32) -> RulerLanes {
    let border = 1.0_f32;
    let inner = (width - border).max(0.0);
    let outer = (inner / 3.0).floor();
    let center = (inner / 3.0).ceil();
    RulerLanes {
        left_x: border,
        left_w: outer,
        center_x: border + outer,
        center_w: center,
        right_x: border + outer + center,
        right_w: outer,
    }
}

/// Computes `(x_offset, y_offset, width, height)` within the overview ruler canvas.
/// Source: xterm.js `OverviewRulerRenderer.ts:106-212`, Code-OSS `xtermTerminal.ts:59-63`.
pub(crate) fn ruler_marker_rect(
    line: usize,
    total_lines: usize,
    height: f32,
    ruler_width: f32,
    is_error: bool,
) -> (f32, f32, f32, f32) {
    let total = total_lines.max(1) as f32;
    let lanes = ruler_lanes(ruler_width);
    let (x, w) = if is_error {
        (lanes.right_x, lanes.right_w)
    } else {
        (lanes.left_x, lanes.left_w)
    };
    let pixels_per_line = height / total;
    let marker_h = pixels_per_line.clamp(6.0, 12.0);
    let y = ((height - 1.0) * (line as f32 / total)).round().min((height - marker_h).max(0.0));
    (x, y, w.max(1.0), marker_h)
}

/// Computed sticky scroll overlay state (`terminalStickyScrollOverlay.ts:238-360`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StickyScrollState {
    /// First buffer line shown in the sticky overlay.
    pub start_line: usize,
    /// Number of rows shown in the sticky overlay.
    pub line_count: usize,
    /// Whether " …" should be appended to indicate truncation.
    pub truncated: bool,
    /// Buffer line to scroll to when clicked.
    pub target_line: usize,
}

fn is_ignored_sticky_command(cmd_line: &str) -> bool {
    let trimmed = cmd_line.trim();
    if trimmed.is_empty() {
        return false;
    }
    STICKY_SCROLL_IGNORED_COMMANDS
        .iter()
        .any(|ignored| ignored.eq_ignore_ascii_case(trimmed))
}

fn line_starts_with(screen: &Screen, line_idx: usize, prefix: &str) -> bool {
    let line = screen.line(line_idx);
    for (i, expected) in prefix.chars().enumerate() {
        let Some(cell) = line.get(i) else {
            return false;
        };
        if cell.ch != expected {
            return false;
        }
    }
    true
}

/// Detects active pagers (`less`, `git log`) on the bottom row (`terminalStickyScrollOverlay.ts:312-321`).
pub(crate) fn is_pager_active(screen: &Screen, top_line: usize) -> bool {
    let base_y = screen.scrollback_len();
    let rows = usize::from(screen.rows());
    let (cx, cy) = screen.cursor();
    if top_line != base_y || usize::from(cy) + 1 != rows {
        return false;
    }
    let bottom_line = base_y + rows - 1;
    (cx == 1 && line_starts_with(screen, bottom_line, ":"))
        || (cx == 5 && line_starts_with(screen, bottom_line, "(END)"))
}

/// Computes the sticky scroll overlay for the given viewport top line (`terminalStickyScrollOverlay.ts`).
pub(crate) fn compute_sticky_scroll(
    screen: &Screen,
    top_line: usize,
    max_line_count: usize,
    enabled: bool,
) -> Option<StickyScrollState> {
    if !enabled || screen.modes().alt_screen {
        return None;
    }
    let cmd_ref = screen.get_command_for_line(top_line)?;
    let (is_partial, prompt_start, cmd_start, executed, end_marker, cmd_line) = match cmd_ref {
        CommandRef::Current(cur) => {
            if !cur.is_executed || cur.command_start_marker.is_none() {
                return None;
            }
            (
                true,
                cur.prompt_start_marker,
                cur.command_start_marker?,
                cur.executed_marker,
                None,
                cur.command_line.as_str(),
            )
        }
        CommandRef::Finished(_, cmd) => (
            false,
            cmd.prompt_start_marker,
            cmd.command_start_marker?,
            cmd.executed_marker,
            cmd.end_marker,
            cmd.command_line.as_str(),
        ),
    };

    if is_ignored_sticky_command(cmd_line) {
        return None;
    }
    // Hide if prompt was trimmed off scrollback.
    if let Some(pm) = prompt_start
        && screen.marker_line(pm).is_none()
    {
        return None;
    }
    let start_marker_line = screen.marker_line(cmd_start)?;
    let prompt_rows = screen.command_prompt_row_count(prompt_start, Some(cmd_start));
    let cmd_rows = screen.command_row_count(Some(cmd_start), executed);
    let sticky_start = start_marker_line.saturating_sub(prompt_rows.saturating_sub(1));

    // Hide when viewport is at or above the command start.
    if top_line <= sticky_start {
        return None;
    }
    // Hide when a pager is detected for a running command.
    if is_partial && is_pager_active(screen, top_line) {
        return None;
    }

    let row_offset = if !is_partial
        && let Some(end_line) = end_marker.and_then(|m| screen.marker_line(m))
    {
        top_line.saturating_add(1).saturating_sub(end_line)
    } else {
        0
    };
    let cap = max_line_count.min((f32::from(screen.rows()) * STICKY_SCROLL_PERCENTAGE_CAP).floor() as usize);
    let total_cmd_rows = (prompt_rows + cmd_rows).saturating_sub(1).max(1);
    let count = total_cmd_rows.min(cap).saturating_sub(row_offset);
    if count == 0 {
        return None;
    }
    let truncated = count < total_cmd_rows;

    // For a partial command whose sticky rows are completely blank, hide it.
    let first_shown = sticky_start + row_offset;
    let total_lines = screen.scrollback_len() + usize::from(screen.rows());
    if first_shown >= total_lines {
        return None;
    }
    let clamped_count = count.min(total_lines - first_shown);
    if is_partial {
        let all_blank = (first_shown..first_shown + clamped_count)
            .all(|l| screen.line(l).iter().all(|c| c.ch == ' ' && c.combining.is_none()));
        if all_blank {
            return None;
        }
    }

    Some(StickyScrollState {
        start_line: first_shown,
        line_count: clamped_count,
        truncated,
        target_line: sticky_start,
    })
}

/// Computes the target `scroll_offset` to jump to the previous or next command marker.
/// Source: Code-OSS `markNavigationAddon.ts:124-210`.
pub(crate) fn navigate_command_scroll_offset(
    screen: &Screen,
    current_scroll_offset: usize,
    previous: bool,
) -> Option<usize> {
    let scrollback = screen.scrollback_len();
    let rows = usize::from(screen.rows());
    let top_line = scrollback.saturating_sub(current_scroll_offset.min(scrollback));

    let mut lines: Vec<usize> = screen
        .command_detection()
        .commands
        .iter()
        .filter_map(|c| c.command_start_marker.and_then(|m| screen.marker_line(m)))
        .collect();
    if let Some(cur_line) = screen
        .command_detection()
        .current
        .command_start_marker
        .and_then(|m| screen.marker_line(m))
    {
        lines.push(cur_line);
    }
    lines.sort_unstable();
    lines.dedup();
    if lines.is_empty() {
        return None;
    }

    let target_line = if previous {
        lines.iter().rev().copied().find(|&l| l < top_line)?
    } else {
        lines.iter().copied().find(|&l| l > top_line)?
    };
    let max_top = scrollback;
    let clamped_top = target_line.min(max_top).min(scrollback + rows.saturating_sub(1));
    Some(scrollback.saturating_sub(clamped_top))
}

/// Serializes command output lines as styled HTML (`terminalInstance.ts:copySelectionAsHtml`).
pub(crate) fn command_output_as_html(screen: &Screen, cmd: &TerminalCommand, theme: &Theme) -> Option<String> {
    let exec = cmd.executed_marker.and_then(|m| screen.marker_line(m))?;
    let end = cmd.end_marker.and_then(|m| screen.marker_line(m))?;
    if end <= exec {
        return None;
    }
    let total = screen.scrollback_len() + usize::from(screen.rows());
    let last = (end - 1).min(total.saturating_sub(1));
    let def_fg = resolve_color(Color::Default, true, false, theme);
    let def_bg = resolve_color(Color::Default, false, false, theme);
    let hex = |c: Rgba| format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b);

    let mut html = format!(
        "<div style=\"color: {}; background-color: {}; font-family: monospace; white-space: pre;\">",
        hex(def_fg),
        hex(def_bg),
    );
    for y in exec..=last {
        if y > exec {
            html.push('\n');
        }
        let line = screen.line(y);
        let end_col = line
            .iter()
            .rposition(|c| c.ch != ' ' || c.combining.is_some())
            .map_or(0, |i| i + 1);
        for cell in &line[..end_col] {
            if cell.width == 0 {
                continue;
            }
            let bold = cell.flags.contains(Flags::BOLD);
            let fg = resolve_color(cell.fg, true, bold, theme);
            let bg = resolve_color(cell.bg, false, false, theme);
            let styled = fg != def_fg || bg != def_bg || bold || cell.flags.contains(Flags::ITALIC);
            if styled {
                html.push_str("<span style=\"");
                if fg != def_fg {
                    html.push_str(&format!("color: {};", hex(fg)));
                }
                if bg != def_bg {
                    html.push_str(&format!("background-color: {};", hex(bg)));
                }
                if bold {
                    html.push_str("font-weight: bold;");
                }
                if cell.flags.contains(Flags::ITALIC) {
                    html.push_str("font-style: italic;");
                }
                html.push_str("\">");
            }
            match cell.ch {
                '&' => html.push_str("&amp;"),
                '<' => html.push_str("&lt;"),
                '>' => html.push_str("&gt;"),
                ch => html.push(ch),
            }
            if let Some(extra) = &cell.combining {
                html.push_str(extra);
            }
            if styled {
                html.push_str("</span>");
            }
        }
    }
    html.push_str("</div>");
    Some(html)
}
