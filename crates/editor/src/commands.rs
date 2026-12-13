use crate::language::{AutoClosingPair, IndentAction, LanguageConfig, NoKinds, TokenKinds};
use crate::movement::*;
use crate::words::*;
use crate::{EditOptions, Selection};
use edoctsur_text::{Buffer, Edit, Position, Range};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    CursorLeft { select: bool },
    CursorRight { select: bool },
    CursorUp { select: bool },
    CursorDown { select: bool },
    CursorWordStartLeft { select: bool },
    CursorWordEndRight { select: bool },
    CursorHome { select: bool },
    CursorEnd { select: bool },
    CursorTop { select: bool },
    CursorBottom { select: bool },
    CursorPageUp { select: bool, page: u32 },
    CursorPageDown { select: bool, page: u32 },
    SelectAll,
    Type(String),
    /// `per_cursor` is used when its length equals the cursor count. `whole_line` pastes a whole-line copy
    /// above the cursor's line, as VS Code does.
    Paste { text: String, per_cursor: Option<Vec<String>>, whole_line: bool },
    DeleteLeft,
    DeleteRight,
    DeleteWordLeft,
    DeleteWordRight,
    Enter,
    Tab,
    Outdent,
    InsertCursorAbove,
    InsertCursorBelow,
    AddSelectionToNextFindMatch,
    RemoveSecondaryCursors,
    /// The first selection is the primary one.
    SetCursors(Vec<Selection>),
    Undo,
    Redo,
    Cut,
    Copy,
    ToggleLineComment,
    ToggleBlockComment,
    CompositionType { text: String, replace_prev: u32 },
}

