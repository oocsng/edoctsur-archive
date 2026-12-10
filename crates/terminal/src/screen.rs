//! Terminal screen model: grid, scrollback, alternate screen, modes and VT handling.

use std::collections::VecDeque;

use unicode_width::UnicodeWidthChar;
use vte::{Params, Parser, Perform};

use crate::cell::{Cell, Color, Flags};
use crate::shell_integration::{
    CommandDetection, CommandRef, CurrentCommand, MarkerId, PromptInputState, TerminalCommand,
    deserialize_osc_message, now_unix_ms, parse_osc7_cwd, parse_osc9_9_cwd,
};

/// Cursor shape requested by DECSCUSR (`CSI Ps SP q`, xterm.js `InputHandler.ts:2857-2881`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Underline,
    Bar,
}

/// Active mouse tracking protocol (xterm.js `MouseStateService.ts`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseProtocol {
    #[default]
    None,
    /// DECSET 9: button down only, no modifiers.
    X10,
    /// DECSET 1000: down, up, wheel.
    Vt200,
    /// DECSET 1002: VT200 + motion with a button held.
    Drag,
    /// DECSET 1003: all motion.
    Any,
}

/// Active mouse coordinate encoding (xterm.js `MouseStateService.ts`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseEncoding {
    #[default]
    Default,
    /// DECSET 1006: SGR `\x1b[<b;col;rowM/m`.
    Sgr,
    /// DECSET 1016: SGR pixel coordinates `\x1b[<b;x;yM/m`.
    SgrPixels,
}

/// Active terminal modes exposed to callers (e.g. key/paste encoders and UI).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    pub app_cursor: bool,
    pub bracketed_paste: bool,
    pub alt_screen: bool,
    pub mouse_protocol: MouseProtocol,
    pub mouse_encoding: MouseEncoding,
}

#[derive(Clone)]
struct Line {
    cells: Vec<Cell>,
    wrapped: bool,
}

impl Line {
    fn blank(cols: u16, bg: Color) -> Self {
        Self {
            cells: vec![Cell::blank_with_bg(bg); usize::from(cols)],
            wrapped: false,
        }
    }

    fn reset(&mut self, bg: Color) {
        self.wrapped = false;
        self.cells.fill(Cell::blank_with_bg(bg));
    }

    fn trimmed_len(&self) -> usize {
        for i in (0..self.cells.len()).rev() {
            let cell = &self.cells[i];
            if cell.ch != ' ' || cell.combining.is_some() {
                return i + usize::from(cell.width);
            }
        }
        0
    }
}

/// xterm.js `BufferReflow.ts:getWrappedLineTrimmedLength`.
fn wrapped_line_trimmed_len(lines: &VecDeque<Line>, start: usize, run_len: usize, i: usize, cols: usize) -> usize {
    if i + 1 == run_len {
        return lines[start + i].trimmed_len();
    }
    let line = &lines[start + i];
    let last = &line.cells[cols - 1];
    let ends_in_null = last.ch == ' ' && last.combining.is_none() && last.width == 1;
    let next_starts_wide = lines[start + i + 1].cells.first().is_some_and(|c| c.width == 2);
    if ends_in_null && next_starts_wide {
        cols - 1
    } else {
        cols
    }
}

/// xterm.js `BufferReflow.ts:reflowSmallerGetNewLineLengths`.
fn reflow_smaller_new_line_lengths(
    lines: &VecDeque<Line>,
    start: usize,
    run_len: usize,
    old_cols: usize,
    new_cols: usize,
) -> Vec<usize> {
    let mut new_lengths = Vec::new();
    let mut cells_needed = 0usize;
    for i in 0..run_len {
        cells_needed += wrapped_line_trimmed_len(lines, start, run_len, i, old_cols);
    }
    let mut src_col = 0usize;
    let mut src_line = 0usize;
    let mut cells_available = 0usize;
    while cells_available < cells_needed {
        if cells_needed - cells_available < new_cols {
            new_lengths.push(cells_needed - cells_available);
            break;
        }
        src_col += new_cols;
        loop {
            let old_trimmed = wrapped_line_trimmed_len(lines, start, run_len, src_line, old_cols);
            if src_col > old_trimmed && src_line + 1 < run_len {
                src_col -= old_trimmed;
                src_line += 1;
            } else {
                break;
            }
        }
        let ends_with_wide = new_cols > 1
            && src_col > 0
            && lines[start + src_line]
                .cells
                .get(src_col - 1)
                .is_some_and(|c| c.width == 2);
        if ends_with_wide {
            src_col -= 1;
        }
        let line_len = if ends_with_wide { new_cols - 1 } else { new_cols };
        new_lengths.push(line_len);
        cells_available += line_len;
    }
    new_lengths
}

#[derive(Clone, Copy)]
struct SavedCursor {
    x: u16,
    y: u16,
    fg: Color,
    bg: Color,
    flags: Flags,
}

struct Buffer {
    lines: VecDeque<Line>,
    max_scrollback: usize,
    cursor_x: u16,
    cursor_y: u16,
    saved: Option<SavedCursor>,
    next_marker_id: u64,
    markers: Vec<(MarkerId, usize)>,
}

impl Buffer {
    fn new(cols: u16, rows: u16, max_scrollback: usize) -> Self {
        let mut lines = VecDeque::with_capacity(usize::from(rows));
        for _ in 0..rows {
            lines.push_back(Line::blank(cols, Color::Default));
        }
        Self {
            lines,
            max_scrollback,
            cursor_x: 0,
            cursor_y: 0,
            saved: None,
            next_marker_id: 1,
            markers: Vec::new(),
        }
    }

    fn register_marker(&mut self, line: usize) -> MarkerId {
        let id = MarkerId(self.next_marker_id);
        self.next_marker_id += 1;
        self.markers.push((id, line));
        id
    }

    fn marker_line(&self, id: MarkerId) -> Option<usize> {
        self.markers.iter().find(|(m, _)| *m == id).map(|(_, l)| *l)
    }

    fn set_marker_line(&mut self, id: MarkerId, line: usize) {
        if let Some((_, l)) = self.markers.iter_mut().find(|(m, _)| *m == id) {
            *l = line;
        }
    }

    fn trim_markers(&mut self, amount: usize) {
        if amount == 0 || self.markers.is_empty() {
            return;
        }
        self.markers.retain_mut(|(_, line)| {
            if *line < amount {
                false
            } else {
                *line -= amount;
                true
            }
        });
    }

    fn remove_marker_range(&mut self, start: usize, count: usize) {
        if count == 0 || self.markers.is_empty() {
            return;
        }
        for (_, line) in &mut self.markers {
            if *line >= start + count {
                *line -= count;
            } else if *line >= start {
                *line = start.saturating_sub(1);
            }
        }
    }

    fn insert_marker_range(&mut self, at: usize, count: usize) {
        if count == 0 || self.markers.is_empty() {
            return;
        }
        for (_, line) in &mut self.markers {
            if *line >= at {
                *line += count;
            }
        }
    }

    fn clear_markers_except_line(&mut self, keep_line: usize) {
        self.markers.retain_mut(|(_, line)| {
            if *line == keep_line {
                *line = 0;
                true
            } else {
                false
            }
        });
    }

    fn scrollback_len(&self, rows: u16) -> usize {
        self.lines.len().saturating_sub(usize::from(rows))
    }

    fn row_mut(&mut self, rows: u16, y: u16) -> &mut Line {
        let idx = self.scrollback_len(rows) + usize::from(y);
        &mut self.lines[idx]
    }

    fn scroll_up(
        &mut self,
        cols: u16,
        rows: u16,
        (top, bottom): (u16, u16),
        count: u16,
        bg: Color,
        push_scrollback: bool,
    ) -> usize {
        let region_len = bottom.saturating_sub(top) + 1;
        let count = count.min(region_len) as usize;
        if count == 0 {
            return 0;
        }
        let base = self.scrollback_len(rows);
        let mut trimmed = 0usize;
        if push_scrollback && top == 0 && bottom + 1 == rows && self.max_scrollback > 0 {
            let max_total = self.max_scrollback + usize::from(rows);
            for _ in 0..count {
                if self.lines.len() >= max_total {
                    let mut line = self.lines.pop_front().expect("buffer non-empty");
                    line.reset(bg);
                    self.lines.push_back(line);
                    trimmed += 1;
                } else {
                    self.lines.push_back(Line::blank(cols, bg));
                }
            }
        } else {
            let top_idx = base + usize::from(top);
            let bottom_idx = base + usize::from(bottom);
            for _ in 0..count {
                let mut line = self.lines.remove(top_idx).expect("valid top_idx");
                line.reset(bg);
                self.lines.insert(bottom_idx, line);
            }
        }
        self.trim_markers(trimmed);
        trimmed
    }

    fn scroll_down(&mut self, _cols: u16, rows: u16, top: u16, bottom: u16, count: u16, bg: Color) {
        let region_len = bottom.saturating_sub(top) + 1;
        let count = count.min(region_len) as usize;
        if count == 0 {
            return;
        }
        let base = self.scrollback_len(rows);
        let top_idx = base + usize::from(top);
        let bottom_idx = base + usize::from(bottom);
        for _ in 0..count {
            let mut line = self.lines.remove(bottom_idx).expect("valid bottom_idx");
            line.reset(bg);
            self.lines.insert(top_idx, line);
        }
    }

