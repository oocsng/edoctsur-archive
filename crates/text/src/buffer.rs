use crate::history::{Change, Group, History, Repl};
use crate::position::{Edit, Position, Range};
use ropey::Rope;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eol {
    Lf,
    CrLf,
}

#[derive(Debug)]
pub enum LoadError {
    NotUtf8,
    TooLarge { bytes: u64 },
    Io(std::io::Error),
}

pub const MAX_OPEN_BYTES: u64 = 50 * 1024 * 1024;

const BOM: &[u8] = b"\xEF\xBB\xBF";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextChange {
    pub range: Range,
    pub range_offset: usize,
    pub range_length: usize,
    pub text: String,
}

/// Text with LF-only line breaks inside; the file's EOL and BOM are put back by `to_bytes`.
pub struct Buffer {
    rope: Rope,
    eol: Eol,
    bom: bool,
    history: History,
    version: u64,
    saved_version: u64,
    next_version: u64,
    /// Set by save, undo and redo: the next edit may not merge into the previous undo step.
    sealed: bool,
    /// (first line, line breaks removed, line breaks inserted) of each change since `take_line_edits`.
    line_edits: Vec<(u32, u32, u32)>,
    /// Pre-edit content changes since `take_text_changes`, in reverse document order per batch.
    text_changes: Vec<TextChange>,
    last_undoing: bool,
    last_redoing: bool,
}

impl Default for Buffer {
    fn default() -> Self {
        Self::new()
    }
}

