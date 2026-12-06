//! Indentation guides and active indent guide highlighting.
use edoctsur_text::Buffer;

/// Indentation guide state for one line: `levels` guides (`0..levels`), with optional 0-based `active` guide index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuideLine {
    pub levels: u32,
    pub active: Option<u32>,
}

/// Visual column of the first non-whitespace character, or `None` for empty/whitespace-only lines.
fn raw_indent(line: &str, tab_size: u32) -> Option<u32> {
    let mut vis = 0u32;
    for b in line.bytes() {
        match b {
            b' ' => vis += 1,
            b'\t' => vis = vis - (vis % tab_size) + tab_size,
            _ => return Some(vis),
        }
    }
    None
}

/// VS Code's blank-line indent guide level given surrounding non-blank visual indents.
/// With `off_side` (Python, YAML, ...) a blank line before a dedent belongs to the block below.
fn blank_level(above: Option<u32>, below: Option<u32>, tab_size: u32, off_side: bool) -> u32 {
    match (above, below) {
        (Some(a), Some(b)) if a == b || (off_side && a > b) => b.div_ceil(tab_size),
        (Some(a), Some(b)) => a.min(b) / tab_size + 1,
        _ => 0,
    }
}

/// Nearest non-blank line's visual indent strictly above `line`.
fn prev_non_blank(buffer: &Buffer, mut line: u32, tab_size: u32) -> Option<u32> {
    while line > 0 {
        line -= 1;
        if let Some(vis) = raw_indent(&buffer.line(line), tab_size) {
            return Some(vis);
        }
    }
    None
}

/// Nearest non-blank line's visual indent strictly below `line`.
fn next_non_blank(buffer: &Buffer, mut line: u32, line_count: u32, tab_size: u32) -> Option<u32> {
    while line + 1 < line_count {
        line += 1;
        if let Some(vis) = raw_indent(&buffer.line(line), tab_size) {
            return Some(vis);
        }
    }
    None
}

/// Guide level of a single line, resolving blank lines from surrounding non-blank lines.
fn guide_level_at(buffer: &Buffer, line: u32, line_count: u32, tab_size: u32, off_side: bool) -> u32 {
    if let Some(vis) = raw_indent(&buffer.line(line), tab_size) {
        return vis.div_ceil(tab_size);
    }
    let above = prev_non_blank(buffer, line, tab_size);
    let below = next_non_blank(buffer, line, line_count, tab_size);
    blank_level(above, below, tab_size, off_side)
}

/// Returns the `(start_line..=end_line, active_level_0based)` of the active indent guide for `cursor_line`,
/// bounded to at most the span needed to cover `view_start..view_end`.
fn active_guide_span(
    buffer: &Buffer,
    line_count: u32,
    tab_size: u32,
    off_side: bool,
    view_start: u32,
    view_end: u32,
    cursor_line: u32,
) -> Option<(u32, u32, u32)> {
    if cursor_line >= line_count {
        return None;
    }
    let cur = guide_level_at(buffer, cursor_line, line_count, tab_size, off_side);
    let next = (cursor_line + 1 < line_count).then(|| guide_level_at(buffer, cursor_line + 1, line_count, tab_size, off_side));
    let prev = (cursor_line > 0).then(|| guide_level_at(buffer, cursor_line - 1, line_count, tab_size, off_side));

    let (anchor, target_indent) = if next == Some(cur + 1) {
        (cursor_line + 1, cur + 1)
    } else if prev == Some(cur + 1) {
        (cursor_line - 1, cur + 1)
    } else if cur > 0 {
        (cursor_line, cur)
    } else {
        return None;
    };

    // Expand upward from anchor while guide_level >= target_indent (stop once we pass view_start).
    let mut start = anchor;
    let mut cur_above = if start > 0 { None } else { Some(None) };
    let mut below_indent = raw_indent(&buffer.line(anchor), tab_size);
    while start > view_start {
        let l = start - 1;
        let lv = match raw_indent(&buffer.line(l), tab_size) {
            Some(vis) => {
                below_indent = Some(vis);
                cur_above = None;
                vis.div_ceil(tab_size)
            }
            None => {
                let above = *cur_above.get_or_insert_with(|| prev_non_blank(buffer, l, tab_size));
                let below = below_indent.or_else(|| next_non_blank(buffer, l, line_count, tab_size));
                blank_level(above, below, tab_size, off_side)
            }
        };
        if lv < target_indent {
            break;
        }
        start = l;
    }

    // Expand downward from anchor while guide_level >= target_indent (stop once we reach view_end - 1).
    let mut end = anchor;
    let mut above_indent = raw_indent(&buffer.line(anchor), tab_size);
    let mut cur_below = None;
    let max_line = view_end.saturating_sub(1);
    while end < max_line {
        let l = end + 1;
        let lv = match raw_indent(&buffer.line(l), tab_size) {
            Some(vis) => {
                above_indent = Some(vis);
                cur_below = None;
                vis.div_ceil(tab_size)
            }
            None => {
                let above = above_indent.or_else(|| prev_non_blank(buffer, l, tab_size));
                let below = *cur_below.get_or_insert_with(|| next_non_blank(buffer, l, line_count, tab_size));
                blank_level(above, below, tab_size, off_side)
            }
        };
        if lv < target_indent {
            break;
        }
        end = l;
    }

    Some((start, end, target_indent - 1))
}

/// Returns one `GuideLine` per line in `lines`, matching VS Code's indent-guide rules.
/// Blank lines take the guide level of the surrounding block; `off_side` is the language's `folding.offSide`.
pub fn indent_guides(
    buffer: &Buffer,
    tab_size: u32,
    off_side: bool,
    lines: std::ops::Range<u32>,
    cursor_line: u32,
) -> Vec<GuideLine> {
    let line_count = buffer.line_count();
    let end = lines.end.min(line_count);
    if lines.start >= end {
        return Vec::new();
    }
    let tab_size = tab_size.max(1);
    let len = (end - lines.start) as usize;

    // Collect raw visual indents for lines in the requested range.
    let raw: Vec<Option<u32>> = (lines.start..end).map(|l| raw_indent(&buffer.line(l), tab_size)).collect();

    // Nearest non-blank indent strictly above each position in `raw`.
    let mut above = vec![None; len];
    let mut last_above = prev_non_blank(buffer, lines.start, tab_size);
    for i in 0..len {
        above[i] = last_above;
        if raw[i].is_some() {
            last_above = raw[i];
        }
    }

    // Nearest non-blank indent strictly below each position in `raw`.
    let mut below = vec![None; len];
    let mut last_below = next_non_blank(buffer, end - 1, line_count, tab_size);
    for i in (0..len).rev() {
        below[i] = last_below;
        if raw[i].is_some() {
            last_below = raw[i];
        }
    }

    let active = active_guide_span(buffer, line_count, tab_size, off_side, lines.start, end, cursor_line);

    (0..len)
        .map(|i| {
            let line = lines.start + i as u32;
            let levels = match raw[i] {
                Some(vis) => vis.div_ceil(tab_size),
                None => blank_level(above[i], below[i], tab_size, off_side),
            };
            let active_level = active.and_then(|(s, e, idx)| (line >= s && line <= e).then_some(idx));
            GuideLine { levels, active: active_level }
        })
        .collect()
}