    /// Resize and reflow buffer. Matches xterm.js `Buffer.ts:resize` with `windowsPty`
    /// (`backend: 'conpty'`, `buildNumber >= 21376`) and `reflowCursorLine: true`
    /// (Code-OSS `terminalInstance.ts:912-914`). Returns lines trimmed from the top.
    fn resize(&mut self, old_cols: u16, old_rows: u16, new_cols: u16, new_rows: u16, is_alt: bool) -> usize {
        let old_cols_usize = usize::from(old_cols);
        let new_cols_usize = usize::from(new_cols);
        let new_rows_usize = usize::from(new_rows);
        let new_max_len = if is_alt {
            new_rows_usize
        } else {
            self.max_scrollback + new_rows_usize
        };
        let mut ybase = self.scrollback_len(old_rows);
        let mut trimmed = 0usize;

        if !self.lines.is_empty() {
            // Widen lines before row/reflow adjustments (Buffer.ts:182-186).
            if old_cols < new_cols {
                for line in &mut self.lines {
                    line.cells.resize_with(new_cols_usize, Cell::blank);
                }
            }

            // Rows grow: with windowsPty set just push blank lines (Buffer.ts:194-197).
            // Rows shrink: pop blank lines below cursor, else advance ybase (Buffer.ts:217-229).
            let current_width = old_cols.max(new_cols);
            if old_rows < new_rows {
                let target = new_rows_usize + ybase;
                while self.lines.len() < target {
                    self.lines.push_back(Line::blank(current_width, Color::Default));
                }
            } else if old_rows > new_rows {
                for _ in new_rows..old_rows {
                    if self.lines.len() > new_rows_usize + ybase {
                        if self.lines.len() > ybase + usize::from(self.cursor_y) + 1 {
                            self.lines.pop_back();
                        } else {
                            ybase += 1;
                        }
                    }
                }
            }

            // Trim to max length and adjust ybase / saved cursor (Buffer.ts:233-243).
            if self.lines.len() > new_max_len {
                let amount = self.lines.len() - new_max_len;
                self.lines.drain(..amount);
                self.trim_markers(amount);
                ybase = ybase.saturating_sub(amount);
                if let Some(saved) = &mut self.saved {
                    saved.y = saved.y.saturating_sub(amount as u16);
                }
                if !is_alt {
                    trimmed += amount;
                }
            }

            // Clamp cursor and saved cursor (Buffer.ts:246-251).
            self.cursor_x = self.cursor_x.min(new_cols.saturating_sub(1));
            self.cursor_y = self.cursor_y.min(new_rows.saturating_sub(1));
            if let Some(saved) = &mut self.saved {
                saved.x = saved.x.min(new_cols.saturating_sub(1));
            }
        }

        // Reflow primary buffer (alternate buffer has no scrollback and never reflows).
        if !is_alt && old_cols != new_cols {
            if new_cols > old_cols {
                self.reflow_larger(old_cols_usize, new_cols_usize, new_rows_usize, &mut ybase);
            } else {
                trimmed += self.reflow_smaller(
                    old_cols_usize,
                    new_cols_usize,
                    new_rows_usize,
                    new_max_len,
                    &mut ybase,
                );
            }
        }

        // Cut line ends if cols shrank (Buffer.ts:261-267).
        if old_cols > new_cols {
            for line in &mut self.lines {
                line.cells.truncate(new_cols_usize);
                if let Some(last) = line.cells.last_mut()
                    && last.width == 2
                {
                    *last = Cell::blank();
                }
            }
        }

        // Ensure cursor stays within buffer bounds (Buffer.ts:275-278).
        if !self.lines.is_empty() {
            let actual_ybase = self.scrollback_len(new_rows);
            let max_y = self.lines.len().saturating_sub(actual_ybase).saturating_sub(1);
            self.cursor_y = self.cursor_y.min(max_y as u16);
        }

        trimmed
    }

    /// xterm.js `Buffer.ts:_reflowLarger` + `BufferReflow.ts:25-109`.
    fn reflow_larger(&mut self, old_cols: usize, new_cols: usize, new_rows: usize, ybase: &mut usize) {
        let mut to_remove: Vec<(usize, usize)> = Vec::new();
        let mut y = 0usize;
        while y + 1 < self.lines.len() {
            if !self.lines[y + 1].wrapped {
                y += 1;
                continue;
            }
            let mut end = y + 1;
            while end < self.lines.len() && self.lines[end].wrapped {
                end += 1;
            }
            let run_len = end - y;

            let mut dest_line = 0usize;
            let mut dest_col = wrapped_line_trimmed_len(&self.lines, y, run_len, 0, old_cols);
            let mut src_line = 1usize;
            let mut src_col = 0usize;
            while src_line < run_len {
                let src_trimmed = wrapped_line_trimmed_len(&self.lines, y, run_len, src_line, old_cols);
                if src_trimmed == 0 {
                    src_line += 1;
                    src_col = 0;
                    continue;
                }
                let cells_to_copy = (src_trimmed - src_col).min(new_cols - dest_col);
                for k in 0..cells_to_copy {
                    let cell = self.lines[y + src_line].cells[src_col + k].clone();
                    self.lines[y + dest_line].cells[dest_col + k] = cell;
                }
                dest_col += cells_to_copy;
                if dest_col == new_cols {
                    dest_line += 1;
                    dest_col = 0;
                }
                src_col += cells_to_copy;
                if src_col == src_trimmed {
                    src_line += 1;
                    src_col = 0;
                }
                if dest_col == 0
                    && dest_line != 0
                    && dest_line < run_len
                    && self.lines[y + dest_line - 1].cells[new_cols - 1].width == 2
                {
                    let wide = self.lines[y + dest_line - 1].cells[new_cols - 1].clone();
                    self.lines[y + dest_line].cells[0] = wide;
                    self.lines[y + dest_line - 1].cells[new_cols - 1] = Cell::blank();
                    dest_col = 1;
                }
            }

            if dest_line < run_len {
                for cell in &mut self.lines[y + dest_line].cells[dest_col..new_cols] {
                    *cell = Cell::blank();
                }
            }

            let mut count_to_remove = 0usize;
            for i in (1..run_len).rev() {
                if i > dest_line || self.lines[y + i].trimmed_len() == 0 {
                    count_to_remove += 1;
                } else {
                    break;
                }
            }
            if count_to_remove > 0 {
                to_remove.push((y + run_len - count_to_remove, count_to_remove));
            }
            y = end;
        }

        if to_remove.is_empty() {
            return;
        }

        let mut count_removed = 0usize;
        for (start, count) in to_remove.into_iter().rev() {
            self.lines.drain(start..start + count);
            self.remove_marker_range(start, count);
            count_removed += count;
        }

        // Adjust viewport (Buffer.ts:341-362).
        for _ in 0..count_removed {
            if *ybase == 0 {
                self.cursor_y = self.cursor_y.saturating_sub(1);
                if self.lines.len() < new_rows {
                    self.lines.push_back(Line::blank(new_cols as u16, Color::Default));
                }
            } else {
                *ybase -= 1;
            }
        }
        if let Some(saved) = &mut self.saved {
            saved.y = saved.y.saturating_sub(count_removed as u16);
        }
    }

    /// xterm.js `Buffer.ts:_reflowSmaller` (lines 364-520). Returns lines trimmed from the top.
    fn reflow_smaller(
        &mut self,
        old_cols: usize,
        new_cols: usize,
        new_rows: usize,
        new_max_len: usize,
        ybase: &mut usize,
    ) -> usize {
        let mut to_insert: Vec<(usize, Vec<Line>)> = Vec::new();
        let mut count_to_insert = 0usize;
        let mut y = self.lines.len();
        while y > 0 {
            y -= 1;
            if !self.lines[y].wrapped && self.lines[y].trimmed_len() <= new_cols {
                continue;
            }
            let end = y;
            while self.lines[y].wrapped && y > 0 {
                y -= 1;
            }
            let start = y;
            let run_len = end - start + 1;

            let dest_lengths = reflow_smaller_new_line_lengths(&self.lines, start, run_len, old_cols, new_cols);
            if dest_lengths.is_empty() {
                continue;
            }
            let lines_to_add = dest_lengths.len().saturating_sub(run_len);
            let trimmed_lines = if *ybase == 0 && usize::from(self.cursor_y) != self.lines.len() - 1 {
                (usize::from(self.cursor_y) + lines_to_add).saturating_sub(new_max_len)
            } else {
                (self.lines.len() + lines_to_add).saturating_sub(new_max_len)
            };

            // Flatten trimmed cells of this wrapped run and redistribute per dest_lengths.
            let mut flat = Vec::new();
            for i in 0..run_len {
                let len = wrapped_line_trimmed_len(&self.lines, start, run_len, i, old_cols);
                flat.extend_from_slice(&self.lines[start + i].cells[..len]);
            }

            let mut new_lines = Vec::with_capacity(lines_to_add);
            for _ in 0..lines_to_add {
                let mut line = Line::blank(old_cols as u16, Color::Default);
                line.wrapped = true;
                new_lines.push(line);
            }

            let mut offset = 0usize;
            for (dest_idx, &len) in dest_lengths.iter().enumerate() {
                let dest = if dest_idx < run_len {
                    &mut self.lines[start + dest_idx]
                } else {
                    &mut new_lines[dest_idx - run_len]
                };
                dest.cells.fill(Cell::blank());
                let slice_end = (offset + len).min(flat.len());
                for (col, cell) in flat[offset..slice_end].iter().enumerate() {
                    dest.cells[col] = cell.clone();
                }
                offset = slice_end;
            }

            if !new_lines.is_empty() {
                to_insert.push((end + 1, new_lines));
                count_to_insert += lines_to_add;
            }

            // Adjust viewport (Buffer.ts:461-481).
            let viewport_adjustments = lines_to_add.saturating_sub(trimmed_lines);
            for _ in 0..viewport_adjustments {
                if *ybase == 0 {
                    if usize::from(self.cursor_y) < new_rows - 1 {
                        self.cursor_y += 1;
                        self.lines.pop_back();
                    } else {
                        *ybase += 1;
                    }
                } else if *ybase < (self.lines.len() + count_to_insert).min(new_max_len).saturating_sub(new_rows) {
                    *ybase += 1;
                }
            }
            if let Some(saved) = &mut self.saved {
                saved.y = saved
                    .y
                    .saturating_add(lines_to_add as u16)
                    .min((*ybase + new_rows - 1) as u16);
            }
        }

        if to_insert.is_empty() {
            return 0;
        }

        // `to_insert` is ordered from highest index to lowest, so inserting in order preserves earlier indices.
        for (idx, lines) in to_insert {
            let insert_at = idx.min(self.lines.len());
            let count = lines.len();
            for (offset, line) in lines.into_iter().enumerate() {
                self.lines.insert(insert_at + offset, line);
            }
            self.insert_marker_range(insert_at, count);
        }

        if self.lines.len() > new_max_len {
            let excess = self.lines.len() - new_max_len;
            self.lines.drain(..excess);
            self.trim_markers(excess);
            excess
        } else {
            0
        }
    }
}

