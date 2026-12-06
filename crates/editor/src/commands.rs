use crate::movement::*;
use crate::words::*;
use crate::{EditOptions, Selection};
use edoctsur_text::{Buffer, Edit, Position, Range};
use std::collections::HashMap;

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
    /// While adding next matches: whether the search is for whole words (set when the first press selected a word).
    find_whole_word: Option<bool>,
    /// End of the match added by the last AddSelectionToNextFindMatch; the next search starts there.
    last_match: Option<Position>,
    /// Selections (and primary) as they were at a buffer version, written at each edit, read by undo and redo.
    states: HashMap<u64, (Vec<Selection>, usize)>,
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
            find_whole_word: None,
            last_match: None,
            states: HashMap::new(),
        }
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
        self.find_whole_word = None;
        self.last_match = None;
        let primary = self.primary();
        self.install_plain(vec![primary], 0);
        self.run_edits(vec![Spec::new(range, text)], merge);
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
        let was_typing = std::mem::replace(&mut self.typing, false);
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
            Command::Type(text) => {
                let merge = was_typing && self.sels.iter().all(Selection::is_empty);
                let specs = self.selection_specs(|_, s| Spec::new(s.range(), text.clone()));
                self.run_edits(specs, merge);
                self.typing = true;
            }
            Command::Paste { text, per_cursor, whole_line } => self.paste(text, per_cursor, whole_line),
            Command::DeleteLeft => {
                let specs = self.selection_specs(|s, sel| s.delete_or(sel, |s, p| s.delete_left(p)));
                self.run_edits(specs, false);
            }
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
                let specs = self.selection_specs(|s, sel| s.enter(sel));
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
                if let Some(ranges) = self.buffer.undo() {
                    self.restore(ranges);
                }
            }
            Command::Redo => {
                if let Some(ranges) = self.buffer.redo() {
                    self.restore(ranges);
                }
            }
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