impl Command {
    pub fn is_read_only(&self) -> bool {
        matches!(
            self,
            Self::CursorLeft { .. }
                | Self::CursorRight { .. }
                | Self::CursorUp { .. }
                | Self::CursorDown { .. }
                | Self::CursorWordStartLeft { .. }
                | Self::CursorWordEndRight { .. }
                | Self::CursorHome { .. }
                | Self::CursorEnd { .. }
                | Self::CursorTop { .. }
                | Self::CursorBottom { .. }
                | Self::CursorPageUp { .. }
                | Self::CursorPageDown { .. }
                | Self::SelectAll
                | Self::InsertCursorAbove
                | Self::InsertCursorBelow
                | Self::AddSelectionToNextFindMatch
                | Self::RemoveSecondaryCursors
                | Self::SetCursors(_)
                | Self::Copy
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    Clipboard { text: String, per_cursor: Vec<String>, whole_line: bool },
}

pub struct EditorState {
    pub buffer: Buffer,
    pub options: EditOptions,
    sels: Vec<Selection>,
    /// Wanted visible column per selection while moving up and down.
    sticky: Vec<Option<u32>>,
    primary: usize,
    /// The last command was a Type, so the next one joins its undo step.
    typing: bool,
    /// The last command was a CompositionType, so consecutive IME steps merge undo.
    composing: bool,
    /// While adding next matches: whether the search is for whole words (set when the first press selected a word).
    find_whole_word: Option<bool>,
    /// End of the match added by the last AddSelectionToNextFindMatch; the next search starts there.
    last_match: Option<Position>,
    /// Selections (and primary) as they were at a buffer version, written at each edit, read by undo and redo.
    states: HashMap<u64, (Vec<Selection>, usize)>,
    language: Option<Arc<LanguageConfig>>,
    /// Closing delimiters inserted by auto-close that remain eligible for overtype and pair delete.
    auto_closed: Vec<AutoClosed>,
}

#[derive(Clone, Copy, Debug)]
struct AutoClosed {
    line: u32,
    start_col: u32,
    close_start: u32,
    close_end: u32,
}

enum Caret {
    End,
    /// Column on the last line of the inserted text, moved down by lines inserted at the same spot by later edits.
    Col(u32, u32),
    /// Column on the line before the last line of the inserted text.
    PrevLineCol(u32),
}

struct Spec {
    range: Range,
    text: String,
    caret: Caret,
}

impl Spec {
    fn new(range: Range, text: impl Into<String>) -> Spec {
        Spec { range, text: text.into(), caret: Caret::End }
    }
}

fn pos(line: u32, column: u32) -> Position {
    Position { line, column }
}

impl EditorState {
    pub fn new(buffer: Buffer) -> Self {
        EditorState {
            buffer,
            options: EditOptions::default(),
            sels: vec![Selection::caret(pos(0, 0))],
            sticky: vec![None],
            primary: 0,
            typing: false,
            composing: false,
            find_whole_word: None,
            last_match: None,
            states: HashMap::new(),
            language: None,
            auto_closed: Vec::new(),
        }
    }

    pub fn set_language(&mut self, config: Option<Arc<LanguageConfig>>) {
        self.language = config;
        self.auto_closed.clear();
    }

    pub fn selections(&self) -> &[Selection] {
        &self.sels
    }

    pub fn primary(&self) -> Selection {
        self.sels[self.primary]
    }

    /// Replaces one range (IME composition, or text addressed by range) and leaves a single caret after it.
    /// `merge` joins the edit to the previous undo step, so a whole composition undoes at once.
    pub fn replace(&mut self, range: Range, text: &str, merge: bool) {
        self.typing = false;
        self.composing = false;
        self.auto_closed.clear();
        self.find_whole_word = None;
        self.last_match = None;
        let primary = self.primary();
        self.install_plain(vec![primary], 0);
        self.run_edits(vec![Spec::new(range, text)], merge);
    }

    /// Applies pre-validated non-overlapping edits (for example from an LSP server) as one undo step.
    pub fn apply_edits(&mut self, edits: &[Edit], merge: bool) {
        if edits.is_empty() {
            return;
        }
        self.typing = false;
        self.composing = false;
        self.auto_closed.clear();
        self.find_whole_word = None;
        self.last_match = None;
        let before = (self.sels.clone(), self.primary);
        let version = self.buffer.version();
        let new_ranges = self.buffer.apply(edits, merge);
        let moved = |p: Position| map_through_edits(p, edits, &new_ranges);
        let items = self.sels.iter().map(|s| (Selection { anchor: moved(s.anchor), head: moved(s.head) }, None)).collect();
        let primary = self.primary;
        self.install(items, primary);
        self.remember(before, version, merge);
    }

    // ---- selection bookkeeping -------------------------------------------------------------

    /// Clamps, sorts and merges. `items` are (selection, sticky column); `primary` indexes into them.
    fn install(&mut self, items: Vec<(Selection, Option<u32>)>, primary: usize) {
        let mut v: Vec<(Selection, Option<u32>, bool)> = items
            .into_iter()
            .enumerate()
            .map(|(i, (s, st))| (Selection { anchor: self.buffer.clamp(s.anchor), head: self.buffer.clamp(s.head) }, st, i == primary))
            .collect();
        v.sort_by_key(|(s, _, _)| (s.start(), s.end()));
        let mut out: Vec<(Selection, Option<u32>, bool)> = vec![];
        for cur in v {
            match out.last_mut() {
                Some(prev) if cur.0.start() < prev.0.end() || (cur.0.start() == prev.0.end() && (prev.0.is_empty() || cur.0.is_empty())) => {
                    let (start, end) = (prev.0.start(), prev.0.end().max(cur.0.end()));
                    // direction comes from the non-empty one; if both are, the primary yields to the other
                    let keep = if prev.0.is_empty() || (prev.2 && !cur.0.is_empty()) { &cur.0 } else { &prev.0 };
                    let ltr = keep.anchor <= keep.head;
                    prev.0 = if ltr { Selection { anchor: start, head: end } } else { Selection { anchor: end, head: start } };
                    prev.2 |= cur.2;
                }
                _ => out.push(cur),
            }
        }
        self.primary = out.iter().position(|c| c.2).unwrap_or(0);
        self.sticky = out.iter().map(|c| c.1).collect();
        self.sels = out.into_iter().map(|c| c.0).collect();
    }

    fn install_plain(&mut self, sels: Vec<Selection>, primary: usize) {
        self.install(sels.into_iter().map(|s| (s, None)).collect(), primary);
    }

    fn line(&self, l: u32) -> String {
        self.buffer.line(l)
    }

    fn last_line(&self) -> u32 {
        self.buffer.line_count() - 1
    }

    fn end_of(&self, l: u32) -> Position {
        pos(l, self.buffer.line_len(l))
    }

    // ---- movement --------------------------------------------------------------------------

    /// Up and down start from the selection's start or end when there is no shift, and from its head with shift.
    fn move_vertical(&mut self, select: bool, down: bool, lines: u32) {
        self.move_each(select, |s, sel, st| {
            let from = if select { sel.head } else if down { sel.end() } else { sel.start() };
            if down { s.down(from, st, lines) } else { s.up(from, st, lines) }
        });
    }

    fn move_each(&mut self, select: bool, f: impl Fn(&Self, &Selection, Option<u32>) -> (Position, Option<u32>)) {
        let items = self
            .sels
            .iter()
            .zip(&self.sticky)
            .map(|(s, st)| {
                let (head, st) = f(self, s, *st);
                (if select { Selection { anchor: s.anchor, head } } else { Selection::caret(head) }, st)
            })
            .collect();
        self.install(items, self.primary);
    }

    fn up(&self, from: Position, sticky: Option<u32>, lines: u32) -> (Position, Option<u32>) {
        let tab = self.options.tab_size;
        let vis = sticky.unwrap_or_else(|| visible_col(&self.line(from.line), from.column, tab));
        if from.line < lines {
            return (pos(0, 0), sticky);
        }
        let l = from.line - lines;
        (pos(l, col_from_visible(&self.line(l), vis, tab)), Some(vis))
    }

    fn down(&self, from: Position, sticky: Option<u32>, lines: u32) -> (Position, Option<u32>) {
        let tab = self.options.tab_size;
        let vis = sticky.unwrap_or_else(|| visible_col(&self.line(from.line), from.column, tab));
        let l = from.line + lines;
        if l > self.last_line() {
            return (self.end_of(self.last_line()), sticky);
        }
        (pos(l, col_from_visible(&self.line(l), vis, tab)), Some(vis))
    }

    fn left_of(&self, p: Position) -> Position {
        if p.column > 0 {
            pos(p.line, prev_col(&self.line(p.line), p.column))
        } else if p.line > 0 {
            self.end_of(p.line - 1)
        } else {
            p
        }
    }

    fn right_of(&self, p: Position) -> Position {
        if p.column < self.buffer.line_len(p.line) {
            pos(p.line, next_col(&self.line(p.line), p.column))
        } else if p.line < self.last_line() {
            pos(p.line + 1, 0)
        } else {
            p
        }
    }

    fn word_left_of(&self, p: Position) -> Position {
        let p = if p.column == 0 { self.left_of(p) } else { p };
        if p.column == 0 {
            return p;
        }
        pos(p.line, word_start_left(&self.line(p.line), p.column, &self.options.word_separators))
    }

    fn word_right_of(&self, p: Position) -> Position {
        let p = if p.column >= self.buffer.line_len(p.line) { self.right_of(p) } else { p };
        pos(p.line, word_end_right(&self.line(p.line), p.column, &self.options.word_separators))
    }

    /// Where DeleteWordLeft stops: a run of two or more spaces left of the caret is removed on its own, otherwise back to the word start.
    fn delete_word_left_start(&self, p: Position) -> Position {
        if p.column == 0 {
            return self.left_of(p);
        }
        let line = self.line(p.line);
        let before = &line[..col_to_byte(&line, p.column)];
        let ws = before.len() - before.trim_end_matches([' ', '\t']).len();
        if ws > 1 {
            return pos(p.line, p.column - col_len(&before[before.len() - ws..]));
        }
        self.word_left_of(p)
    }

    /// Where DeleteWordRight stops: whitespace is removed on its own (a line break takes the next line's
    /// indentation with it), otherwise up to the end of the word.
    fn delete_word_right_end(&self, p: Position) -> Position {
        let line = self.line(p.line);
        if p.column >= self.buffer.line_len(p.line) {
            if p.line == self.last_line() {
                return p;
            }
            let next = self.line(p.line + 1);
            return pos(p.line + 1, first_non_ws(&next).unwrap_or(col_len(&next)));
        }
        let rest = &line[col_to_byte(&line, p.column)..];
        let ws = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        if ws > 0 {
            return pos(p.line, p.column + col_len(&rest[..ws]));
        }
        pos(p.line, word_run_end_right(&line, p.column, &self.options.word_separators))
    }

    fn home_of(&self, p: Position) -> Position {
        let indent = first_non_ws(&self.line(p.line)).unwrap_or(0);
        pos(p.line, if p.column == indent { 0 } else { indent })
    }

    // ---- editing ---------------------------------------------------------------------------

    /// One spec per selection, in selection order. Overlaps between neighbours are trimmed.
    fn run_edits(&mut self, mut specs: Vec<Spec>, merge: bool) {
        for i in 1..specs.len() {
            let prev_end = specs[i - 1].range.end;
            if specs[i].range.start < prev_end {
                specs[i].range.start = prev_end;
                specs[i].range.end = specs[i].range.end.max(prev_end);
            }
        }
        let before = (self.sels.clone(), self.primary);
        let version = self.buffer.version();
        let edits: Vec<Edit> = specs.iter().map(|s| Edit { range: s.range, text: s.text.clone() }).collect();
        let ranges = self.buffer.apply(&edits, merge);
        let items = specs
            .iter()
            .zip(&ranges)
            .map(|(s, r)| {
                let at = match s.caret {
                    Caret::End => r.end,
                    Caret::Col(c, later) => pos(r.end.line + later, c),
                    Caret::PrevLineCol(c) => pos(r.end.line - 1, c),
                };
                (Selection::caret(at), None)
            })
            .collect();
        self.install(items, self.primary);
        self.remember(before, version, merge);
    }

    /// Records the selections around an edit so undo and redo can put them back.
    fn remember(&mut self, before: (Vec<Selection>, usize), version: u64, merge: bool) {
        if self.buffer.version() != version {
            if !merge {
                self.states.insert(version, before);
            }
            self.states.insert(self.buffer.version(), (self.sels.clone(), self.primary));
        }
    }

    /// Tab over several lines, and Outdent: one edit per affected line; selection columns follow.
    fn shift_lines(&mut self, outdent: bool) {
        let tab = self.options.tab_size;
        let mut lines: Vec<u32> = vec![];
        for s in &self.sels {
            let (a, b) = (s.start(), s.end());
            let last = if a.line != b.line && b.column == 0 { b.line - 1 } else { b.line };
            lines.extend(a.line..=last);
        }
        lines.dedup();
        let mut delta: HashMap<u32, (u32, u32)> = HashMap::new(); // line -> (old, new) length of the leading whitespace edit
        let mut edits = vec![];
        for l in lines {
            let text = self.line(l);
            if outdent {
                let indent = indent_of(&text);
                let width = visible_col(&text, indent.chars().map(|c| c.len_utf16() as u32).sum(), tab);
                let keep = if width == 0 { 0 } else { (width - 1) / tab * tab };
                let mut n = 0;
                let mut vis_left = width;
                for c in indent.chars() {
                    if vis_left <= keep {
                        break;
                    }
                    vis_left -= if c == '\t' { tab - (width - vis_left) % tab } else { 1 };
                    n += 1;
                }
                if n > 0 {
                    delta.insert(l, (n, 0));
                    edits.push(Edit { range: Range { start: pos(l, 0), end: pos(l, n) }, text: String::new() });
                }
            } else if !text.is_empty() {
                let old = indent_of(&text);
                let width = visible_col(&text, col_len(old), tab);
                let new = self.normalize_width((width / tab + 1) * tab);
                delta.insert(l, (col_len(old), col_len(&new)));
                edits.push(Edit { range: Range { start: pos(l, 0), end: pos(l, col_len(old)) }, text: new });
            }
        }
        let shift = |p: Position| match delta.get(&p.line) {
            Some((old, new)) if p.column > *old => pos(p.line, p.column - old + new),
            Some((_, new)) => pos(p.line, p.column.min(*new)),
            None => p,
        };
        let items: Vec<(Selection, Option<u32>)> = self.sels.iter().map(|s| (Selection { anchor: shift(s.anchor), head: shift(s.head) }, None)).collect();
        let before = (self.sels.clone(), self.primary);
        let version = self.buffer.version();
        self.buffer.apply(&edits, false);
        let primary = self.primary;
        self.install(items, primary);
        self.remember(before, version, false);
    }

    fn selection_specs(&self, f: impl Fn(&Self, &Selection) -> Spec) -> Vec<Spec> {
        self.sels.iter().map(|s| f(self, s)).collect()
    }

    fn delete_or(&self, s: &Selection, empty: impl Fn(&Self, Position) -> Range) -> Spec {
        Spec::new(if s.is_empty() { empty(self, s.head) } else { s.range() }, "")
    }

    fn char_left_of(&self, p: Position) -> Position {
        if p.column > 0 { pos(p.line, prev_char_col(&self.line(p.line), p.column)) } else { self.left_of(p) }
    }

    fn delete_left(&self, p: Position) -> Range {
        let line = self.line(p.line);
        let ws_only_before = first_non_ws(&line).is_none_or(|f| f >= p.column);
        let start = if p.column == 0 {
            self.char_left_of(p)
        } else if ws_only_before && self.options.insert_spaces {
            // inside indentation: back to the previous tab stop
            let vis = visible_col(&line, p.column, self.options.tab_size);
            let target = (vis - 1) / self.options.tab_size * self.options.tab_size;
            pos(p.line, col_from_visible(&line, target, self.options.tab_size))
        } else {
            self.char_left_of(p)
        };
        Range { start, end: p }
    }

    // ---- language-aware helpers ------------------------------------------------------------

    fn shift_indent(&self, indent: &str) -> String {
        let unit = if self.options.insert_spaces { " ".repeat(self.options.tab_size as usize) } else { "\t".to_string() };
        self.normalize_indent(&format!("{indent}{unit}"))
    }

    fn unshift_indent(&self, indent: &str) -> String {
        let vis = visible_col(indent, col_len(indent), self.options.tab_size);
        let target = if vis == 0 { 0 } else { (vis - 1) / self.options.tab_size * self.options.tab_size };
        self.normalize_width(target)
    }

    fn prune_auto_closed(&mut self) {
        self.auto_closed.retain(|ac| {
            self.sels.iter().any(|s| {
                s.is_empty() && s.head.line == ac.line && s.head.column >= ac.start_col && s.head.column <= ac.close_start
            })
        });
    }

    fn shift_auto_closed_on_line(&mut self, line: u32, at_col: u32, removed: u32, inserted: u32) {
        for ac in &mut self.auto_closed {
            if ac.line != line {
                continue;
            }
            if at_col + removed < ac.start_col {
                ac.start_col = ac.start_col - removed + inserted;
                ac.close_start = ac.close_start - removed + inserted;
                ac.close_end = ac.close_end - removed + inserted;
            } else if at_col >= ac.start_col && at_col + removed <= ac.close_start {
                ac.close_start = ac.close_start - removed + inserted;
                ac.close_end = ac.close_end - removed + inserted;
            }
        }
    }

    fn apply_with_sels(&mut self, edits: Vec<Edit>, items: Vec<(Selection, Option<u32>)>, merge: bool) {
        let before = (self.sels.clone(), self.primary);
        let version = self.buffer.version();
        self.buffer.apply(&edits, merge);
        let primary = self.primary;
        self.install(items, primary);
        self.remember(before, version, merge);
    }

    fn type_text(&mut self, text: String, was_typing: bool, kinds: &dyn TokenKinds) {
        let Some(lang) = self.language.clone() else {
            let merge = was_typing && self.sels.iter().all(Selection::is_empty);
            let specs = self.selection_specs(|_, s| Spec::new(s.range(), text.clone()));
            self.run_edits(specs, merge);
            self.typing = true;
            return;
        };

        let is_single_char = text.chars().count() == 1;
        if is_single_char && !self.sels.is_empty() && self.sels.iter().all(|s| !s.is_empty())
            && let Some((_, close)) = lang.surrounding_pairs.iter().find(|(o, _)| o == &text)
        {
            self.auto_surround(&text, close);
            return;
        }

        if is_single_char && self.sels.iter().all(Selection::is_empty) {
            if self.try_overtype(&text) {
                return;
            }
            if let Some(ch) = text.chars().next()
                && self.try_auto_indent_on_type(&lang, ch)
            {
                return;
            }
            if self.try_auto_close(&lang, &text, kinds) {
                return;
            }
        }

        // Plain typing with language set: preserve auto_closed ranges if editing inside them on a single line.
        let single_line = !text.contains('\n');
        let ins_len = col_len(&text);
        if single_line {
            let deltas: Vec<(u32, u32, u32)> = self
                .sels
                .iter()
                .filter(|s| s.start().line == s.end().line)
                .map(|s| (s.start().line, s.start().column, s.end().column - s.start().column))
                .collect();
            let merge = was_typing && self.sels.iter().all(Selection::is_empty);
            let specs = self.selection_specs(|_, s| Spec::new(s.range(), text.clone()));
            self.run_edits(specs, merge);
            for (line, col, rem) in deltas.into_iter().rev() {
                self.shift_auto_closed_on_line(line, col, rem, ins_len);
            }
            self.prune_auto_closed();
        } else {
            self.auto_closed.clear();
            let merge = was_typing && self.sels.iter().all(Selection::is_empty);
            let specs = self.selection_specs(|_, s| Spec::new(s.range(), text.clone()));
            self.run_edits(specs, merge);
        }
        self.typing = true;
    }

    fn auto_surround(&mut self, open: &str, close: &str) {
        self.auto_closed.clear();
        let open_len = col_len(open);
        let close_len = col_len(close);
        let mut edits = Vec::with_capacity(self.sels.len() * 2);
        let mut items = Vec::with_capacity(self.sels.len());
        let mut line_shift: HashMap<u32, u32> = HashMap::new();
        for s in &self.sels {
            let (a, b) = (s.start(), s.end());
            edits.push(Edit { range: Range { start: a, end: a }, text: open.to_string() });
            if !close.is_empty() {
                edits.push(Edit { range: Range { start: b, end: b }, text: close.to_string() });
            }
            let sh_a = *line_shift.get(&a.line).unwrap_or(&0);
            let new_start = pos(a.line, a.column + sh_a + open_len);
            let new_end = if a.line == b.line {
                let end_col = b.column + sh_a + open_len;
                *line_shift.entry(a.line).or_insert(0) += open_len + close_len;
                pos(b.line, end_col)
            } else {
                *line_shift.entry(a.line).or_insert(0) += open_len;
                let sh_b = *line_shift.get(&b.line).unwrap_or(&0);
                let end_col = b.column + sh_b;
                *line_shift.entry(b.line).or_insert(0) += close_len;
                pos(b.line, end_col)
            };
            items.push((Selection { anchor: new_start, head: new_end }, None));
        }
        self.apply_with_sels(edits, items, false);
    }

    fn try_overtype(&mut self, text: &str) -> bool {
        let len = col_len(text);
        let mut matched_indices = Vec::with_capacity(self.sels.len());
        for s in &self.sels {
            let p = s.head;
            let line = self.line(p.line);
            let rest = &line[col_to_byte(&line, p.column)..];
            if !rest.starts_with(text) {
                return false;
            }
            let Some(idx) = self.auto_closed.iter().rposition(|ac| ac.line == p.line && ac.close_start == p.column && ac.close_end == p.column + len) else {
                return false;
            };
            matched_indices.push(idx);
        }
        matched_indices.sort_unstable();
        matched_indices.dedup();
        for idx in matched_indices.into_iter().rev() {
            let ac = &mut self.auto_closed[idx];
            ac.close_start += len;
            if ac.close_start >= ac.close_end {
                self.auto_closed.remove(idx);
            }
        }
        let items: Vec<(Selection, Option<u32>)> = self.sels.iter().map(|s| (Selection::caret(pos(s.head.line, s.head.column + len)), None)).collect();
        self.install(items, self.primary);
        self.prune_auto_closed();
        true
    }

    fn try_auto_indent_on_type(&mut self, lang: &LanguageConfig, ch: char) -> bool {
        let Some(rules) = &lang.indentation_rules else {
            return false;
        };
        let mut specs = Vec::with_capacity(self.sels.len());
        for s in &self.sels {
            let p = s.head;
            let line = self.line(p.line);
            let before = &line[..col_to_byte(&line, p.column)];
            if !before.trim_matches([' ', '\t']).is_empty() {
                return false;
            }
            let after_type = format!("{before}{ch}");
            if rules.decrease_indent_pattern.is_match(before) || !rules.decrease_indent_pattern.is_match(&after_type) {
                return false;
            }
            let Some(desired) = self.desired_dedent_for_line(lang, p.line) else {
                return false;
            };
            if self.normalize_indent(before) == desired {
                return false;
            }
            specs.push(Spec::new(Range { start: pos(p.line, 0), end: p }, format!("{desired}{ch}")));
        }
        self.auto_closed.clear();
        self.run_edits(specs, false);
        true
    }

    fn desired_dedent_for_line(&self, lang: &LanguageConfig, line_idx: u32) -> Option<String> {
        let rules = lang.indentation_rules.as_ref()?;
        let mut l = line_idx;
        while l > 0 {
            l -= 1;
            let prev = self.line(l);
            if prev.trim().is_empty() {
                continue;
            }
            if rules.un_indented_line_pattern.as_ref().is_some_and(|re| re.is_match(&prev)) {
                continue;
            }
            let prev_indent = self.normalize_indent(indent_of(&prev));
            return Some(if rules.increase_indent_pattern.is_match(&prev) {
                prev_indent
            } else {
                self.unshift_indent(&prev_indent)
            });
        }
        None
    }

    fn find_auto_close_pair<'a>(&self, lang: &'a LanguageConfig, line: &str, col: u32, ch: &str, line_idx: u32, kinds: &dyn TokenKinds) -> Option<(&'a AutoClosingPair, String)> {
        let byte = col_to_byte(line, col);
        let before = &line[..byte];
        let after = &line[byte..];
        let combined = format!("{before}{ch}");

        let mut best: Option<&AutoClosingPair> = None;
        for pair in &lang.auto_closing_pairs {
            if !pair.open.ends_with(ch) || !combined.ends_with(&pair.open) {
                continue;
            }
            if best.is_none_or(|b| pair.open.len() > b.open.len()) {
                best = Some(pair);
            }
        }
        let pair = best?;
        if let Some(re) = &pair.before_text
            && !re.is_match(before)
        {
            return None;
        }
        let kind_pos = pos(line_idx, col.saturating_sub(1));
        if !pair.is_allowed_in(kinds.kind_at(kind_pos)) {
            return None;
        }
        // Single-char quotes do not auto-close immediately after a word character (e.g. don').
        if pair.is_quote() && before.chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_') {
            return None;
        }
        // Multi-char closer whose non-whitespace tail is already right after the cursor (e.g. `/*|*/` + `*` -> `/**| */`).
        let trimmed_close = pair.close.trim_start();
        if !trimmed_close.is_empty() && trimmed_close.len() < pair.close.len() && after.starts_with(trimmed_close) {
            let prefix = &pair.close[..pair.close.len() - trimmed_close.len()];
            return Some((pair, prefix.to_string()));
        }
        let next_char = after.chars().next();
        if !lang.allows_auto_close_before(next_char, pair.is_quote()) {
            return None;
        }
        // Do not insert a closing bracket if the next char is already an unmatched closer of the same bracket pair.
        if pair.open.len() == 1 && pair.close.len() == 1 && pair.open != pair.close && after.starts_with(&pair.close) {
            let open_cnt = line.matches(&pair.open).count();
            let close_cnt = line.matches(&pair.close).count();
            if close_cnt > open_cnt {
                return None;
            }
        }
        Some((pair, pair.close.clone()))
    }