struct ScreenState {
    cols: u16,
    rows: u16,
    max_scrollback: usize,
    primary: Buffer,
    alternate: Buffer,
    alt_active: bool,
    fg: Color,
    bg: Color,
    flags: Flags,
    cursor_visible: bool,
    cursor_style: Option<CursorShape>,
    cursor_blink: Option<bool>,
    autowrap: bool,
    insert_mode: bool,
    app_cursor: bool,
    bracketed_paste: bool,
    mouse_protocol: MouseProtocol,
    mouse_encoding: MouseEncoding,
    scroll_top: u16,
    scroll_bottom: u16,
    tab_stops: Vec<bool>,
    title: String,
    responses: Vec<u8>,
    /// Primary-buffer lines trimmed from the top since the last `take_trimmed_lines` call.
    trimmed_lines: usize,
    shell: CommandDetection,
}

impl ScreenState {
    fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Self {
            cols,
            rows,
            max_scrollback: scrollback,
            primary: Buffer::new(cols, rows, scrollback),
            alternate: Buffer::new(cols, rows, 0),
            alt_active: false,
            fg: Color::Default,
            bg: Color::Default,
            flags: Flags::default(),
            cursor_visible: true,
            cursor_style: None,
            cursor_blink: None,
            autowrap: true,
            insert_mode: false,
            app_cursor: false,
            bracketed_paste: false,
            mouse_protocol: MouseProtocol::None,
            mouse_encoding: MouseEncoding::Default,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            tab_stops: default_tab_stops(cols),
            title: String::new(),
            responses: Vec::new(),
            trimmed_lines: 0,
            shell: CommandDetection::default(),
        }
    }

    fn reset(&mut self) {
        let cols = self.cols;
        let rows = self.rows;
        let scrollback = self.max_scrollback;
        let responses = std::mem::take(&mut self.responses);
        let nonce = self.shell.nonce.take();
        *self = Self::new(cols, rows, scrollback);
        self.responses = responses;
        self.shell.nonce = nonce;
    }

    fn primary_cursor_abs_line(&self) -> usize {
        self.primary.scrollback_len(self.rows) + usize::from(self.primary.cursor_y)
    }

    fn handle_osc_633(&mut self, args: &[&[u8]]) {
        let Some(&cmd) = args.first() else {
            return;
        };
        self.shell.seen_shell_integration = true;
        match cmd {
            b"A" => {
                // Code-OSS `commandDetectionCapability.ts:305-322`.
                let abs_line = self.primary_cursor_abs_line();
                if let Some(last) = self.shell.commands.last_mut()
                    && let (Some(end_id), Some(exec_id)) = (last.end_marker, last.executed_marker)
                    && let (Some(end_line), Some(exec_line)) =
                        (self.primary.marker_line(end_id), self.primary.marker_line(exec_id))
                    && end_line == exec_line
                    && exec_line < abs_line
                {
                    let next_line = (exec_line + 1).min(self.primary.lines.len().saturating_sub(1));
                    self.primary.set_marker_line(end_id, next_line);
                }
                let marker = (!self.alt_active).then(|| self.primary.register_marker(abs_line));
                self.shell.current = CurrentCommand {
                    prompt_start_marker: marker,
                    ..CurrentCommand::default()
                };
                self.shell.needs_windows_start_recheck = false;
                self.shell.prompt_input.state = PromptInputState::Unknown;
            }
            b"B" => {
                // Code-OSS `commandDetectionCapability.ts:324-350`.
                let abs_line = self.primary_cursor_abs_line();
                let cursor_x = self.primary.cursor_x.min(self.cols.saturating_sub(1));
                let marker = (!self.alt_active).then(|| self.primary.register_marker(abs_line));
                self.shell.current.command_start_marker = marker;
                self.shell.current.command_start_x = cursor_x;
                self.shell.needs_windows_start_recheck = self.shell.is_windows_pty;
                self.shell.prompt_input.state = PromptInputState::Input;
            }
            b"C" => {
                // Code-OSS `commandDetectionCapability.ts:380-415`.
                let abs_line = self.primary_cursor_abs_line();
                let cursor_x = self.primary.cursor_x.min(self.cols.saturating_sub(1));
                let marker = (!self.alt_active).then(|| self.primary.register_marker(abs_line));
                self.shell.current.executed_marker = marker;
                self.shell.current.executed_x = cursor_x;
                self.shell.current.is_executed = true;
                self.shell.current.timestamp = now_unix_ms();
                self.shell.needs_windows_start_recheck = false;
                if self.shell.current.command_line.is_empty() {
                    self.sync_prompt_input();
                    self.shell.current.command_line = self.shell.prompt_input.value.trim().to_string();
                }
                self.shell.prompt_input.state = PromptInputState::Execute;
            }
            b"D" => {
                // Code-OSS `commandDetectionCapability.ts:417-500`.
                let exit_code = args
                    .get(1)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .filter(|s| !s.is_empty())
                    .and_then(|s| s.parse::<i32>().ok());
                if self.shell.current.command_start_marker.is_none()
                    && !self.shell.current.is_executed
                {
                    return;
                }
                let abs_line = self.primary_cursor_abs_line();
                let end_marker = (!self.alt_active).then(|| self.primary.register_marker(abs_line));
                let cur = std::mem::take(&mut self.shell.current);
                let duration_ms = (cur.timestamp > 0).then(|| now_unix_ms().saturating_sub(cur.timestamp));
                self.shell.commands.push(TerminalCommand {
                    prompt_start_marker: cur.prompt_start_marker,
                    command_start_marker: cur.command_start_marker,
                    command_start_x: cur.command_start_x,
                    executed_marker: cur.executed_marker,
                    executed_x: cur.executed_x,
                    end_marker,
                    exit_code,
                    command_line: cur.command_line,
                    is_trusted: cur.is_trusted,
                    cwd: self.shell.cwd.clone(),
                    timestamp: if cur.timestamp > 0 { cur.timestamp } else { now_unix_ms() },
                    duration_ms,
                });
                self.shell.needs_windows_start_recheck = false;
                self.shell.prompt_input.state = PromptInputState::Unknown;
            }
            b"E" => {
                // Code-OSS `shellIntegrationAddon.ts:502-512`.
                let raw = args
                    .get(1)
                    .map(|b| String::from_utf8_lossy(b))
                    .unwrap_or_default();
                let nonce = args
                    .get(2)
                    .map(|b| String::from_utf8_lossy(b).into_owned());
                let trusted = match (&self.shell.nonce, &nonce) {
                    (Some(expected), Some(got)) => expected == got,
                    _ => false,
                };
                self.shell.current.command_line = deserialize_osc_message(&raw);
                self.shell.current.is_trusted = trusted;
            }
            b"F" => {
                self.shell.current.has_continuation = true;
            }
            b"G" => {
                // Continuation prompt ended; user input resumes.
                if self.shell.prompt_input.state != PromptInputState::Execute {
                    self.shell.prompt_input.state = PromptInputState::Input;
                }
            }
            b"P" => {
                // Code-OSS `shellIntegrationAddon.ts:571-621`.
                let Some(arg0) = args.get(1) else {
                    return;
                };
                let decoded = deserialize_osc_message(&String::from_utf8_lossy(arg0));
                let Some((key, value)) = decoded.split_once('=') else {
                    return;
                };
                match key {
                    "Cwd" => self.shell.record_cwd(value.to_string()),
                    "IsWindows" => {
                        self.shell.is_windows_pty = value.eq_ignore_ascii_case("true");
                    }
                    "HasRichCommandDetection" => {
                        self.shell.has_rich_command_detection = value.eq_ignore_ascii_case("true");
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn sync_prompt_input(&mut self) {
        if self.alt_active || self.shell.prompt_input.state != PromptInputState::Input {
            return;
        }
        let Some(start_id) = self.shell.current.command_start_marker else {
            return;
        };
        let Some(start_line) = self.primary.marker_line(start_id) else {
            return;
        };
        let total = self.primary.lines.len();
        if start_line >= total {
            return;
        }
        let cursor_line = self.primary_cursor_abs_line().min(total.saturating_sub(1));
        let cursor_x = usize::from(self.primary.cursor_x.min(self.cols));
        let start_x = usize::from(self.shell.current.command_start_x).min(usize::from(self.cols));

        // Collect the logical line starting at `(start_line, start_x)` across wrapped lines.
        let mut end_line = start_line;
        while end_line + 1 < total && self.primary.lines[end_line + 1].wrapped {
            end_line += 1;
        }
        if cursor_line > end_line && self.shell.current.has_continuation {
            end_line = cursor_line;
        }

        let mut value = String::new();
        let mut cursor_index: Option<usize> = None;
        for y in start_line..=end_line {
            if y > start_line && !self.primary.lines[y].wrapped {
                if y == cursor_line && cursor_x == 0 && cursor_index.is_none() {
                    cursor_index = Some(value.len());
                }
                value.push('\n');
            }
            let cells = &self.primary.lines[y].cells;
            let col0 = if y == start_line { start_x.min(cells.len()) } else { 0 };
            let is_last_wrapped = y == end_line || !self.primary.lines[y + 1].wrapped;
            let trimmed = self.primary.lines[y].trimmed_len();
            let col_end = if is_last_wrapped {
                let min_end = if y == cursor_line { cursor_x } else { 0 };
                trimmed.max(min_end).min(cells.len())
            } else {
                cells.len()
            };
            for (c, cell) in cells.iter().enumerate().take(col_end).skip(col0) {
                if y == cursor_line && c == cursor_x && cursor_index.is_none() {
                    cursor_index = Some(value.len());
                }
                if cell.width > 0 {
                    value.push(cell.ch);
                    if let Some(extra) = &cell.combining {
                        value.push_str(extra);
                    }
                }
            }
            if y == cursor_line && cursor_index.is_none() {
                cursor_index = Some(value.len());
            }
        }
        let cursor_idx = cursor_index.unwrap_or(value.len()).min(value.len());
        let prefix = value[..cursor_idx].to_string();
        let suffix = value[cursor_idx..].to_string();
        self.shell.prompt_input.value = value;
        self.shell.prompt_input.cursor_index = cursor_idx;
        self.shell.prompt_input.prefix = prefix;
        self.shell.prompt_input.suffix = suffix;
    }

    fn buf(&self) -> &Buffer {
        if self.alt_active {
            &self.alternate
        } else {
            &self.primary
        }
    }

    fn buf_mut(&mut self) -> &mut Buffer {
        if self.alt_active {
            &mut self.alternate
        } else {
            &mut self.primary
        }
    }

    fn line_feed(&mut self) {
        let rows = self.rows;
        let cols = self.cols;
        let top = self.scroll_top;
        let bottom = self.scroll_bottom;
        let bg = self.bg;
        let alt = self.alt_active;
        let buf = self.buf_mut();
        if buf.cursor_y == bottom {
            let trimmed = buf.scroll_up(cols, rows, (top, bottom), 1, bg, true);
            if !alt {
                self.trimmed_lines += trimmed;
            }
        } else if buf.cursor_y + 1 < rows {
            buf.cursor_y += 1;
        }
    }

    fn reverse_index(&mut self) {
        let rows = self.rows;
        let cols = self.cols;
        let top = self.scroll_top;
        let bottom = self.scroll_bottom;
        let bg = self.bg;
        let buf = self.buf_mut();
        if buf.cursor_y == top {
            buf.scroll_down(cols, rows, top, bottom, 1, bg);
        } else if buf.cursor_y > 0 {
            buf.cursor_y -= 1;
        }
    }

    fn save_cursor(&mut self) {
        let fg = self.fg;
        let bg = self.bg;
        let flags = self.flags;
        let buf = self.buf_mut();
        buf.saved = Some(SavedCursor {
            x: buf.cursor_x,
            y: buf.cursor_y,
            fg,
            bg,
            flags,
        });
    }

    fn restore_cursor(&mut self) {
        let cols = self.cols;
        let rows = self.rows;
        if let Some(saved) = self.buf().saved {
            let buf = self.buf_mut();
            buf.cursor_x = saved.x.min(cols);
            buf.cursor_y = saved.y.min(rows - 1);
            self.fg = saved.fg;
            self.bg = saved.bg;
            self.flags = saved.flags;
        }
    }

    fn enter_alt_screen(&mut self) {
        if self.alt_active {
            return;
        }
        self.save_cursor();
        let (x, y) = (self.primary.cursor_x, self.primary.cursor_y);
        self.alternate = Buffer::new(self.cols, self.rows, 0);
        self.alternate.cursor_x = x;
        self.alternate.cursor_y = y;
        self.alt_active = true;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
    }

    fn leave_alt_screen(&mut self) {
        if !self.alt_active {
            return;
        }
        self.alt_active = false;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.restore_cursor();
    }

    fn erase_cell_overlap(cells: &mut [Cell], col: usize, bg: Color) {
        if col >= cells.len() {
            return;
        }
        if cells[col].width == 2 && col + 1 < cells.len() {
            cells[col + 1] = Cell::blank_with_bg(bg);
        } else if cells[col].width == 0 && col > 0 {
            cells[col - 1] = Cell::blank_with_bg(bg);
        }
    }

    fn put_char(&mut self, c: char) {
        let Some(w) = c.width() else {
            return;
        };
        let rows = self.rows;
        let cols = self.cols;

        if w == 0 {
            let buf = self.buf_mut();
            if buf.cursor_x > 0 {
                let y = buf.cursor_y;
                let mut col = usize::from(buf.cursor_x - 1).min(usize::from(cols) - 1);
                let line = buf.row_mut(rows, y);
                if line.cells[col].width == 0 && col > 0 {
                    col -= 1;
                }
                line.cells[col].push_combining(c);
            }
            return;
        }

        let width = w as u16;
        if width > cols {
            return;
        }

        if self.buf().cursor_x >= cols {
            if self.autowrap {
                self.buf_mut().cursor_x = 0;
                self.line_feed();
                let y = self.buf().cursor_y;
                self.buf_mut().row_mut(rows, y).wrapped = true;
            } else {
                self.buf_mut().cursor_x = cols - 1;
            }
        }

        if width == 2 && self.buf().cursor_x + 2 > cols {
            if self.autowrap {
                let y = self.buf().cursor_y;
                let col = usize::from(self.buf().cursor_x);
                let bg = self.bg;
                let line = self.buf_mut().row_mut(rows, y);
                Self::erase_cell_overlap(&mut line.cells, col, bg);
                line.cells[col] = Cell::blank_with_bg(bg);
                self.buf_mut().cursor_x = 0;
                self.line_feed();
                let ny = self.buf().cursor_y;
                self.buf_mut().row_mut(rows, ny).wrapped = true;
            } else {
                return;
            }
        }

        let fg = self.fg;
        let bg = self.bg;
        let flags = self.flags;
        let insert_mode = self.insert_mode;
        let buf = self.buf_mut();
        let col = usize::from(buf.cursor_x);
        let y = buf.cursor_y;
        let line = buf.row_mut(rows, y);

        if insert_mode {
            let shift = usize::from(width).min(line.cells.len() - col);
            line.cells[col..].rotate_right(shift);
            for cell in &mut line.cells[col..col + shift] {
                *cell = Cell::blank_with_bg(bg);
            }
        }

        Self::erase_cell_overlap(&mut line.cells, col, bg);
        if width == 2 {
            Self::erase_cell_overlap(&mut line.cells, col + 1, bg);
        }

        line.cells[col] = Cell {
            ch: c,
            combining: None,
            width: width as u8,
            fg,
            bg,
            flags,
        };
        if width == 2 {
            line.cells[col + 1] = Cell::continuation(fg, bg, flags);
        }

        buf.cursor_x += width;
    }

    fn apply_sgr(&mut self, params: &Params) {
        if params.is_empty() {
            self.fg = Color::Default;
            self.bg = Color::Default;
            self.flags = Flags::default();
            return;
        }
        let mut iter = params.iter();
        while let Some(sub) = iter.next() {
            if sub.len() > 1 {
                match sub[0] {
                    38 => {
                        if let Some(c) = parse_colon_color(&sub[1..]) {
                            self.fg = c;
                        }
                    }
                    48 => {
                        if let Some(c) = parse_colon_color(&sub[1..]) {
                            self.bg = c;
                        }
                    }
                    _ => {}
                }
                continue;
            }
            match sub[0] {
                0 => {
                    self.fg = Color::Default;
                    self.bg = Color::Default;
                    self.flags = Flags::default();
                }
                1 => self.flags.insert(Flags::BOLD),
                2 => self.flags.insert(Flags::DIM),
                3 => self.flags.insert(Flags::ITALIC),
                4 => self.flags.insert(Flags::UNDERLINE),
                5 | 6 => self.flags.insert(Flags::BLINK),
                7 => self.flags.insert(Flags::INVERSE),
                8 => self.flags.insert(Flags::INVISIBLE),
                9 => self.flags.insert(Flags::STRIKETHROUGH),
                22 => {
                    self.flags.remove(Flags::BOLD);
                    self.flags.remove(Flags::DIM);
                }
                23 => self.flags.remove(Flags::ITALIC),
                24 => self.flags.remove(Flags::UNDERLINE),
                25 => self.flags.remove(Flags::BLINK),
                27 => self.flags.remove(Flags::INVERSE),
                28 => self.flags.remove(Flags::INVISIBLE),
                29 => self.flags.remove(Flags::STRIKETHROUGH),
                30..=37 => self.fg = Color::Indexed((sub[0] - 30) as u8),
                38 => {
                    if let Some(c) = parse_semicolon_color(&mut iter) {
                        self.fg = c;
                    }
                }
                39 => self.fg = Color::Default,
                40..=47 => self.bg = Color::Indexed((sub[0] - 40) as u8),
                48 => {
                    if let Some(c) = parse_semicolon_color(&mut iter) {
                        self.bg = c;
                    }
                }
                49 => self.bg = Color::Default,
                53 => self.flags.insert(Flags::OVERLINE),
                55 => self.flags.remove(Flags::OVERLINE),
                90..=97 => self.fg = Color::Indexed((sub[0] - 90 + 8) as u8),
                100..=107 => self.bg = Color::Indexed((sub[0] - 100 + 8) as u8),
                _ => {}
            }
        }
    }

    fn soft_reset(&mut self) {
        // xterm.js `InputHandler.ts:softReset` (DECSTR, CSI ! p).
        self.cursor_visible = true;
        self.cursor_style = None;
        self.cursor_blink = None;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.fg = Color::Default;
        self.bg = Color::Default;
        self.flags = Flags::default();
        self.app_cursor = false;
        self.bracketed_paste = false;
        self.insert_mode = false;
        self.autowrap = true;
        self.mouse_protocol = MouseProtocol::None;
        self.mouse_encoding = MouseEncoding::Default;
        self.buf_mut().saved = None;
    }

    fn set_private_mode(&mut self, mode: u16, enabled: bool) {
        // xterm.js `InputHandler.ts:1976-2009` (DECSET) and `:2235-2255` (DECRST).
        match mode {
            1 => self.app_cursor = enabled,
            7 => self.autowrap = enabled,
            9 => self.mouse_protocol = if enabled { MouseProtocol::X10 } else { MouseProtocol::None },
            25 => self.cursor_visible = enabled,
            1000 => self.mouse_protocol = if enabled { MouseProtocol::Vt200 } else { MouseProtocol::None },
            1002 => self.mouse_protocol = if enabled { MouseProtocol::Drag } else { MouseProtocol::None },
            1003 => self.mouse_protocol = if enabled { MouseProtocol::Any } else { MouseProtocol::None },
            1005 | 1015 => {} // unsupported in xterm.js (#2507)
            1006 => self.mouse_encoding = if enabled { MouseEncoding::Sgr } else { MouseEncoding::Default },
            1016 => self.mouse_encoding = if enabled { MouseEncoding::SgrPixels } else { MouseEncoding::Default },
            1049 => {
                if enabled {
                    self.enter_alt_screen();
                } else {
                    self.leave_alt_screen();
                }
            }
            2004 => self.bracketed_paste = enabled,
            _ => {}
        }
    }
}

fn default_tab_stops(cols: u16) -> Vec<bool> {
    let mut stops = vec![false; usize::from(cols)];
    let mut x = 8usize;
    while x < stops.len() {
        stops[x] = true;
        x += 8;
    }
    stops
}

fn parse_colon_color(args: &[u16]) -> Option<Color> {
    match *args.first()? {
        5 => Some(Color::Indexed(*args.get(1)? as u8)),
        2 => {
            if args.len() >= 5 {
                Some(Color::Rgb(args[2] as u8, args[3] as u8, args[4] as u8))
            } else if args.len() >= 4 {
                Some(Color::Rgb(args[1] as u8, args[2] as u8, args[3] as u8))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn parse_semicolon_color<'a>(iter: &mut impl Iterator<Item = &'a [u16]>) -> Option<Color> {
    match iter.next()?[0] {
        5 => Some(Color::Indexed(iter.next()?[0] as u8)),
        2 => {
            let r = iter.next()?[0] as u8;
            let g = iter.next()?[0] as u8;
            let b = iter.next()?[0] as u8;
            Some(Color::Rgb(r, g, b))
        }
        _ => None,
    }
}

fn param_or(params: &Params, idx: usize, default: u16) -> u16 {
    params
        .iter()
        .nth(idx)
        .and_then(|s| s.first().copied())
        .filter(|&v| v != 0)
        .unwrap_or(default)
}

fn param_raw(params: &Params, idx: usize, default: u16) -> u16 {
    params
        .iter()
        .nth(idx)
        .and_then(|s| s.first().copied())
        .unwrap_or(default)
}

impl Perform for ScreenState {
    fn print(&mut self, c: char) {
        self.put_char(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x08 => {
                // BS
                let cols = self.cols;
                let buf = self.buf_mut();
                if buf.cursor_x >= cols {
                    buf.cursor_x = cols.saturating_sub(2);
                } else {
                    buf.cursor_x = buf.cursor_x.saturating_sub(1);
                }
            }
            0x09 => {
                // HT
                let cols = self.cols;
                let start = usize::from(self.buf().cursor_x) + 1;
                let next = (start..usize::from(cols))
                    .find(|&x| self.tab_stops[x])
                    .unwrap_or(usize::from(cols - 1));
                self.buf_mut().cursor_x = next as u16;
            }
            0x0A..=0x0C => {
                // LF, VT, FF
                self.line_feed();
            }
            0x0D => {
                // CR
                self.buf_mut().cursor_x = 0;
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        if !intermediates.is_empty() {
            return;
        }
        match byte {
            b'7' => self.save_cursor(),
            b'8' => self.restore_cursor(),
            b'D' => self.line_feed(),
            b'E' => {
                self.buf_mut().cursor_x = 0;
                self.line_feed();
            }
            b'H' => {
                let x = usize::from(self.buf().cursor_x.min(self.cols - 1));
                self.tab_stops[x] = true;
            }
            b'M' => self.reverse_index(),
            b'c' => self.reset(),
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        if params.len() >= 2 && (params[0] == b"0" || params[0] == b"2") {
            let mut joined = Vec::new();
            for (i, part) in params[1..].iter().enumerate() {
                if i > 0 {
                    joined.push(b';');
                }
                joined.extend_from_slice(part);
            }
            self.title = String::from_utf8_lossy(&joined).into_owned();
        } else if params.len() >= 2 && params[0] == b"633" {
            self.handle_osc_633(&params[1..]);
        } else if params.len() >= 2 && params[0] == b"7" {
            let mut joined = Vec::new();
            for (i, part) in params[1..].iter().enumerate() {
                if i > 0 {
                    joined.push(b';');
                }
                joined.extend_from_slice(part);
            }
            if let Some(cwd) = parse_osc7_cwd(&String::from_utf8_lossy(&joined)) {
                self.shell.record_cwd(cwd);
            }
        } else if params.len() >= 3 && params[0] == b"9" && params[1] == b"9" {
            let mut joined = Vec::new();
            for (i, part) in params[2..].iter().enumerate() {
                if i > 0 {
                    joined.push(b';');
                }
                joined.extend_from_slice(part);
            }
            if let Some(cwd) = parse_osc9_9_cwd(&String::from_utf8_lossy(&joined)) {
                self.shell.record_cwd(cwd);
            }
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        if intermediates == b"?" {
            match action {
                'h' | 'l' => {
                    let enabled = action == 'h';
                    for sub in params.iter() {
                        if let Some(&mode) = sub.first() {
                            self.set_private_mode(mode, enabled);
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if intermediates == b"!" && action == 'p' {
            self.soft_reset();
            return;
        }
        if intermediates == b" " && action == 'q' {
            // DECSCUSR: xterm.js `InputHandler.ts:2857-2881`.
            let p = param_raw(params, 0, 1);
            match p {
                0 => {
                    self.cursor_style = None;
                    self.cursor_blink = None;
                }
                1 | 2 => {
                    self.cursor_style = Some(CursorShape::Block);
                    self.cursor_blink = Some(p == 1);
                }
                3 | 4 => {
                    self.cursor_style = Some(CursorShape::Underline);
                    self.cursor_blink = Some(p == 3);
                }
                5 | 6 => {
                    self.cursor_style = Some(CursorShape::Bar);
                    self.cursor_blink = Some(p == 5);
                }
                _ => {}
            }
            return;
        }
        if !intermediates.is_empty() {
            return;
        }

        let cols = self.cols;
        let rows = self.rows;
        match action {
            'A' => {
                // CUU
                let n = param_or(params, 0, 1);
                let top = self.scroll_top;
                let buf = self.buf_mut();
                let limit = if buf.cursor_y >= top { top } else { 0 };
                buf.cursor_y = buf.cursor_y.saturating_sub(n).max(limit);
                buf.cursor_x = buf.cursor_x.min(cols - 1);
            }
            'B' => {
                // CUD
                let n = param_or(params, 0, 1);
                let bottom = self.scroll_bottom;
                let buf = self.buf_mut();
                let limit = if buf.cursor_y <= bottom {
                    bottom
                } else {
                    rows - 1
                };
                buf.cursor_y = buf.cursor_y.saturating_add(n).min(limit);
                buf.cursor_x = buf.cursor_x.min(cols - 1);
            }
            'C' => {
                // CUF
                let n = param_or(params, 0, 1);
                let buf = self.buf_mut();
                buf.cursor_x = buf.cursor_x.saturating_add(n).min(cols - 1);
            }
            'D' => {
                // CUB
                let n = param_or(params, 0, 1);
                let buf = self.buf_mut();
                let x = buf.cursor_x.min(cols - 1);
                buf.cursor_x = x.saturating_sub(n);
            }
            'E' => {
                // CNL
                let n = param_or(params, 0, 1);
                let bottom = self.scroll_bottom;
                let buf = self.buf_mut();
                let limit = if buf.cursor_y <= bottom {
                    bottom
                } else {
                    rows - 1
                };
                buf.cursor_y = buf.cursor_y.saturating_add(n).min(limit);
                buf.cursor_x = 0;
            }
            'F' => {
                // CPL
                let n = param_or(params, 0, 1);
                let top = self.scroll_top;
                let buf = self.buf_mut();
                let limit = if buf.cursor_y >= top { top } else { 0 };
                buf.cursor_y = buf.cursor_y.saturating_sub(n).max(limit);
                buf.cursor_x = 0;
            }
            'G' => {
                // CHA
                let col = param_or(params, 0, 1).saturating_sub(1).min(cols - 1);
                self.buf_mut().cursor_x = col;
            }
            'H' | 'f' => {
                // CUP / HVP
                let row = param_or(params, 0, 1).saturating_sub(1).min(rows - 1);
                let col = param_or(params, 1, 1).saturating_sub(1).min(cols - 1);
                let buf = self.buf_mut();
                buf.cursor_y = row;
                buf.cursor_x = col;
            }
            'd' => {
                // VPA
                let row = param_or(params, 0, 1).saturating_sub(1).min(rows - 1);
                let buf = self.buf_mut();
                buf.cursor_y = row;
                buf.cursor_x = buf.cursor_x.min(cols - 1);
            }
            'J' => {
                // ED
                let mode = param_raw(params, 0, 0);
                let bg = self.bg;
                let buf = self.buf_mut();
                let cx = usize::from(buf.cursor_x.min(cols - 1));
                let cy = buf.cursor_y;
                match mode {
                    0 => {
                        let line = buf.row_mut(rows, cy);
                        for cell in &mut line.cells[cx..] {
                            *cell = Cell::blank_with_bg(bg);
                        }
                        for y in (cy + 1)..rows {
                            *buf.row_mut(rows, y) = Line::blank(cols, bg);
                        }
                    }
                    1 => {
                        for y in 0..cy {
                            *buf.row_mut(rows, y) = Line::blank(cols, bg);
                        }
                        let line = buf.row_mut(rows, cy);
                        line.wrapped = false;
                        for cell in &mut line.cells[..=cx] {
                            *cell = Cell::blank_with_bg(bg);
                        }
                    }
                    2 => {
                        for y in 0..rows {
                            *buf.row_mut(rows, y) = Line::blank(cols, bg);
                        }
                    }
                    3 => {
                        let sb = buf.scrollback_len(rows);
                        buf.lines.drain(..sb);
                        buf.trim_markers(sb);
                        if !self.alt_active {
                            self.trimmed_lines += sb;
                        }
                    }
                    _ => {}
                }
            }
            'K' => {
                // EL
                let mode = param_raw(params, 0, 0);
                let bg = self.bg;
                let buf = self.buf_mut();
                let cx = usize::from(buf.cursor_x.min(cols - 1));
                let cy = buf.cursor_y;
                let line = buf.row_mut(rows, cy);
                match mode {
                    0 => {
                        for cell in &mut line.cells[cx..] {
                            *cell = Cell::blank_with_bg(bg);
                        }
                    }
                    1 => {
                        for cell in &mut line.cells[..=cx] {
                            *cell = Cell::blank_with_bg(bg);
                        }
                    }
                    2 => {
                        for cell in &mut line.cells {
                            *cell = Cell::blank_with_bg(bg);
                        }
                    }
                    _ => {}
                }
            }
            'X' => {
                // ECH
                let n = usize::from(param_or(params, 0, 1));
                let bg = self.bg;
                let buf = self.buf_mut();
                let cx = usize::from(buf.cursor_x.min(cols - 1));
                let cy = buf.cursor_y;
                let end = (cx + n).min(usize::from(cols));
                let line = buf.row_mut(rows, cy);
                for cell in &mut line.cells[cx..end] {
                    *cell = Cell::blank_with_bg(bg);
                }
            }
            '@' => {
                // ICH
                let n = usize::from(param_or(params, 0, 1));
                let bg = self.bg;
                let buf = self.buf_mut();
                let cx = usize::from(buf.cursor_x.min(cols - 1));
                let cy = buf.cursor_y;
                let line = buf.row_mut(rows, cy);
                let shift = n.min(line.cells.len() - cx);
                line.cells[cx..].rotate_right(shift);
                for cell in &mut line.cells[cx..cx + shift] {
                    *cell = Cell::blank_with_bg(bg);
                }
            }
            'P' => {
                // DCH
                let n = usize::from(param_or(params, 0, 1));
                let bg = self.bg;
                let buf = self.buf_mut();
                let cx = usize::from(buf.cursor_x.min(cols - 1));
                let cy = buf.cursor_y;
                let line = buf.row_mut(rows, cy);
                let len = line.cells.len();
                let shift = n.min(len - cx);
                line.cells[cx..].rotate_left(shift);
                for cell in &mut line.cells[len - shift..len] {
                    *cell = Cell::blank_with_bg(bg);
                }
            }
            'L' => {
                // IL
                let n = param_or(params, 0, 1);
                let top = self.scroll_top;
                let bottom = self.scroll_bottom;
                let bg = self.bg;
                let buf = self.buf_mut();
                if buf.cursor_y >= top && buf.cursor_y <= bottom {
                    let y = buf.cursor_y;
                    buf.scroll_down(cols, rows, y, bottom, n, bg);
                    buf.cursor_x = 0;
                }
            }
            'M' => {
                // DL
                let n = param_or(params, 0, 1);
                let top = self.scroll_top;
                let bottom = self.scroll_bottom;
                let bg = self.bg;
                let buf = self.buf_mut();
                if buf.cursor_y >= top && buf.cursor_y <= bottom {
                    let y = buf.cursor_y;
                    buf.scroll_up(cols, rows, (y, bottom), n, bg, false);
                    buf.cursor_x = 0;
                }
            }
            'S' => {
                // SU
                let n = param_or(params, 0, 1);
                let top = self.scroll_top;
                let bottom = self.scroll_bottom;
                let bg = self.bg;
                self.buf_mut()
                    .scroll_up(cols, rows, (top, bottom), n, bg, false);
            }
            'T' => {
                // SD
                let n = param_or(params, 0, 1);
                let top = self.scroll_top;
                let bottom = self.scroll_bottom;
                let bg = self.bg;
                self.buf_mut().scroll_down(cols, rows, top, bottom, n, bg);
            }
            'r' => {
                // DECSTBM
                let top = param_or(params, 0, 1).saturating_sub(1);
                let bottom = param_or(params, 1, rows).saturating_sub(1).min(rows - 1);
                if top < bottom {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                }
                let buf = self.buf_mut();
                buf.cursor_x = 0;
                buf.cursor_y = 0;
            }
            'm' => self.apply_sgr(params),
            'h' | 'l' => {
                let enabled = action == 'h';
                for sub in params.iter() {
                    if let Some(&4) = sub.first() {
                        self.insert_mode = enabled;
                    }
                }
            }
            'g' => {
                // TBC
                match param_raw(params, 0, 0) {
                    0 => {
                        let x = usize::from(self.buf().cursor_x.min(cols - 1));
                        self.tab_stops[x] = false;
                    }
                    3 => {
                        self.tab_stops.fill(false);
                    }
                    _ => {}
                }
            }
            'n' => {
                // DSR
                if param_raw(params, 0, 0) == 6 {
                    let buf = self.buf();
                    let resp = format!(
                        "\x1b[{};{}R",
                        buf.cursor_y + 1,
                        buf.cursor_x.min(cols - 1) + 1
                    );
                    self.responses.extend_from_slice(resp.as_bytes());
                }
            }
            'c' => {
                // DA
                if param_raw(params, 0, 0) == 0 {
                    self.responses.extend_from_slice(b"\x1b[?1;2c");
                }
            }
            's' => self.save_cursor(),
            'u' => self.restore_cursor(),
            _ => {}
        }
    }
}

/// Virtual terminal screen state fed by a `vte::Parser`.
pub struct Screen {
    parser: Parser,
    state: ScreenState,
}

impl Screen {
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        Self {
            parser: Parser::new(),
            state: ScreenState::new(cols, rows, scrollback),
        }
    }

    pub fn advance(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.state, bytes);
        if self.state.shell.prompt_input.state == PromptInputState::Input {
            self.state.sync_prompt_input();
        }
    }

    pub fn set_nonce(&mut self, nonce: Option<String>) {
        self.state.shell.nonce = nonce;
    }

    pub fn command_detection(&self) -> &CommandDetection {
        &self.state.shell
    }

    pub fn command_detection_mut(&mut self) -> &mut CommandDetection {
        &mut self.state.shell
    }

    pub fn marker_line(&self, id: MarkerId) -> Option<usize> {
        self.state.primary.marker_line(id)
    }

    /// Code-OSS `WindowsPtyHeuristics` (`commandDetectionCapability.ts:810-890`):
    /// under ConPTY, OSC 633;B can arrive before ConPTY moves the cursor to the prompt line.
    /// Re-checks the command start marker against the live primary cursor and returns true if still pending.
    pub fn recheck_windows_command_start(&mut self) -> bool {
        if !self.state.shell.needs_windows_start_recheck || self.state.alt_active {
            self.state.shell.needs_windows_start_recheck = false;
            return false;
        }
        let Some(marker_id) = self.state.shell.current.command_start_marker else {
            self.state.shell.needs_windows_start_recheck = false;
            return false;
        };
        let abs_line = self.state.primary_cursor_abs_line();
        let cursor_x = self.state.primary.cursor_x.min(self.state.cols.saturating_sub(1));
        if let Some(prev_line) = self.state.primary.marker_line(marker_id) {
            let prev_empty = self.state.primary.lines[prev_line].trimmed_len() == 0;
            let cur_non_empty = self.state.primary.lines[abs_line].trimmed_len() > 0;
            if (abs_line != prev_line && (prev_empty || cur_non_empty))
                || (abs_line == prev_line && cursor_x != self.state.shell.current.command_start_x && prev_empty)
            {
                self.state.primary.set_marker_line(marker_id, abs_line);
                self.state.shell.current.command_start_x = cursor_x;
                if let Some(prompt_id) = self.state.shell.current.prompt_start_marker
                    && self.state.primary.marker_line(prompt_id).is_some_and(|p| p > abs_line)
                {
                    self.state.primary.set_marker_line(prompt_id, abs_line);
                }
                self.state.sync_prompt_input();
            }
            if cur_non_empty {
                self.state.shell.needs_windows_start_recheck = false;
                return false;
            }
        }
        true
    }

    /// Returns the command (finished or current executing) owning `line` (`commandDetectionCapability.ts:255-285`).
    pub fn get_command_for_line(&self, line: usize) -> Option<CommandRef<'_>> {
        let shell = &self.state.shell;
        if let Some(start_id) = shell.current.prompt_start_marker.or(shell.current.command_start_marker)
            && let Some(start_line) = self.marker_line(start_id)
            && line >= start_line
        {
            return Some(CommandRef::Current(&shell.current));
        }
        for (idx, cmd) in shell.commands.iter().enumerate().rev() {
            let start_line = cmd
                .prompt_start_marker
                .and_then(|m| self.marker_line(m))
                .or_else(|| cmd.command_start_marker.and_then(|m| self.marker_line(m)));
            let Some(start) = start_line else {
                continue;
            };
            if line < start {
                continue;
            }
            if let Some(end) = cmd.end_marker.and_then(|m| self.marker_line(m))
                && line > end
            {
                continue;
            }
            return Some(CommandRef::Finished(idx, cmd));
        }
        None
    }

    /// Number of rows occupied by the prompt (`terminalCommand.ts:getPromptRowCount`).
    pub fn command_prompt_row_count(
        &self,
        prompt_start: Option<MarkerId>,
        command_start: Option<MarkerId>,
    ) -> usize {
        let Some(cmd_line) = command_start.and_then(|m| self.marker_line(m)) else {
            return 1;
        };
        let prompt_line = prompt_start
            .and_then(|m| self.marker_line(m))
            .unwrap_or(cmd_line);
        cmd_line.saturating_sub(prompt_line) + 1
    }

    /// Number of rows occupied by the command input (`terminalCommand.ts:getCommandRowCount`).
    pub fn command_row_count(
        &self,
        command_start: Option<MarkerId>,
        executed: Option<MarkerId>,
    ) -> usize {
        let Some(cmd_line) = command_start.and_then(|m| self.marker_line(m)) else {
            return 1;
        };
        let Some(exec_line) = executed.and_then(|m| self.marker_line(m)) else {
            return 1;
        };
        exec_line.saturating_sub(cmd_line).max(1)
    }

    /// True if `cmd` has at least one output line between `executed_marker` and `end_marker`.
    pub fn command_has_output(&self, cmd: &TerminalCommand) -> bool {
        let (Some(exec), Some(end)) = (
            cmd.executed_marker.and_then(|m| self.marker_line(m)),
            cmd.end_marker.and_then(|m| self.marker_line(m)),
        ) else {
            return false;
        };
        end > exec
    }

    /// Extracts the output text of `cmd` (lines `[executed_line .. end_line)`).
    pub fn command_output(&self, cmd: &TerminalCommand) -> Option<String> {
        let exec = cmd.executed_marker.and_then(|m| self.marker_line(m))?;
        let end = cmd.end_marker.and_then(|m| self.marker_line(m))?;
        if end <= exec || exec >= self.state.primary.lines.len() {
            return None;
        }
        let last = (end - 1).min(self.state.primary.lines.len() - 1);
        Some(self.text_range((exec, 0), (last, self.state.cols)))
    }

    pub fn take_responses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.state.responses)
    }

    /// Returns and resets how many primary-buffer lines were trimmed from the top.
    pub fn take_trimmed_lines(&mut self) -> usize {
        std::mem::take(&mut self.state.trimmed_lines)
    }

    /// VS Code's "Clear": the cursor's line becomes the first line; everything else, scrollback included, goes.
    // shortcut: ConPTY isn't told, so a full repaint from it can bring old rows back; call ClearPseudoConsole if users see that.
    pub fn clear(&mut self) {
        let (cols, rows) = (self.state.cols, self.state.rows);
        let scrollback = self.scrollback_len();
        let alt = self.state.alt_active;
        let buf = if alt { &mut self.state.alternate } else { &mut self.state.primary };
        let keep_line = scrollback + usize::from(buf.cursor_y);
        let mut line = buf.lines.remove(keep_line).expect("cursor line");
        line.wrapped = false;
        buf.lines.clear();
        buf.lines.push_back(line);
        buf.lines.resize_with(usize::from(rows), || Line::blank(cols, Color::Default));
        buf.cursor_y = 0;
        buf.clear_markers_except_line(keep_line);
        if !alt {
            self.state.shell.commands.retain(|c| {
                c.command_start_marker
                    .is_some_and(|m| self.state.primary.marker_line(m).is_some())
            });
            if self
                .state
                .shell
                .current
                .command_start_marker
                .is_some_and(|m| self.state.primary.marker_line(m).is_none())
            {
                self.state.shell.clear_commands();
            }
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let old_cols = self.state.cols;
        let old_rows = self.state.rows;
        let cols = cols.max(1);
        let rows = rows.max(1);
        self.state.cols = cols;
        self.state.rows = rows;
        let trimmed = self.state.primary.resize(old_cols, old_rows, cols, rows, false);
        self.state.trimmed_lines += trimmed;
        let _ = self.state.alternate.resize(old_cols, old_rows, cols, rows, true);
        self.state.scroll_top = 0;
        self.state.scroll_bottom = rows - 1;
        self.state.tab_stops = default_tab_stops(cols);
    }

    pub fn cols(&self) -> u16 {
        self.state.cols
    }

    pub fn rows(&self) -> u16 {
        self.state.rows
    }

    pub fn scrollback_len(&self) -> usize {
        self.state.buf().scrollback_len(self.state.rows)
    }

    pub fn line(&self, index: usize) -> &[Cell] {
        &self.state.buf().lines[index].cells
    }

    pub fn is_wrapped(&self, index: usize) -> bool {
        self.state.buf().lines[index].wrapped
    }

    pub fn cursor(&self) -> (u16, u16) {
        let buf = self.state.buf();
        (buf.cursor_x, buf.cursor_y)
    }

    pub fn cursor_visible(&self) -> bool {
        self.state.cursor_visible
    }

    pub fn cursor_style(&self) -> Option<CursorShape> {
        self.state.cursor_style
    }

    pub fn cursor_blink(&self) -> Option<bool> {
        self.state.cursor_blink
    }

    pub fn title(&self) -> &str {
        &self.state.title
    }

    pub fn modes(&self) -> Modes {
        Modes {
            app_cursor: self.state.app_cursor,
            bracketed_paste: self.state.bracketed_paste,
            alt_screen: self.state.alt_active,
            mouse_protocol: self.state.mouse_protocol,
            mouse_encoding: self.state.mouse_encoding,
        }
    }

    pub fn text_range(&self, start: (usize, u16), end: (usize, u16)) -> String {
        if start >= end {
            return String::new();
        }
        let buf = self.state.buf();
        let last_line = end.0.min(buf.lines.len().saturating_sub(1));
        if start.0 > last_line {
            return String::new();
        }
        let mut out = String::new();
        for y in start.0..=last_line {
            let line = &buf.lines[y];
            let col_start = if y == start.0 {
                usize::from(start.1).min(line.cells.len())
            } else {
                0
            };
            let col_end = if y == end.0 {
                usize::from(end.1).min(line.cells.len())
            } else {
                line.cells.len()
            };
            let mut seg = String::new();
            for cell in &line.cells[col_start..col_end] {
                if cell.width > 0 {
                    seg.push(cell.ch);
                    if let Some(extra) = &cell.combining {
                        seg.push_str(extra);
                    }
                }
            }
            if y < last_line {
                if buf.lines[y + 1].wrapped {
                    out.push_str(&seg);
                } else {
                    out.push_str(seg.trim_end_matches(' '));
                    out.push('\n');
                }
            } else if end.1 >= self.state.cols {
                out.push_str(seg.trim_end_matches(' '));
            } else {
                out.push_str(&seg);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_utf8_across_advance() {
        let mut screen = Screen::new(10, 3, 10);
        let bytes = "é".as_bytes();
        assert_eq!(bytes.len(), 2);
        screen.advance(&bytes[..1]);
        screen.advance(&bytes[1..]);
        assert_eq!(screen.line(0)[0].text(), "é");
        assert_eq!(screen.line(0)[0].ch, 'é');
        assert_eq!(screen.line(0)[0].width, 1);
    }

    #[test]
    fn resize_clamps_cursor() {
        let mut screen = Screen::new(80, 24, 10);
        screen.advance(b"\x1b[24;80H");
        assert_eq!(screen.cursor(), (79, 23));
        screen.resize(40, 10);
        assert_eq!(screen.cursor(), (39, 9));
    }

    #[test]
    fn text_range_joins_wrapped_lines() {
        let mut screen = Screen::new(10, 3, 10);
        screen.advance(b"abcdefghijkl");
        assert_eq!(screen.text_range((0, 0), (1, 2)), "abcdefghijkl");
    }

    fn line_str(screen: &Screen, idx: usize) -> String {
        screen
            .line(idx)
            .iter()
            .filter(|c| c.width > 0)
            .map(|c| c.ch)
            .collect::<String>()
            .trim_end_matches(' ')
            .to_string()
    }

    #[test]
    fn reflow_widen_and_narrow() {
        let mut screen = Screen::new(80, 10, 100);
        screen.advance(&[b'a'; 100]);
        assert_eq!(line_str(&screen, 0).len(), 80);
        assert_eq!(line_str(&screen, 1).len(), 20);
        assert!(screen.is_wrapped(1));
        assert_eq!(screen.cursor(), (20, 1));

        // Widen to 120: unwraps into a single line, cursor moves up to row 0.
        screen.resize(120, 10);
        assert_eq!(line_str(&screen, 0).len(), 100);
        assert_eq!(line_str(&screen, 1), "");
        assert!(!screen.is_wrapped(1));
        assert_eq!(screen.cursor().1, 0);

        // Narrow to 40: wraps into 3 lines (40, 40, 20), cursor moves down to row 2.
        screen.resize(40, 10);
        assert_eq!(line_str(&screen, 0).len(), 40);
        assert_eq!(line_str(&screen, 1).len(), 40);
        assert_eq!(line_str(&screen, 2).len(), 20);
        assert!(!screen.is_wrapped(0));
        assert!(screen.is_wrapped(1));
        assert!(screen.is_wrapped(2));
        assert_eq!(screen.cursor().1, 2);
    }

    #[test]
    fn reflow_wide_char_does_not_split() {
        let mut screen = Screen::new(6, 5, 20);
        // "aaa界b" = 3 + 2 + 1 = 6 cells on one line
        screen.advance("aaa界b".as_bytes());
        assert_eq!(line_str(&screen, 0), "aaa界b");

        // Narrow to 4 cols: "aaa" (3 cells, wide char '界' would split at col 3 -> moves to next line)
        screen.resize(4, 5);
        assert_eq!(line_str(&screen, 0), "aaa");
        assert_eq!(line_str(&screen, 1), "界b");
        assert!(screen.is_wrapped(1));

        // Widen back to 6 cols: rejoins cleanly into "aaa界b"
        screen.resize(6, 5);
        assert_eq!(line_str(&screen, 0), "aaa界b");
        assert!(!screen.is_wrapped(1));
    }

    #[test]
    fn reflow_alt_screen_does_not_reflow() {
        let mut screen = Screen::new(10, 5, 20);
        screen.advance(b"\x1b[?1049h");
        screen.advance(b"abcdefghijkl");
        assert_eq!(line_str(&screen, 0), "abcdefghij");
        assert_eq!(line_str(&screen, 1), "kl");

        // Widen: alt buffer must NOT unwrap.
        screen.resize(20, 5);
        assert_eq!(line_str(&screen, 0), "abcdefghij");
        assert_eq!(line_str(&screen, 1), "kl");
    }

    #[test]
    fn resize_rows_shrink_pops_blanks_then_scrolls() {
        let mut screen = Screen::new(10, 5, 20);
        screen.advance(b"L0\r\nL1\r\nL2");
        assert_eq!(screen.cursor(), (2, 2));
        assert_eq!(screen.scrollback_len(), 0);

        // Shrink 5 -> 3: 2 blank lines below cursor are popped, scrollback stays 0.
        screen.resize(10, 3);
        assert_eq!(screen.scrollback_len(), 0);
        assert_eq!(screen.cursor().1, 2);
        assert_eq!(line_str(&screen, 0), "L0");

        // Shrink 3 -> 2: cursor is on bottom row (2), so L0 moves to scrollback.
        screen.resize(10, 2);
        assert_eq!(screen.scrollback_len(), 1);
        assert_eq!(screen.cursor().1, 1);
        assert_eq!(line_str(&screen, 0), "L0");
        assert_eq!(line_str(&screen, 1), "L1");
        assert_eq!(line_str(&screen, 2), "L2");
    }

    #[test]
    fn mouse_modes_parse_and_reset() {
        let mut screen = Screen::new(80, 24, 10);
        assert_eq!(screen.modes().mouse_protocol, MouseProtocol::None);
        assert_eq!(screen.modes().mouse_encoding, MouseEncoding::Default);

        screen.advance(b"\x1b[?9h");
        assert_eq!(screen.modes().mouse_protocol, MouseProtocol::X10);
        screen.advance(b"\x1b[?1000h");
        assert_eq!(screen.modes().mouse_protocol, MouseProtocol::Vt200);
        screen.advance(b"\x1b[?1002h");
        assert_eq!(screen.modes().mouse_protocol, MouseProtocol::Drag);
        screen.advance(b"\x1b[?1003h");
        assert_eq!(screen.modes().mouse_protocol, MouseProtocol::Any);

        // 1005 / 1015 ignored; 1006 SGR, 1016 SGR-pixels.
        screen.advance(b"\x1b[?1005h\x1b[?1015h");
        assert_eq!(screen.modes().mouse_encoding, MouseEncoding::Default);
        screen.advance(b"\x1b[?1006h");
        assert_eq!(screen.modes().mouse_encoding, MouseEncoding::Sgr);
        screen.advance(b"\x1b[?1016h");
        assert_eq!(screen.modes().mouse_encoding, MouseEncoding::SgrPixels);

        // DECSTR resets mouse protocol and encoding.
        screen.advance(b"\x1b[!p");
        assert_eq!(screen.modes().mouse_protocol, MouseProtocol::None);
        assert_eq!(screen.modes().mouse_encoding, MouseEncoding::Default);

        // RIS resets mouse protocol and encoding.
        screen.advance(b"\x1b[?1000;1006h");
        assert_eq!(screen.modes().mouse_protocol, MouseProtocol::Vt200);
        assert_eq!(screen.modes().mouse_encoding, MouseEncoding::Sgr);
        screen.advance(b"\x1bc");
        assert_eq!(screen.modes().mouse_protocol, MouseProtocol::None);
        assert_eq!(screen.modes().mouse_encoding, MouseEncoding::Default);
    }

    #[test]
    fn decscusr_sets_cursor_style_and_blink() {
        let mut screen = Screen::new(80, 24, 10);
        assert_eq!(screen.cursor_style(), None);
        assert_eq!(screen.cursor_blink(), None);

        screen.advance(b"\x1b[1 q");
        assert_eq!(screen.cursor_style(), Some(CursorShape::Block));
        assert_eq!(screen.cursor_blink(), Some(true));

        screen.advance(b"\x1b[2 q");
        assert_eq!(screen.cursor_style(), Some(CursorShape::Block));
        assert_eq!(screen.cursor_blink(), Some(false));

        screen.advance(b"\x1b[3 q");
        assert_eq!(screen.cursor_style(), Some(CursorShape::Underline));
        assert_eq!(screen.cursor_blink(), Some(true));

        screen.advance(b"\x1b[4 q");
        assert_eq!(screen.cursor_style(), Some(CursorShape::Underline));
        assert_eq!(screen.cursor_blink(), Some(false));

        screen.advance(b"\x1b[5 q");
        assert_eq!(screen.cursor_style(), Some(CursorShape::Bar));
        assert_eq!(screen.cursor_blink(), Some(true));

        screen.advance(b"\x1b[6 q");
        assert_eq!(screen.cursor_style(), Some(CursorShape::Bar));
        assert_eq!(screen.cursor_blink(), Some(false));

        // 0 and empty param reset to option.
        screen.advance(b"\x1b[0 q");
        assert_eq!(screen.cursor_style(), None);
        assert_eq!(screen.cursor_blink(), None);

        screen.advance(b"\x1b[3 q\x1b[ q");
        assert_eq!(screen.cursor_style(), None);
        assert_eq!(screen.cursor_blink(), None);

        // DECSTR resets DECSCUSR.
        screen.advance(b"\x1b[5 q\x1b[!p");
        assert_eq!(screen.cursor_style(), None);
        assert_eq!(screen.cursor_blink(), None);
    }

    #[test]
    fn trimmed_lines_reported_on_scroll_and_resize() {
        let mut screen = Screen::new(10, 3, 2);
        // 3 rows + 2 scrollback = max 5 lines. Writing 7 lines trims 2.
        for i in 0..7 {
            screen.advance(format!("L{i}\r\n").as_bytes());
        }
        assert_eq!(screen.take_trimmed_lines(), 3);
        assert_eq!(screen.take_trimmed_lines(), 0);

        // Narrowing reflow that overflows max_total also reports trimmed lines.
        screen.advance(b"abcdefghij");
        screen.resize(5, 3);
        assert!(screen.take_trimmed_lines() > 0);
    }

    #[test]
    fn osc633_command_lifecycle_and_properties() {
        let mut screen = Screen::new(40, 10, 50);
        screen.set_nonce(Some("secret42".to_string()));

        // Properties + OSC 7 + OSC 9;9.
        screen.advance(b"\x1b]633;P;IsWindows=True\x07");
        screen.advance(b"\x1b]633;P;HasRichCommandDetection=True\x07");
        screen.advance(b"\x1b]633;P;Cwd=C:\\\\work\x07");
        assert!(screen.command_detection().is_windows_pty);
        assert!(screen.command_detection().has_rich_command_detection);
        assert_eq!(screen.command_detection().cwd.as_deref(), Some(r"C:\work"));

        // First command: trusted nonce, exit 0, with output.
        screen.advance(b"\x1b]633;A\x07$ \x1b]633;B\x07echo hi");
        screen.advance(b"\x1b]633;E;echo\\x20hi;secret42\x07\r\n\x1b]633;C\x07hi\r\n\x1b]633;D;0\x07");
        assert_eq!(screen.command_detection().commands.len(), 1);
        let c0 = &screen.command_detection().commands[0];
        assert_eq!(c0.command_line, "echo hi");
        assert!(c0.is_trusted);
        assert_eq!(c0.exit_code, Some(0));
        assert_eq!(c0.cwd.as_deref(), Some(r"C:\work"));
        assert_eq!(screen.marker_line(c0.command_start_marker.unwrap()), Some(0));
        assert_eq!(c0.command_start_x, 2);
        assert!(screen.command_has_output(c0));
        assert_eq!(screen.command_output(c0).as_deref(), Some("hi"));

        // Second command: wrong nonce -> untrusted, exit 127.
        screen.advance(b"\x1b]7;file://HOST/C:/next\x07");
        assert_eq!(screen.command_detection().cwd.as_deref(), Some("C:/next"));
        screen.advance(b"\x1b]9;9;D:\\proj\x07");
        assert_eq!(screen.command_detection().cwd.as_deref(), Some(r"D:\proj"));
        screen.advance(b"\x1b]633;A\x07$ \x1b]633;B\x07bad\x1b]633;E;bad;wrong\x07\r\n\x1b]633;C\x07err\r\n\x1b]633;D;127\x07");
        assert_eq!(screen.command_detection().commands.len(), 2);
        let c1 = &screen.command_detection().commands[1];
        assert_eq!(c1.command_line, "bad");
        assert!(!c1.is_trusted);
        assert_eq!(c1.exit_code, Some(127));
        assert_eq!(c1.cwd.as_deref(), Some(r"D:\proj"));
        assert_eq!(
            screen.command_detection().recent_cwds,
            vec![r"C:\work".to_string(), "C:/next".to_string(), r"D:\proj".to_string()]
        );
    }

    #[test]
    fn markers_survive_scroll_trim_and_reflow() {
        let mut screen = Screen::new(10, 4, 3);
        // Line 0: cmd 0
        screen.advance(b"\x1b]633;A\x07$ \x1b]633;B\x07c0\x1b]633;E;c0;\x07\r\n\x1b]633;C\x07\x1b]633;D;0\x07");
        // Line 1: long line (10 chars) + cmd 1 on line 2
        screen.advance(b"0123456789\r\n");
        screen.advance(b"\x1b]633;A\x07$ \x1b]633;B\x07c1\x1b]633;E;c1;\x07\r\n\x1b]633;C\x07\x1b]633;D;0\x07");
        let m0 = screen.command_detection().commands[0].command_start_marker.unwrap();
        let m1 = screen.command_detection().commands[1].command_start_marker.unwrap();
        assert_eq!(screen.marker_line(m0), Some(0));
        assert_eq!(screen.marker_line(m1), Some(2));

        // Narrow 10 -> 5: line 1 wraps into 2 lines, pushing m1 from 2 -> 3.
        screen.resize(5, 4);
        assert_eq!(screen.marker_line(m0), Some(0));
        assert_eq!(screen.marker_line(m1), Some(3));

        // Widen 5 -> 10: line 1 unwraps back to 1 line, pulling m1 from 3 -> 2.
        screen.resize(10, 4);
        assert_eq!(screen.marker_line(m0), Some(0));
        assert_eq!(screen.marker_line(m1), Some(2));

        // Scroll past max_scrollback (4 rows + 3 scrollback = 7 lines): m0 trims off, m1 shifts down.
        for i in 0..5 {
            screen.advance(format!("x{i}\r\n").as_bytes());
        }
        assert_eq!(screen.marker_line(m0), None);
        assert!(screen.marker_line(m1).is_some());
    }

    #[test]
    fn prompt_input_model_tracks_value_cursor_and_wrapped_lines() {
        let mut screen = Screen::new(10, 5, 10);
        assert_eq!(screen.command_detection().prompt_input.state, PromptInputState::Unknown);

        // Prompt "$ " (col 2), then type 12 chars so it wraps onto line 1 ("abcdefgh" + "ijkl").
        screen.advance(b"\x1b]633;A\x07$ \x1b]633;B\x07abcdefghijkl");
        let pi = &screen.command_detection().prompt_input;
        assert_eq!(pi.state, PromptInputState::Input);
        assert_eq!(pi.value, "abcdefghijkl");
        assert_eq!(pi.cursor_index, 12);
        assert_eq!(pi.prefix, "abcdefghijkl");
        assert_eq!(pi.suffix, "");

        // Move cursor left 2 columns (onto 'k' at col 2 of line 1 -> index 10).
        screen.advance(b"\x1b[2D");
        let pi = &screen.command_detection().prompt_input;
        assert_eq!(pi.value, "abcdefghijkl");
        assert_eq!(pi.cursor_index, 10);
        assert_eq!(pi.prefix, "abcdefghij");
        assert_eq!(pi.suffix, "kl");

        // Execute -> Execute state.
        screen.advance(b"\r\n\x1b]633;C\x07");
        assert_eq!(screen.command_detection().prompt_input.state, PromptInputState::Execute);
    }
}
