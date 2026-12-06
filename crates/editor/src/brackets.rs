//! Bracket pair colour depths and matching-bracket lookup, with line-start stack checkpointing.
use crate::language::{LanguageConfig, TokenKinds};
use edoctsur_text::{Buffer, Position, Range, StandardTokenType};
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// A bracket token with its 0-based nesting depth and whether it is unmatched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BracketInfo {
    pub range: Range,
    pub depth: u32,
    pub unmatched: bool,
}

/// Lines between cached line-start open-bracket stack snapshots.
const CHECKPOINT_STRIDE: u32 = 256;
const MAX_CACHED_DOCS: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
struct CacheKey {
    buf_ptr: usize,
    version: u64,
    line_count: u32,
    sample_hash: u64,
    brackets_hash: u64,
    kinds_rev: u64,
}

struct CachedDoc {
    key: CacheKey,
    /// `checkpoints[i]` is the open-bracket stack `(pair_id, open_range)` at the start of line `i * CHECKPOINT_STRIDE`.
    checkpoints: Vec<Vec<(u16, Range)>>,
}

thread_local! {
    static BRACKET_CACHE: RefCell<Vec<CachedDoc>> = const { RefCell::new(Vec::new()) };
}

fn cache_key(buffer: &Buffer, config: &LanguageConfig, kinds_rev: u64) -> CacheKey {
    let line_count = buffer.line_count();
    let mut sh = DefaultHasher::new();
    line_count.hash(&mut sh);
    if line_count > 0 {
        buffer.line(0).hash(&mut sh);
        buffer.line(line_count / 2).hash(&mut sh);
        buffer.line(line_count - 1).hash(&mut sh);
    }
    let mut bh = DefaultHasher::new();
    config.brackets.hash(&mut bh);
    CacheKey {
        buf_ptr: std::ptr::from_ref(buffer) as usize,
        version: buffer.version(),
        line_count,
        sample_hash: sh.finish(),
        brackets_hash: bh.finish(),
        kinds_rev,
    }
}