    fn try_auto_close(&mut self, lang: &LanguageConfig, ch: &str, kinds: &dyn TokenKinds) -> bool {
        let ch_len = col_len(ch);
        let mut close_texts = Vec::with_capacity(self.sels.len());
        for s in &self.sels {
            let p = s.head;
            let line = self.line(p.line);
            let Some((_, close_ins)) = self.find_auto_close_pair(lang, &line, p.column, ch, p.line, kinds) else {
                return false;
            };
            close_texts.push(close_ins);
        }
        let mut specs = Vec::with_capacity(self.sels.len());
        let mut new_entries = Vec::with_capacity(self.sels.len());
        let mut line_shift: HashMap<u32, u32> = HashMap::new();
        for (s, close_ins) in self.sels.iter().zip(close_texts) {
            let p = s.head;
            let sh = *line_shift.get(&p.line).unwrap_or(&0);
            let open_end_col = p.column + sh + ch_len;
            let close_len = col_len(&close_ins);
            let inserted_total = ch_len + close_len;
            *line_shift.entry(p.line).or_insert(0) += inserted_total;
            specs.push(Spec {
                range: s.range(),
                text: format!("{ch}{close_ins}"),
                caret: Caret::Col(open_end_col, 0),
            });
            if close_len > 0 {
                new_entries.push((p.line, p.column, open_end_col, open_end_col + close_len, inserted_total));
            }
        }
        self.run_edits(specs, false);
        for (line, orig_col, start_col, close_end, total) in new_entries {
            self.shift_auto_closed_on_line(line, orig_col, 0, total);
            self.auto_closed.push(AutoClosed { line, start_col, close_start: start_col, close_end });
        }
        self.prune_auto_closed();
        true
    }

