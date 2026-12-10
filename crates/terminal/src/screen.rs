//! Terminal screen model: grid, scrollback, alternate screen, modes and VT handling.

use std::collections::VecDeque;

use unicode_width::UnicodeWidthChar;
use vte::{Params, Parser, Perform};

use crate::cell::{Cell, Color, Flags};

/// Active terminal modes exposed to callers (e.g. key/paste encoders and UI).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    pub app_cursor: bool,
    pub bracketed_paste: bool,
    pub alt_screen: bool,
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
        }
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
    ) {
        let region_len = bottom.saturating_sub(top) + 1;
        let count = count.min(region_len) as usize;
        if count == 0 {
            return;
        }
        let base = self.scrollback_len(rows);
        if push_scrollback && top == 0 && bottom + 1 == rows && self.max_scrollback > 0 {
            let max_total = self.max_scrollback + usize::from(rows);
            for _ in 0..count {
                if self.lines.len() >= max_total {
                    let mut line = self.lines.pop_front().expect("buffer non-empty");
                    line.reset(bg);
                    self.lines.push_back(line);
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

    fn resize(&mut self, new_cols: u16, new_rows: u16) {
        let cols_usize = usize::from(new_cols);
        for line in &mut self.lines {
            line.cells.resize_with(cols_usize, Cell::blank);
        }
        let rows_usize = usize::from(new_rows);
        if self.lines.len() < rows_usize {
            let add = rows_usize - self.lines.len();
            for _ in 0..add {
                self.lines.push_back(Line::blank(new_cols, Color::Default));
            }
        } else if self.max_scrollback == 0 && self.lines.len() > rows_usize {
            self.lines.truncate(rows_usize);
        }
        let max_total = self.max_scrollback + rows_usize;
        while self.lines.len() > max_total {
            self.lines.pop_front();
        }
        self.cursor_x = self.cursor_x.min(new_cols.saturating_sub(1));
        self.cursor_y = self.cursor_y.min(new_rows.saturating_sub(1));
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
    autowrap: bool,
    insert_mode: bool,
    app_cursor: bool,
    bracketed_paste: bool,
    scroll_top: u16,
    scroll_bottom: u16,
    tab_stops: Vec<bool>,
    title: String,
    responses: Vec<u8>,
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
            autowrap: true,
            insert_mode: false,
            app_cursor: false,
            bracketed_paste: false,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            tab_stops: default_tab_stops(cols),
            title: String::new(),
            responses: Vec::new(),
        }
    }

    fn reset(&mut self) {
        let cols = self.cols;
        let rows = self.rows;
        let scrollback = self.max_scrollback;
        let responses = std::mem::take(&mut self.responses);
        *self = Self::new(cols, rows, scrollback);
        self.responses = responses;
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
        let buf = self.buf_mut();
        if buf.cursor_y == bottom {
            buf.scroll_up(cols, rows, (top, bottom), 1, bg, true);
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

    fn set_private_mode(&mut self, mode: u16, enabled: bool) {
        match mode {
            1 => self.app_cursor = enabled,
            7 => self.autowrap = enabled,
            25 => self.cursor_visible = enabled,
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
    }

    pub fn take_responses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.state.responses)
    }

    /// VS Code's "Clear": the cursor's line becomes the first line; everything else, scrollback included, goes.
    // shortcut: ConPTY isn't told, so a full repaint from it can bring old rows back; call ClearPseudoConsole if users see that.
    pub fn clear(&mut self) {
        let (cols, rows) = (self.state.cols, self.state.rows);
        let scrollback = self.scrollback_len();
        let buf = if self.state.alt_active { &mut self.state.alternate } else { &mut self.state.primary };
        let mut line = buf.lines.remove(scrollback + usize::from(buf.cursor_y)).expect("cursor line");
        line.wrapped = false;
        buf.lines.clear();
        buf.lines.push_back(line);
        buf.lines.resize_with(usize::from(rows), || Line::blank(cols, Color::Default));
        buf.cursor_y = 0;
    }

    // shortcut: no reflow on resize; ConPTY repaints the screen after a resize, so only old scrollback keeps its old wrapping. Upgrade if users see it.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        self.state.cols = cols;
        self.state.rows = rows;
        self.state.primary.resize(cols, rows);
        self.state.alternate.resize(cols, rows);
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

    pub fn title(&self) -> &str {
        &self.state.title
    }

    pub fn modes(&self) -> Modes {
        Modes {
            app_cursor: self.state.app_cursor,
            bracketed_paste: self.state.bracketed_paste,
            alt_screen: self.state.alt_active,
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
}