enum Matcher<'a> {
    /// Fast path when every configured bracket token is a single ASCII byte.
    /// Each non-zero entry stores `1 + (pair_id << 1) | u8::from(is_open)` (at most 64 ASCII pairs).
    Ascii([u8; 128]),
    /// General path for multi-character or non-ASCII bracket tokens (longest match wins).
    General(Vec<(&'a str, u32, u16, bool)>),
}

impl<'a> Matcher<'a> {
    fn from_config(config: &'a LanguageConfig) -> Option<Self> {
        let mut ascii = [0u8; 128];
        let mut all_ascii = true;
        let mut count = 0u16;

        for (open, close) in &config.brackets {
            if open.is_empty() || close.is_empty() || open == close {
                continue;
            }
            let ob = open.as_bytes();
            let cb = close.as_bytes();
            if ob.len() == 1 && cb.len() == 1 && ob[0] < 128 && cb[0] < 128 && count < 64 {
                if ascii[ob[0] as usize] != 0 || ascii[cb[0] as usize] != 0 {
                    all_ascii = false;
                } else {
                    ascii[ob[0] as usize] = 1 + ((count as u8) << 1) + 1;
                    ascii[cb[0] as usize] = 1 + ((count as u8) << 1);
                }
            } else {
                all_ascii = false;
            }
            count = count.checked_add(1)?;
        }

        if count == 0 {
            return None;
        }
        if all_ascii {
            return Some(Matcher::Ascii(ascii));
        }

        let mut tokens = Vec::with_capacity(count as usize * 2);
        let mut id = 0u16;
        for (open, close) in &config.brackets {
            if open.is_empty() || close.is_empty() || open == close {
                continue;
            }
            tokens.push((open.as_str(), open.encode_utf16().count() as u32, id, true));
            tokens.push((close.as_str(), close.encode_utf16().count() as u32, id, false));
            id += 1;
        }
        // Longest token first so multi-char brackets beat single-char prefixes.
        tokens.sort_by_key(|a| std::cmp::Reverse(a.0.len()));
        Some(Matcher::General(tokens))
    }

    /// Single-pass scan over an LF-separated slice starting at `first_line`, stopping before `end_line`.
    fn scan_lines(
        &self,
        first_line: u32,
        end_line: u32,
        text: &str,
        kinds: &dyn TokenKinds,
        mut on_bracket: impl FnMut(u32, u16, bool, Range),
    ) {
        match self {
            Matcher::Ascii(table) => {
                let mut line_idx = first_line;
                let mut col = 0u32;
                for &b in text.as_bytes() {
                    if b == b'\n' {
                        line_idx += 1;
                        if line_idx >= end_line {
                            break;
                        }
                        col = 0;
                    } else if b < 128 {
                        let code = table[b as usize];
                        if code != 0 {
                            let start = Position { line: line_idx, column: col };
                            if kinds.kind_at(start) == StandardTokenType::Other {
                                let pair_id = u16::from((code - 1) >> 1);
                                let is_open = (code - 1) & 1 != 0;
                                let end = Position { line: line_idx, column: col + 1 };
                                on_bracket(line_idx, pair_id, is_open, Range { start, end });
                            }
                        }
                        col += 1;
                    } else if b >= 0xF0 {
                        col += 2;
                    } else if b >= 0xC0 {
                        col += 1;
                    }
                }
            }
            Matcher::General(_) => {
                for (i, line) in text.split('\n').enumerate() {
                    let line_idx = first_line + i as u32;
                    if line_idx >= end_line {
                        break;
                    }
                    self.scan_line(line_idx, line, kinds, |pair_id, is_open, range| {
                        on_bracket(line_idx, pair_id, is_open, range);
                    });
                }
            }
        }
    }

    fn scan_line(
        &self,
        line_idx: u32,
        text: &str,
        kinds: &dyn TokenKinds,
        mut on_bracket: impl FnMut(u16, bool, Range),
    ) {
        match self {
            Matcher::Ascii(table) => {
                let mut col = 0u32;
                for &b in text.as_bytes() {
                    if b < 128 {
                        let code = table[b as usize];
                        if code != 0 {
                            let start = Position { line: line_idx, column: col };
                            if kinds.kind_at(start) == StandardTokenType::Other {
                                let pair_id = u16::from((code - 1) >> 1);
                                let is_open = (code - 1) & 1 != 0;
                                let end = Position { line: line_idx, column: col + 1 };
                                on_bracket(pair_id, is_open, Range { start, end });
                            }
                        }
                        col += 1;
                    } else if b >= 0xF0 {
                        col += 2;
                    } else if b >= 0xC0 {
                        col += 1;
                    }
                }
            }
            Matcher::General(tokens) => {
                let mut byte_idx = 0usize;
                let mut col = 0u32;
                while byte_idx < text.len() {
                    let rest = &text[byte_idx..];
                    let mut matched = None;
                    for &(tok, utf16_len, pair_id, is_open) in tokens {
                        if rest.starts_with(tok) {
                            matched = Some((tok.len(), utf16_len, pair_id, is_open));
                            break;
                        }
                    }
                    if let Some((byte_len, utf16_len, pair_id, is_open)) = matched {
                        let start = Position { line: line_idx, column: col };
                        if kinds.kind_at(start) == StandardTokenType::Other {
                            let end = Position { line: line_idx, column: col + utf16_len };
                            on_bracket(pair_id, is_open, Range { start, end });
                        }
                        byte_idx += byte_len;
                        col += utf16_len;
                    } else {
                        let ch = rest.chars().next().unwrap();
                        byte_idx += ch.len_utf8();
                        col += ch.len_utf16() as u32;
                    }
                }
            }
        }
    }
}

/// Fetches text for `start_line..end_line` in a single rope slice.
fn slice_lines(buffer: &Buffer, start_line: u32, end_line: u32, line_count: u32) -> String {
    let start = Position { line: start_line, column: 0 };
    let end = if end_line < line_count {
        Position { line: end_line, column: 0 }
    } else {
        Position { line: line_count - 1, column: u32::MAX }
    };
    buffer.text_in(Range { start, end })
}

/// Returns `(checkpoint_line, open_stack_at_checkpoint_line)` for the latest checkpoint `<= target_line`,
/// populating/extending the per-thread checkpoint cache when `kinds.revision()` is `Some`.
fn stack_at_checkpoint(
    buffer: &Buffer,
    config: &LanguageConfig,
    matcher: &Matcher<'_>,
    kinds: &dyn TokenKinds,
    target_line: u32,
) -> (u32, Vec<(u16, Range)>) {
    let cp_idx = (target_line / CHECKPOINT_STRIDE) as usize;
    if cp_idx == 0 {
        return (0, Vec::new());
    }
    let Some(kinds_rev) = kinds.revision() else {
        return (0, Vec::new());
    };

    let key = cache_key(buffer, config, kinds_rev);
    let line_count = buffer.line_count();

    BRACKET_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let pos = cache.iter().position(|d| d.key == key);
        let doc_idx = match pos {
            Some(i) => {
                if i != 0 {
                    let item = cache.remove(i);
                    cache.insert(0, item);
                }
                0
            }
            None => {
                if cache.len() >= MAX_CACHED_DOCS {
                    cache.pop();
                }
                cache.insert(0, CachedDoc { key, checkpoints: vec![Vec::new()] });
                0
            }
        };

        let doc = &mut cache[doc_idx];
        if doc.checkpoints.len() <= cp_idx {
            let have_idx = doc.checkpoints.len() - 1;
            let from_line = have_idx as u32 * CHECKPOINT_STRIDE;
            let to_line = cp_idx as u32 * CHECKPOINT_STRIDE;
            let mut stack = doc.checkpoints[have_idx].clone();
            let mut next_cp_line = from_line + CHECKPOINT_STRIDE;

            let text = slice_lines(buffer, from_line, to_line, line_count);
            matcher.scan_lines(from_line, to_line, &text, kinds, |line_idx, pair_id, is_open, range| {
                while line_idx >= next_cp_line {
                    doc.checkpoints.push(stack.clone());
                    next_cp_line += CHECKPOINT_STRIDE;
                }
                if is_open {
                    stack.push((pair_id, range));
                } else if let Some(k) = stack.iter().rposition(|&(p, _)| p == pair_id) {
                    stack.truncate(k);
                }
            });
            while doc.checkpoints.len() <= cp_idx {
                doc.checkpoints.push(stack.clone());
            }
        }

        (cp_idx as u32 * CHECKPOINT_STRIDE, doc.checkpoints[cp_idx].clone())
    })
}