    fn delete_left_cmd(&mut self) {
        if let Some(lang) = self.language.clone()
            && self.sels.iter().all(Selection::is_empty)
            && self.try_auto_closing_delete(&lang)
        {
            return;
        }
        let deltas: Vec<(u32, u32, u32)> = self
            .sels
            .iter()
            .filter_map(|sel| {
                let r = if sel.is_empty() { self.delete_left(sel.head) } else { sel.range() };
                (r.start.line == r.end.line).then(|| (r.start.line, r.start.column, r.end.column - r.start.column))
            })
            .collect();
        let all_single_line = deltas.len() == self.sels.len();
        let specs = self.selection_specs(|s, sel| s.delete_or(sel, |s, p| s.delete_left(p)));
        self.run_edits(specs, false);
        if all_single_line {
            for (line, col, rem) in deltas.into_iter().rev() {
                self.shift_auto_closed_on_line(line, col, rem, 0);
            }
            self.prune_auto_closed();
        } else {
            self.auto_closed.clear();
        }
    }

    fn try_auto_closing_delete(&mut self, lang: &LanguageConfig) -> bool {
        let mut ranges = Vec::with_capacity(self.sels.len());
        let mut consumed = Vec::with_capacity(self.sels.len());
        for s in &self.sels {
            let p = s.head;
            if p.column == 0 {
                return false;
            }
            let line = self.line(p.line);
            let byte = col_to_byte(&line, p.column);
            let Some(prev_ch) = line[..byte].chars().next_back() else {
                return false;
            };
            let Some(next_ch) = line[byte..].chars().next() else {
                return false;
            };
            let prev_str = prev_ch.to_string();
            let next_str = next_ch.to_string();
            let is_single_pair = lang.auto_closing_pairs.iter().any(|pair| pair.open == prev_str && pair.close == next_str);
            if !is_single_pair {
                return false;
            }
            let prev_len = prev_ch.len_utf16() as u32;
            let next_len = next_ch.len_utf16() as u32;
            let Some(idx) = self.auto_closed.iter().rposition(|ac| {
                ac.line == p.line && ac.start_col == p.column && ac.close_start == p.column && ac.close_end == p.column + next_len
            }) else {
                return false;
            };
            ranges.push(Range { start: pos(p.line, p.column - prev_len), end: pos(p.line, p.column + next_len) });
            consumed.push((idx, p.line, p.column - prev_len, prev_len + next_len));
        }
        let specs: Vec<Spec> = ranges.into_iter().map(|r| Spec::new(r, "")).collect();
        self.run_edits(specs, false);
        consumed.sort_by_key(|c| std::cmp::Reverse(c.0));
        for (idx, _, _, _) in &consumed {
            self.auto_closed.remove(*idx);
        }
        for (_, line, col, rem) in consumed.into_iter().rev() {
            self.shift_auto_closed_on_line(line, col, rem, 0);
        }
        self.prune_auto_closed();
        true
    }