impl Buffer {
    pub fn new() -> Self {
        Buffer {
            rope: Rope::new(),
            eol: Eol::Lf,
            bom: false,
            history: History::default(),
            version: 0,
            saved_version: 0,
            next_version: 0,
            sealed: false,
            line_edits: Vec::new(),
            text_changes: Vec::new(),
            last_undoing: false,
            last_redoing: false,
        }
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, LoadError> {
        let (bom, body) = match bytes.strip_prefix(BOM) {
            Some(rest) => (true, rest),
            None => (false, bytes),
        };
        // A NUL byte is valid UTF-8 but means binary or UTF-16 without a BOM.
        if body.contains(&0) {
            return Err(LoadError::NotUtf8);
        }
        let text = std::str::from_utf8(body).map_err(|_| LoadError::NotUtf8)?;
        let (mut crlf, mut other) = (0usize, 0usize);
        let mut lf_only = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' if chars.peek() == Some(&'\n') => {
                    chars.next();
                    crlf += 1;
                    lf_only.push('\n');
                }
                '\r' | '\n' => {
                    other += 1;
                    lf_only.push('\n');
                }
                c => lf_only.push(c),
            }
        }
        let eol = if crlf > other { Eol::CrLf } else { Eol::Lf };
        Ok(Buffer { rope: Rope::from_str(&lf_only), eol, bom, ..Self::new() })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.rope.len_bytes() + 3);
        if self.bom {
            out.extend_from_slice(BOM);
        }
        for chunk in self.rope.chunks() {
            match self.eol {
                Eol::Lf => out.extend_from_slice(chunk.as_bytes()),
                Eol::CrLf => out.extend_from_slice(chunk.replace('\n', "\r\n").as_bytes()),
            }
        }
        out
    }

    pub fn line_count(&self) -> u32 {
        self.rope.len_lines() as u32
    }

    pub fn line(&self, line: u32) -> String {
        if line >= self.line_count() {
            return String::new();
        }
        self.line_slice(line as usize).to_string()
    }

    pub fn line_len(&self, line: u32) -> u32 {
        if line >= self.line_count() {
            return 0;
        }
        self.line_slice(line as usize).len_utf16_cu() as u32
    }

    /// The line without its `\n`.
    fn line_slice(&self, line: usize) -> ropey::RopeSlice<'_> {
        let s = self.rope.line(line);
        let n = s.len_chars();
        if n > 0 && s.char(n - 1) == '\n' { s.slice(..n - 1) } else { s }
    }

    pub fn text_in(&self, range: Range) -> String {
        self.rope.slice(self.char_idx(range.start)..self.char_idx(range.end)).to_string()
    }

    /// Unicode scalar values in `range`, counting each line break as its EOL length (LF = 1, CRLF = 2).
    pub fn char_count_in(&self, range: Range) -> usize {
        let (a, b) = (self.char_idx(range.start), self.char_idx(range.end));
        let chars = b.saturating_sub(a);
        match self.eol {
            Eol::Lf => chars,
            Eol::CrLf => chars + self.rope.char_to_line(b).saturating_sub(self.rope.char_to_line(a)),
        }
    }

    /// UTF-16 code-unit offset of `pos`, counting each line break as its EOL length (LF = 1, CRLF = 2).
    pub fn utf16_offset(&self, pos: Position) -> usize {
        let idx = self.char_idx(pos);
        let cu = self.rope.char_to_utf16_cu(idx);
        match self.eol {
            Eol::Lf => cu,
            Eol::CrLf => cu + self.rope.char_to_line(idx),
        }
    }

    pub fn clamp(&self, p: Position) -> Position {
        self.position(self.char_idx(p))
    }

    fn char_idx(&self, p: Position) -> usize {
        let last = self.rope.len_lines() - 1;
        // A line past the end means the end of the document, as in Monaco.
        let (line, column) = if p.line as usize > last { (last, u32::MAX) } else { (p.line as usize, p.column) };
        let slice = self.line_slice(line);
        // A column inside a surrogate pair maps to the pair's char, i.e. its start.
        let col = slice.utf16_cu_to_char((column as usize).min(slice.len_utf16_cu()));
        self.rope.line_to_char(line) + col
    }

    fn position(&self, char_idx: usize) -> Position {
        let line = self.rope.char_to_line(char_idx);
        let column = self.rope.slice(self.rope.line_to_char(line)..char_idx).len_utf16_cu();
        Position { line: line as u32, column: column as u32 }
    }

    /// Applies non-overlapping `edits` (any order) to the text as it is now. Returns each edit's new
    /// range in input order. One undo step, or merged into the last one.
    pub fn apply(&mut self, edits: &[Edit], merge_with_previous: bool) -> Vec<Range> {
        let mut change: Change = edits
            .iter()
            .enumerate()
            .map(|(order, e)| {
                let (a, b) = (self.char_idx(e.range.start), self.char_idx(e.range.end));
                Repl { start: a, remove: b.saturating_sub(a), insert: e.text.replace("\r\n", "\n").replace('\r', "\n"), order }
            })
            .collect();
        change.sort_by_key(|r| (r.start, r.order));
        assert!(change.windows(2).all(|w| w[0].start + w[0].remove <= w[1].start), "overlapping edits");
        if change.iter().all(|r| r.remove == 0 && r.insert.is_empty()) {
            return edits.iter().map(|e| Range { start: self.clamp(e.range.start), end: self.clamp(e.range.start) }).collect();
        }

        let (inverse, new_ranges) = self.apply_change(change);
        self.last_undoing = false;
        self.last_redoing = false;
        let mut out = vec![None; edits.len()];
        for (order, range) in new_ranges {
            out[order] = Some(range);
        }

        self.history.redo.clear();
        self.next_version += 1;
        let (before, after) = (self.version, self.next_version);
        self.version = after;
        match self.history.undo.last_mut() {
            Some(g) if merge_with_previous && !self.sealed => {
                g.changes.push(inverse);
                g.after = after;
            }
            _ => self.history.undo.push(Group { changes: vec![inverse], before, after }),
        }
        self.sealed = false;
        out.into_iter().flatten().collect()
    }

    /// Returns the inverse change and each replacement's new range (with its `order`).
    fn apply_change(&mut self, change: Change) -> (Change, Vec<(usize, Range)>) {
        let mut inverse = Change::new();
        let mut spans = Vec::new();
        let mut shift: isize = 0;
        for r in &change {
            let new_start = (r.start as isize + shift) as usize;
            let ins_len = r.insert.chars().count();
            shift += ins_len as isize - r.remove as isize;
            spans.push((new_start, new_start + ins_len, r.order));
            inverse.push(Repl { start: new_start, remove: ins_len, insert: self.rope.slice(r.start..r.start + r.remove).to_string(), order: r.order });
        }
        for r in change.iter().rev() {
            if r.remove > 0 || !r.insert.is_empty() {
                let start_pos = self.position(r.start);
                let end_pos = self.position(r.start + r.remove);
                let range_offset = self.utf16_offset(start_pos);
                let range_length = self.utf16_offset(end_pos).saturating_sub(range_offset);
                let text = match self.eol {
                    Eol::Lf => r.insert.clone(),
                    Eol::CrLf => r.insert.replace('\n', "\r\n"),
                };
                self.text_changes.push(TextChange {
                    range: Range { start: start_pos, end: end_pos },
                    range_offset,
                    range_length,
                    text,
                });
                let breaks = |s: ropey::RopeSlice| s.chars().filter(|c| *c == '\n').count() as u32;
                let (removed, inserted) = (breaks(self.rope.slice(r.start..r.start + r.remove)), r.insert.chars().filter(|c| *c == '\n').count() as u32);
                self.line_edits.push((self.rope.char_to_line(r.start) as u32, removed, inserted));
            }
            self.rope.remove(r.start..r.start + r.remove);
            self.rope.insert(r.start, &r.insert);
        }
        let ranges = spans.into_iter().map(|(a, b, order)| (order, Range { start: self.position(a), end: self.position(b) })).collect();
        (inverse, ranges)
    }

    /// Ranges of the text the undo put back (shortcut: of the last change applied; a merged step
    /// that touched several places reports only the first one).
    pub fn undo(&mut self) -> Option<Vec<Range>> {
        let g = self.history.undo.pop()?;
        let mut forwards = Vec::new();
        let mut ranges = Vec::new();
        for ch in g.changes.into_iter().rev() {
            let (fwd, r) = self.apply_change(ch);
            forwards.insert(0, fwd);
            ranges = r;
        }
        self.version = g.before;
        self.sealed = true;
        self.last_undoing = true;
        self.last_redoing = false;
        self.history.redo.push(Group { changes: forwards, before: g.before, after: g.after });
        Some(ranges.into_iter().map(|(_, r)| r).collect())
    }

    pub fn redo(&mut self) -> Option<Vec<Range>> {
        let g = self.history.redo.pop()?;
        let mut inverses = Vec::new();
        let mut ranges = Vec::new();
        for ch in g.changes {
            let (inv, r) = self.apply_change(ch);
            inverses.push(inv);
            ranges = r;
        }
        self.version = g.after;
        self.sealed = true;
        self.last_undoing = false;
        self.last_redoing = true;
        self.history.undo.push(Group { changes: inverses, before: g.before, after: g.after });
        Some(ranges.into_iter().map(|(_, r)| r).collect())
    }

    /// Drains the line spans of every text change since the last call, in the order they happened: the input of an incremental per-line cache.
    pub fn take_line_edits(&mut self) -> Vec<(u32, u32, u32)> {
        std::mem::take(&mut self.line_edits)
    }

    /// Drains pre-edit content changes since the last call, along with `(is_undoing, is_redoing)`.
    pub fn take_text_changes(&mut self) -> (Vec<TextChange>, bool, bool) {
        (
            std::mem::take(&mut self.text_changes),
            std::mem::take(&mut self.last_undoing),
            std::mem::take(&mut self.last_redoing),
        )
    }

    pub fn eol(&self) -> Eol {
        self.eol
    }

    pub fn set_eol(&mut self, eol: Eol) {
        self.eol = eol;
    }

    pub fn has_bom(&self) -> bool {
        self.bom
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// Undoing back to the saved text clears this.
    pub fn is_dirty(&self) -> bool {
        self.version != self.saved_version
    }

    pub fn mark_saved(&mut self) {
        self.saved_version = self.version;
        self.sealed = true;
    }
}