struct RangeScan {
    lines: std::ops::Range<u32>,
    out: Vec<BracketInfo>,
    stack: Vec<(u16, Option<usize>)>,
    pending_in_range: usize,
}

impl RangeScan {
    fn push(&mut self, line_idx: u32, pair_id: u16, is_open: bool, range: Range) {
        let in_range = line_idx >= self.lines.start && line_idx < self.lines.end;
        if is_open {
            let depth = self.stack.len() as u32;
            let out_idx = if in_range {
                let idx = self.out.len();
                self.out.push(BracketInfo { range, depth, unmatched: true });
                self.pending_in_range += 1;
                Some(idx)
            } else {
                None
            };
            self.stack.push((pair_id, out_idx));
        } else if let Some(k) = self.stack.iter().rposition(|&(p, _)| p == pair_id) {
            for &(_, opt_idx) in &self.stack[k..] {
                if opt_idx.is_some() {
                    self.pending_in_range -= 1;
                }
            }
            if let Some(idx) = self.stack[k].1 {
                self.out[idx].unmatched = false;
            }
            self.stack.truncate(k);
            if in_range {
                self.out.push(BracketInfo { range, depth: k as u32, unmatched: false });
            }
        } else if in_range {
            self.out.push(BracketInfo {
                range,
                depth: self.stack.len().saturating_sub(1) as u32,
                unmatched: true,
            });
        }
    }
}