    fn enter_with_lang(&self, sel: &Selection, lang: &LanguageConfig) -> Spec {
        let (start, end) = (sel.start(), sel.end());
        let line = self.line(start.line);
        let before = &line[..col_to_byte(&line, start.column)];
        let after_line = self.line(end.line);
        let after = &after_line[col_to_byte(&after_line, end.column)..];
        let prev_line = (start.line > 0).then(|| self.line(start.line - 1));
        let raw_indent = {
            let i = indent_of(&line);
            &i[..i.len().min(before.len())]
        };

        // 1. onEnterRules (first matching rule wins).
        for rule in &lang.on_enter_rules {
            if !rule.before_text.is_match(before) {
                continue;
            }
            if rule.after_text.as_ref().is_some_and(|re| !re.is_match(after)) {
                continue;
            }
            if rule.previous_line_text.as_ref().is_some_and(|re| !prev_line.as_deref().is_some_and(|p| re.is_match(p))) {
                continue;
            }
            let mut base = raw_indent.to_string();
            if let Some(rm) = rule.action.remove_text {
                let mut left = rm as usize;
                while left > 0 && !base.is_empty() {
                    base.pop();
                    left -= 1;
                }
            }
            let app = rule.action.append_text.as_deref().unwrap_or("");
            let expand_app = |prefix: &str, a: &str| -> String {
                if a.is_empty() {
                    return prefix.to_string();
                }
                if a.chars().all(|c| c == ' ' || c == '\t') {
                    self.normalize_indent(&format!("{prefix}{a}"))
                } else {
                    format!("{prefix}{a}")
                }
            };
            return match rule.action.indent {
                IndentAction::None => {
                    let next = expand_app(&base, app);
                    Spec::new(sel.range(), format!("\n{next}"))
                }
                IndentAction::Indent => {
                    let deeper = self.shift_indent(&base);
                    let next = expand_app(&deeper, app);
                    Spec::new(sel.range(), format!("\n{next}"))
                }
                IndentAction::Outdent => {
                    let out = self.unshift_indent(&base);
                    let next = expand_app(&out, app);
                    Spec::new(sel.range(), format!("\n{next}"))
                }
                IndentAction::IndentOutdent => {
                    let mid = if app.is_empty() { self.shift_indent(&base) } else { expand_app(&base, app) };
                    Spec { range: sel.range(), text: format!("\n{mid}\n{base}"), caret: Caret::PrevLineCol(col_len(&mid)) }
                }
            };
        }

        let base = self.normalize_indent(raw_indent);

        // 2. Enter between a configured bracket pair -> split across lines with inner indent.
        let bt = before.trim_end();
        let at = after.trim_start();
        for (open, close) in &lang.brackets {
            if !open.is_empty() && !close.is_empty() && bt.ends_with(open.as_str()) && at.starts_with(close.as_str()) {
                let deeper = self.shift_indent(&base);
                return Spec { range: sel.range(), text: format!("\n{deeper}\n{base}"), caret: Caret::PrevLineCol(col_len(&deeper)) };
            }
        }

        // 3. Indentation rules (increaseIndentPattern / indentNextLinePattern).
        if let Some(rules) = &lang.indentation_rules
            && (rules.increase_indent_pattern.is_match(before)
                || rules.indent_next_line_pattern.as_ref().is_some_and(|re| re.is_match(before)))
        {
            let deeper = self.shift_indent(&base);
            return Spec::new(sel.range(), format!("\n{deeper}"));
        }

        Spec::new(sel.range(), format!("\n{base}"))
    }

    fn toggle_line_comment(&mut self) {
        let Some(lang) = self.language.clone() else {
            return;
        };
        let Some(lc) = lang.comments.line_comment.as_ref() else {
            if lang.comments.block_comment.is_some() {
                self.toggle_block_comment();
            }
            return;
        };
        let tok = lc.comment.as_str();
        let no_indent = lc.no_indent;
        let tok_with_space = format!("{tok} ");
        let tok_cols = col_len(tok);
        let tok_space_cols = col_len(&tok_with_space);

        // Compute line spans per selection and skip overlapping first lines (matching VS Code).
        let mut groups: Vec<(u32, u32)> = Vec::new();
        for s in &self.sels {
            let (a, b) = (s.start(), s.end());
            let mut start_line = a.line;
            let end_line = if a.line != b.line && b.column == 0 { b.line - 1 } else { b.line };
            if let Some(&(_, prev_end)) = groups.last()
                && start_line <= prev_end
            {
                start_line = prev_end + 1;
            }
            if start_line <= end_line {
                groups.push((start_line, end_line));
            }
        }

        let mut edits = Vec::new();
        let mut line_edits: HashMap<u32, (u32, u32, u32)> = HashMap::new();

        for (start_line, end_line) in groups {
            let single = start_line == end_line;
            let lines: Vec<(u32, String, Option<u32>)> = (start_line..=end_line)
                .map(|l| {
                    let txt = self.line(l);
                    let first = first_non_ws(&txt);
                    (l, txt, first)
                })
                .collect();

            let active: Vec<&(u32, String, Option<u32>)> = if single {
                lines.iter().collect()
            } else {
                lines.iter().filter(|(_, _, f)| f.is_some()).collect()
            };
            if active.is_empty() {
                continue;
            }

            let all_commented = active.iter().all(|(_, txt, first)| {
                first.is_some_and(|c| txt[col_to_byte(txt, c)..].starts_with(tok))
            });

            if all_commented {
                for &&(l, ref txt, first) in &active {
                    let c = first.unwrap();
                    let rest = &txt[col_to_byte(txt, c)..];
                    let remove_cols = if rest.starts_with(&tok_with_space) { tok_space_cols } else { tok_cols };
                    edits.push(Edit { range: Range { start: pos(l, c), end: pos(l, c + remove_cols) }, text: String::new() });
                    line_edits.insert(l, (c, c + remove_cols, 0));
                }
            } else {
                let min_col = if no_indent {
                    0
                } else if single {
                    active[0].2.unwrap_or(col_len(&active[0].1))
                } else {
                    active.iter().filter_map(|(_, _, f)| *f).min().unwrap_or(0)
                };
                for &&(l, _, _) in &active {
                    edits.push(Edit { range: Range { start: pos(l, min_col), end: pos(l, min_col) }, text: tok_with_space.clone() });
                    line_edits.insert(l, (min_col, min_col, tok_space_cols));
                }
            }
        }

        if edits.is_empty() {
            return;
        }
        let map_pos = |p: Position| match line_edits.get(&p.line) {
            Some(&(es, ee, ins)) => {
                if p.column < es {
                    p
                } else if p.column >= ee {
                    pos(p.line, p.column - (ee - es) + ins)
                } else {
                    pos(p.line, es)
                }
            }
            None => p,
        };
        let items: Vec<(Selection, Option<u32>)> = self.sels.iter().map(|s| (Selection { anchor: map_pos(s.anchor), head: map_pos(s.head) }, None)).collect();
        self.auto_closed.clear();
        self.apply_with_sels(edits, items, false);
    }