/// Returns all brackets in `lines` with nesting depth counted from document start.
/// Brackets inside non-`Other` tokens (strings, comments, regexes) are ignored.
pub fn brackets_in(
    buffer: &Buffer,
    config: &LanguageConfig,
    kinds: &dyn TokenKinds,
    lines: std::ops::Range<u32>,
) -> Vec<BracketInfo> {
    let line_count = buffer.line_count();
    let end_line = lines.end.min(line_count);
    if lines.start >= end_line {
        return Vec::new();
    }
    let Some(matcher) = Matcher::from_config(config) else {
        return Vec::new();
    };

    let (start_line, init_stack) = stack_at_checkpoint(buffer, config, &matcher, kinds, lines.start);
    let mut state = RangeScan {
        lines: lines.start..end_line,
        out: Vec::new(),
        stack: init_stack.into_iter().map(|(p, _)| (p, None)).collect(),
        pending_in_range: 0,
    };

    let text = slice_lines(buffer, start_line, end_line, line_count);
    matcher.scan_lines(start_line, end_line, &text, kinds, |line_idx, pair_id, is_open, range| {
        state.push(line_idx, pair_id, is_open, range);
    });

    let mut line_idx = end_line;
    while line_idx < line_count && state.pending_in_range > 0 {
        let line_text = buffer.line(line_idx);
        matcher.scan_line(line_idx, &line_text, kinds, |pair_id, is_open, range| {
            state.push(line_idx, pair_id, is_open, range);
        });
        line_idx += 1;
    }

    state.out
}

/// Returns `(open_range, close_range)` for the bracket immediately after (preferred) or before `at`.
pub fn matching_bracket(
    buffer: &Buffer,
    config: &LanguageConfig,
    kinds: &dyn TokenKinds,
    at: Position,
) -> Option<(Range, Range)> {
    let line_count = buffer.line_count();
    if at.line >= line_count {
        return None;
    }
    let matcher = Matcher::from_config(config)?;

    // Quick check on `at.line`: find brackets touching `at` (after/containing takes priority over before).
    let mut after_target: Option<Range> = None;
    let mut before_target: Option<Range> = None;
    let cursor_line_text = buffer.line(at.line);
    matcher.scan_line(at.line, &cursor_line_text, kinds, |_, _, range| {
        if range.start.column <= at.column && at.column < range.end.column {
            after_target = Some(range);
        } else if range.end.column == at.column {
            before_target = Some(range);
        }
    });
    if after_target.is_none() && before_target.is_none() {
        return None;
    }

    let (start_line, mut stack) = stack_at_checkpoint(buffer, config, &matcher, kinds, at.line);
    let mut after_match: Option<(Range, Range)> = None;
    let mut before_match: Option<(Range, Range)> = None;
    let mut pending_targets = 0usize;

    let prefix_end = (at.line + 1).min(line_count);
    let prefix = slice_lines(buffer, start_line, prefix_end, line_count);
    matcher.scan_lines(start_line, prefix_end, &prefix, kinds, |_, pair_id, is_open, range| {
        if after_match.is_some() {
            return;
        }
        if is_open {
            if after_target == Some(range) || before_target == Some(range) {
                pending_targets += 1;
            }
            stack.push((pair_id, range));
        } else if let Some(k) = stack.iter().rposition(|&(p, _)| p == pair_id) {
            let open_range = stack[k].1;
            for &(_, r) in &stack[k..] {
                if after_target == Some(r) || before_target == Some(r) {
                    pending_targets -= 1;
                }
            }
            stack.truncate(k);
            if after_target == Some(open_range) || after_target == Some(range) {
                after_match = Some((open_range, range));
            }
            if before_target == Some(open_range) || before_target == Some(range) {
                before_match = Some((open_range, range));
            }
        }
    });

    let mut line_idx = prefix_end;
    while line_idx < line_count && after_match.is_none() && pending_targets > 0 {
        let text = buffer.line(line_idx);
        matcher.scan_line(line_idx, &text, kinds, |pair_id, is_open, range| {
            if after_match.is_some() {
                return;
            }
            if is_open {
                stack.push((pair_id, range));
            } else if let Some(k) = stack.iter().rposition(|&(p, _)| p == pair_id) {
                let open_range = stack[k].1;
                for &(_, r) in &stack[k..] {
                    if after_target == Some(r) || before_target == Some(r) {
                        pending_targets -= 1;
                    }
                }
                stack.truncate(k);
                if after_target == Some(open_range) {
                    after_match = Some((open_range, range));
                }
                if before_target == Some(open_range) {
                    before_match = Some((open_range, range));
                }
            }
        });
        line_idx += 1;
    }

    after_match.or(before_match)
}