    fn toggle_block_comment(&mut self) {
        let Some(lang) = self.language.clone() else {
            return;
        };
        let Some((open, close)) = lang.comments.block_comment.as_ref() else {
            return;
        };
        let open_len = col_len(open);
        let close_len = col_len(close);

        let mut edits = Vec::new();
        let mut items = Vec::with_capacity(self.sels.len());
        let mut line_shift: HashMap<u32, i64> = HashMap::new();
        let shifted = |line: u32, col: u32, sh: i64| pos(line, (col as i64 + sh) as u32);

        for s in &self.sels {
            let (a, b) = (s.start(), s.end());
            let selected = self.buffer.text_in(s.range());
            let line_a = self.line(a.line);
            let line_b = self.line(b.line);
            let before_a = &line_a[..col_to_byte(&line_a, a.column)];
            let after_b = &line_b[col_to_byte(&line_b, b.column)..];

            // Case 1: selection itself is wrapped by open..close.
            if selected.starts_with(open.as_str()) && selected.ends_with(close.as_str()) && selected.len() >= open.len() + close.len() {
                let inner_after_open = &selected[open.len()..selected.len() - close.len()];
                let lead_space = inner_after_open.starts_with(' ') as u32;
                let trail_space = (inner_after_open.len() > lead_space as usize && inner_after_open.ends_with(' ')) as u32;
                let rm_open = open_len + lead_space;
                let rm_close = close_len + trail_space;
                edits.push(Edit { range: Range { start: a, end: pos(a.line, a.column + rm_open) }, text: String::new() });
                edits.push(Edit { range: Range { start: pos(b.line, b.column - rm_close), end: b }, text: String::new() });
                let sh_a = *line_shift.get(&a.line).unwrap_or(&0);
                let new_start = shifted(a.line, a.column, sh_a);
                let new_end = if a.line == b.line {
                    *line_shift.entry(a.line).or_insert(0) -= (rm_open + rm_close) as i64;
                    shifted(b.line, b.column - rm_open - rm_close, sh_a)
                } else {
                    *line_shift.entry(a.line).or_insert(0) -= rm_open as i64;
                    let sh_b = *line_shift.get(&b.line).unwrap_or(&0);
                    *line_shift.entry(b.line).or_insert(0) -= rm_close as i64;
                    shifted(b.line, b.column - rm_close, sh_b)
                };
                items.push((Selection { anchor: new_start, head: new_end }, None));
                continue;
            }

            // Case 2: selection is immediately enclosed by open (before a) and close (after b).
            let before_trimmed = before_a.strip_suffix(' ').unwrap_or(before_a);
            let lead_space = (before_trimmed.len() < before_a.len()) as u32;
            let after_trimmed = after_b.strip_prefix(' ').unwrap_or(after_b);
            let trail_space = (after_trimmed.len() < after_b.len()) as u32;
            if before_trimmed.ends_with(open.as_str()) && after_trimmed.starts_with(close.as_str()) {
                let rm_open = open_len + lead_space;
                let rm_close = close_len + trail_space;
                let open_start = pos(a.line, a.column - rm_open);
                let close_end = pos(b.line, b.column + rm_close);
                edits.push(Edit { range: Range { start: open_start, end: a }, text: String::new() });
                edits.push(Edit { range: Range { start: b, end: close_end }, text: String::new() });
                let sh_a = *line_shift.get(&a.line).unwrap_or(&0);
                let new_start = shifted(open_start.line, open_start.column, sh_a);
                let new_end = if a.line == b.line {
                    *line_shift.entry(a.line).or_insert(0) -= (rm_open + rm_close) as i64;
                    shifted(b.line, b.column - rm_open, sh_a)
                } else {
                    *line_shift.entry(a.line).or_insert(0) -= rm_open as i64;
                    let sh_b = *line_shift.get(&b.line).unwrap_or(&0);
                    *line_shift.entry(b.line).or_insert(0) -= rm_close as i64;
                    shifted(b.line, b.column, sh_b)
                };
                items.push((Selection { anchor: new_start, head: new_end }, None));
                continue;
            }

            // Case 3: wrap selection (or insert empty block comment at caret).
            if s.is_empty() {
                let inserted = format!("{open}  {close}");
                let ins_len = col_len(&inserted);
                let sh_a = *line_shift.get(&a.line).unwrap_or(&0);
                *line_shift.entry(a.line).or_insert(0) += ins_len as i64;
                edits.push(Edit { range: Range { start: a, end: a }, text: inserted });
                items.push((Selection::caret(shifted(a.line, a.column + open_len + 1, sh_a)), None));
            } else {
                let pre = format!("{open} ");
                let post = format!(" {close}");
                let pre_len = col_len(&pre);
                let post_len = col_len(&post);
                edits.push(Edit { range: Range { start: a, end: a }, text: pre });
                edits.push(Edit { range: Range { start: b, end: b }, text: post });
                let sh_a = *line_shift.get(&a.line).unwrap_or(&0);
                let new_start = shifted(a.line, a.column + pre_len, sh_a);
                let new_end = if a.line == b.line {
                    *line_shift.entry(a.line).or_insert(0) += (pre_len + post_len) as i64;
                    shifted(b.line, b.column + pre_len, sh_a)
                } else {
                    *line_shift.entry(a.line).or_insert(0) += pre_len as i64;
                    let sh_b = *line_shift.get(&b.line).unwrap_or(&0);
                    *line_shift.entry(b.line).or_insert(0) += post_len as i64;
                    shifted(b.line, b.column, sh_b)
                };
                items.push((Selection { anchor: new_start, head: new_end }, None));
            }
        }

        if edits.is_empty() {
            return;
        }
        self.auto_closed.clear();
        self.apply_with_sels(edits, items, false);
    }

    fn composition_type(&mut self, text: String, replace_prev: u32, merge: bool) {
        self.auto_closed.clear();
        let specs = self.selection_specs(|_, s| {
            let start = pos(s.start().line, s.start().column.saturating_sub(replace_prev));
            Spec::new(Range { start, end: s.end() }, text.clone())
        });
        self.run_edits(specs, merge);
    }

    /// New line with the current indentation; one level deeper after an opening bracket, and a closing
    /// bracket right after the cursor moves to its own line (VS Code's default bracket rules).
    fn enter(&self, sel: &Selection) -> Spec {
        let (start, end) = (sel.start(), sel.end());
        let line = self.line(start.line);
        let before: String = line.chars().take(start.column as usize).collect(); // shortcut: columns are UTF-16, equal to chars below the BMP only
        let indent = {
            let i = indent_of(&line);
            self.normalize_indent(&i[..i.len().min(before.len())])
        };
        let after = self.line(end.line);
        let after = after.chars().skip(end.column as usize).collect::<String>();
        let open = before.trim_end().chars().last().filter(|c| "([{".contains(*c));
        let Some(open) = open else { return Spec::new(sel.range(), format!("\n{indent}")) };
        let close = match open { '(' => ')', '[' => ']', _ => '}' };
        let deeper = self.normalize_indent(&format!("{indent}{}", if self.options.insert_spaces { " ".repeat(self.options.tab_size as usize) } else { "\t".to_string() }));
        if after.trim_start().starts_with(close) {
            Spec { range: sel.range(), text: format!("\n{deeper}\n{indent}"), caret: Caret::PrevLineCol(col_len(&deeper)) }
        } else {
            Spec::new(sel.range(), format!("\n{deeper}"))
        }
    }

    /// Re-writes whitespace as spaces (or tabs when insertSpaces is off), keeping its visible width.
    fn normalize_indent(&self, ws: &str) -> String {
        self.normalize_width(visible_col(ws, col_len(ws), self.options.tab_size))
    }

    fn normalize_width(&self, width: u32) -> String {
        if self.options.insert_spaces {
            " ".repeat(width as usize)
        } else {
            format!("{}{}", "\t".repeat((width / self.options.tab_size) as usize), " ".repeat((width % self.options.tab_size) as usize))
        }
    }

    fn indent_unit(&self, vis: u32) -> String {
        if self.options.insert_spaces { " ".repeat((self.options.tab_size - vis % self.options.tab_size) as usize) } else { "\t".to_string() }
    }

    fn paste(&mut self, text: String, per_cursor: Option<Vec<String>>, whole_line: bool) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let n = self.sels.len();
        let per = per_cursor.filter(|v| v.len() == n).or_else(|| {
            let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
            (n > 1 && !whole_line && lines.len() == n).then_some(lines) // one line per cursor, like Code-OSS's default
        });
        let specs = self
            .sels
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let t = per.as_ref().map_or_else(|| text.clone(), |v| v[i].clone());
                if whole_line && s.is_empty() {
                    // cursors on one line all insert at its start, so the earlier ones end up below the later ones' text
                    let later: u32 = self.sels[i + 1..].iter().take_while(|o| o.is_empty() && o.head.line == s.head.line).map(|_| t.matches('\n').count() as u32).sum();
                    Spec { range: Range { start: pos(s.head.line, 0), end: pos(s.head.line, 0) }, text: t, caret: Caret::Col(s.head.column, later) }
                } else {
                    Spec::new(s.range(), t)
                }
            })
            .collect();
        self.run_edits(specs, false);
    }

    fn copy_info(&self) -> (String, Vec<String>, bool) {
        if self.sels.len() == 1 && self.sels[0].is_empty() {
            let t = format!("{}\n", self.line(self.sels[0].head.line));
            return (t.clone(), vec![t], true);
        }
        let per: Vec<String> = self.sels.iter().map(|s| if s.is_empty() { format!("{}\n", self.line(s.head.line)) } else { self.buffer.text_in(s.range()) }).collect();
        // empty cursors on one line copy that line once
        let mut parts: Vec<String> = vec![];
        let mut last_empty_line = None;
        for (s, t) in self.sels.iter().zip(&per) {
            if s.is_empty() && last_empty_line == Some(s.head.line) {
                continue;
            }
            last_empty_line = s.is_empty().then_some(s.head.line);
            parts.push(t.clone());
        }
        (parts.join("\n"), per, false)
    }

    fn insert_cursors(&mut self, up: bool) {
        let mut items: Vec<(Selection, Option<u32>)> = self.sels.iter().zip(&self.sticky).map(|(s, st)| (*s, *st)).collect();
        for s in &self.sels {
            let edge = if up { s.start().line == 0 } else { s.end().line == self.last_line() };
            if edge {
                continue;
            }
            let go = |p: Position| if up { self.up(p, None, 1).0 } else { self.down(p, None, 1).0 };
            items.push((Selection { anchor: go(s.anchor), head: go(s.head) }, None));
        }
        self.install(items, self.primary);
    }

    fn add_next_match(&mut self) {
        let sep = self.options.word_separators.clone();
        let primary = self.primary();
        if primary.is_empty() {
            let mut sels = self.sels.clone();
            for s in sels.iter_mut().filter(|s| s.is_empty()) {
                let l = s.head.line;
                if let Some((a, b)) = word_at(&self.line(l), s.head.column, &sep) {
                    *s = Selection { anchor: pos(l, a), head: pos(l, b) };
                }
            }
            self.install_plain(sels, self.primary);
            self.find_whole_word = Some(true);
            return;
        }
        // nothing new found: the primary comes out left-to-right
        let forward = |s: &mut Self| {
            let mut sels = s.sels.clone();
            sels[s.primary] = Selection { anchor: primary.start(), head: primary.end() };
            s.install_plain(sels, s.primary);
        };
        if primary.start().line != primary.end().line {
            forward(self);
            return; // shortcut: multi-line selections are not searched for
        }
        let whole = self.find_whole_word.unwrap_or(false);
        let needle: Vec<char> = self.buffer.text_in(primary.range()).chars().flat_map(char::to_lowercase).collect();
        let from = self.last_match.unwrap_or(primary.end());
        let (mut line, mut col) = (from.line, from.column);
        for _ in 0..=self.buffer.line_count() {
            let text = self.line(line);
            let hay: Vec<(u32, char)> = {
                let mut c = 0;
                text.chars().map(|ch| { let at = c; c += ch.len_utf16() as u32; (at, ch) }).collect()
            };
            let lower: Vec<char> = hay.iter().flat_map(|(_, c)| c.to_lowercase()).collect();
            // lowercase can change length; only search lines where it does not
            if lower.len() == hay.len() && lower.len() >= needle.len() {
                for i in 0..=lower.len() - needle.len() {
                    if hay[i].0 < col || lower[i..i + needle.len()] != needle[..] {
                        continue;
                    }
                    let a = hay[i].0;
                    let b = hay.get(i + needle.len()).map_or(self.buffer.line_len(line), |(at, _)| *at);
                    let is_word = |c: char| !c.is_whitespace() && !sep.contains(c);
                    if whole && ((i > 0 && is_word(hay[i - 1].1)) || hay.get(i + needle.len()).is_some_and(|(_, c)| is_word(*c))) {
                        continue;
                    }
                    let new = Selection { anchor: pos(line, a), head: pos(line, b) };
                    if self.sels.iter().any(|s| s.range() == new.range()) {
                        forward(self);
                        return;
                    }
                    let mut sels = self.sels.clone();
                    sels.push(new);
                    self.install_plain(sels, self.primary);
                    self.last_match = Some(new.end());
                    return;
                }
            }
            line = if line == self.last_line() { 0 } else { line + 1 };
            col = 0;
        }
        forward(self);
    }

    // ---- dispatch --------------------------------------------------------------------------

    pub fn exec(&mut self, cmd: Command) -> Effect {
        self.exec_with(cmd, &NoKinds)
    }

    pub fn exec_with(&mut self, cmd: Command, kinds: &dyn TokenKinds) -> Effect {
        let was_typing = std::mem::replace(&mut self.typing, false);
        let was_composing = std::mem::replace(&mut self.composing, false);
        let keep_ac = matches!(cmd, Command::Type(_) | Command::DeleteLeft);
        if !matches!(cmd, Command::AddSelectionToNextFindMatch) {
            self.find_whole_word = None;
            self.last_match = None;
        }
        let tab = self.options.tab_size;
        match cmd {
            Command::CursorLeft { select } => self.move_each(select, |s, sel, _| (if !select && !sel.is_empty() { sel.start() } else { s.left_of(sel.head) }, None)),
            Command::CursorRight { select } => self.move_each(select, |s, sel, _| (if !select && !sel.is_empty() { sel.end() } else { s.right_of(sel.head) }, None)),
            Command::CursorUp { select } => self.move_vertical(select, false, 1),
            Command::CursorDown { select } => self.move_vertical(select, true, 1),
            Command::CursorPageUp { select, page } => self.move_vertical(select, false, page),
            Command::CursorPageDown { select, page } => self.move_vertical(select, true, page),
            Command::CursorWordStartLeft { select } => self.move_each(select, |s, sel, _| (s.word_left_of(sel.head), None)),
            Command::CursorWordEndRight { select } => self.move_each(select, |s, sel, _| (s.word_right_of(sel.head), None)),
            Command::CursorHome { select } => self.move_each(select, |s, sel, _| (s.home_of(sel.head), None)),
            Command::CursorEnd { select } => self.move_each(select, |s, sel, _| (s.end_of(sel.head.line), None)),
            Command::CursorTop { select } => self.move_each(select, |_, _, _| (pos(0, 0), None)),
            Command::CursorBottom { select } => self.move_each(select, |s, _, _| (s.end_of(s.last_line()), None)),
            Command::SelectAll => {
                let all = Selection { anchor: pos(0, 0), head: self.end_of(self.last_line()) };
                self.install_plain(vec![all], 0);
            }
            Command::SetCursors(sels) => {
                if !sels.is_empty() {
                    self.install_plain(sels, 0);
                }
            }
            Command::RemoveSecondaryCursors => {
                let p = self.primary();
                self.install_plain(vec![p], 0);
            }
            Command::InsertCursorAbove => self.insert_cursors(true),
            Command::InsertCursorBelow => self.insert_cursors(false),
            Command::AddSelectionToNextFindMatch => self.add_next_match(),
            Command::Type(text) => self.type_text(text, was_typing, kinds),
            Command::Paste { text, per_cursor, whole_line } => {
                self.auto_closed.clear();
                self.paste(text, per_cursor, whole_line);
            }
            Command::DeleteLeft => self.delete_left_cmd(),
            Command::DeleteRight => {
                let specs = self.selection_specs(|s, sel| s.delete_or(sel, |s, p| Range { start: p, end: s.right_of(p) }));
                self.run_edits(specs, false);
            }
            Command::DeleteWordLeft => {
                let specs = self.selection_specs(|s, sel| s.delete_or(sel, |s, p| Range { start: s.delete_word_left_start(p), end: p }));
                self.run_edits(specs, false);
            }
            Command::DeleteWordRight => {
                let specs = self.selection_specs(|s, sel| s.delete_or(sel, |s, p| Range { start: p, end: s.delete_word_right_end(p) }));
                self.run_edits(specs, false);
            }
            Command::Enter => {
                self.auto_closed.clear();
                let specs = match self.language.clone() {
                    Some(lang) => self.selection_specs(|s, sel| s.enter_with_lang(sel, &lang)),
                    None => self.selection_specs(|s, sel| s.enter(sel)),
                };
                self.run_edits(specs, false);
            }
            Command::Tab => {
                // several lines, or one whole line, are indented as lines; anything else inserts at the selection
                let whole = |s: &Self, sel: &Selection| sel.start().line != sel.end().line || (!sel.is_empty() && sel.start().column == 0 && sel.end().column == s.buffer.line_len(sel.end().line));
                if self.sels.iter().any(|sel| whole(self, sel)) {
                    self.shift_lines(false);
                } else {
                    let specs = self.selection_specs(|s, sel| {
                        let line = s.line(sel.start().line);
                        let unit = s.normalize_width(tab);
                        if sel.is_empty() && !line.is_empty() && line.trim_matches([' ', '\t']).is_empty() && !line.starts_with(&unit) {
                            return Spec { range: Range { start: pos(sel.head.line, 0), end: pos(sel.head.line, col_len(&line)) }, text: unit, caret: Caret::End };
                        }
                        let vis = visible_col(&line, sel.start().column, tab);
                        Spec::new(sel.range(), s.indent_unit(vis))
                    });
                    self.run_edits(specs, false);
                }
            }
            Command::Outdent => self.shift_lines(true),
            Command::Copy => {
                let (text, per_cursor, whole_line) = self.copy_info();
                return Effect::Clipboard { text, per_cursor, whole_line };
            }
            Command::Cut => {
                let (text, per_cursor, whole_line) = self.copy_info();
                let specs = self.selection_specs(|s, sel| {
                    if sel.is_empty() {
                        let l = sel.head.line;
                        let range = if l < s.last_line() { Range { start: pos(l, 0), end: pos(l + 1, 0) } } else if l > 0 { Range { start: s.end_of(l - 1), end: s.end_of(l) } } else { Range { start: pos(0, 0), end: s.end_of(0) } };
                        Spec::new(range, "")
                    } else {
                        Spec::new(sel.range(), "")
                    }
                });
                self.run_edits(specs, false);
                return Effect::Clipboard { text, per_cursor, whole_line };
            }
            Command::Undo => {
                self.auto_closed.clear();
                if let Some(ranges) = self.buffer.undo() {
                    self.restore(ranges);
                }
            }
            Command::Redo => {
                self.auto_closed.clear();
                if let Some(ranges) = self.buffer.redo() {
                    self.restore(ranges);
                }
            }
            Command::ToggleLineComment => self.toggle_line_comment(),
            Command::ToggleBlockComment => self.toggle_block_comment(),
            Command::CompositionType { text, replace_prev } => {
                self.composition_type(text, replace_prev, was_composing);
                self.composing = true;
            }
        }
        if !keep_ac {
            self.prune_auto_closed();
        }
        Effect::None
    }

    fn restore(&mut self, ranges: Vec<Range>) {
        match self.states.get(&self.buffer.version()).cloned() {
            Some((sels, primary)) => self.install_plain(sels, primary),
            None => self.install_plain(ranges.into_iter().map(|r| Selection::caret(r.end)).collect(), 0),
        }
    }
}

/// Where `p` (in the text before `edits`) ends up after them; `new_ranges` is what `Buffer::apply` returned.
/// A position inside a replaced range moves to the end of the new text.
fn map_through_edits(p: Position, edits: &[Edit], new_ranges: &[Range]) -> Position {
    let mut last: Option<(Position, Position)> = None; // (old end, new end) of the last edit ending at or before p
    for (e, n) in edits.iter().zip(new_ranges) {
        if e.range.start < p && p < e.range.end {
            return n.end;
        }
        if e.range.end <= p && last.is_none_or(|(old_end, _)| e.range.end >= old_end) {
            last = Some((e.range.end, n.end));
        }
    }
    match last {
        None => p,
        Some((old_end, new_end)) if p.line == old_end.line => Position { line: new_end.line, column: new_end.column + (p.column - old_end.column) },
        Some((old_end, new_end)) => Position { line: p.line + new_end.line - old_end.line, column: p.column },
    }
}
