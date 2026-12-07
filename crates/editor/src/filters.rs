//! Command palette matching: contiguous case-insensitive substring or word-start matching
//! (matching Code-OSS's `or(matchesBaseContiguousSubString, matchesWords)`).
//!
//! Operates on UTF-16 code units so returned `(start, end)` ranges are UTF-16 columns.

fn lower_u16(u: u16) -> u16 {
    match char::from_u32(u32::from(u)) {
        Some(c) => {
            let mut it = c.to_lowercase();
            match (it.next(), it.next()) {
                (Some(l), None) if (l as u32) < 0x1_0000 => l as u16,
                _ => u,
            }
        }
        None => u,
    }
}

fn is_alnum(u: u16) -> bool {
    char::from_u32(u32::from(u)).is_some_and(char::is_alphanumeric)
}

fn is_ws(u: u16) -> bool {
    char::from_u32(u32::from(u)).is_some_and(char::is_whitespace)
}

/// Joins adjacent or overlapping `(start, end)` ranges.
fn merge_ranges(ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    for (s, e) in ranges {
        if let Some(last) = out.last_mut()
            && last.1 == s
        {
            last.1 = e;
        } else {
            out.push((s, e));
        }
    }
    out
}

/// Finds the next word boundary strictly after `pos` in `target` (or `target.len()` if none).
/// A boundary is a camelCase transition, a non-alphanumeric character (whitespace/punctuation),
/// or the first alphanumeric character following a non-alphanumeric character.
fn next_word_start(target: &[u16], from: usize) -> Option<usize> {
    for j in (from + 1)..target.len() {
        let prev = target[j - 1];
        let curr = target[j];
        // Non-alphanumeric after alphanumeric (e.g. " " after "Toggle")
        if !is_alnum(curr) {
            if is_alnum(prev) {
                return Some(j);
            }
            continue;
        }
        // Alphanumeric after non-alphanumeric
        if !is_alnum(prev) {
            return Some(j);
        }
    }
    None
}

struct WordMatcher<'a> {
    wl: &'a [u16],
    tl: &'a [u16],
    t_raw: &'a [u16],
    contiguous: bool,
    out: Vec<(u32, u32)>,
    dead: Vec<bool>,
}

impl WordMatcher<'_> {
    fn match_from(&mut self, wi: usize, ti: usize, matched_any: bool) -> bool {
        if wi == self.wl.len() {
            return matched_any;
        }
        if ti >= self.tl.len() {
            return false;
        }
        let key = (wi * self.tl.len() + ti) * 2 + usize::from(matched_any);
        if self.dead[key] {
            return false;
        }
        // Option 1: match contiguous at (wi, ti)
        if self.wl[wi] == self.tl[ti] {
            let saved = self.out.len();
            self.out.push((ti as u32, (ti + 1) as u32));
            if self.match_from(wi + 1, ti + 1, true) {
                return true;
            }
            self.out.truncate(saved);
        }
        // Option 2: advance to the next word start.
        // When `contiguous` is true and we have already started matching, we may only advance
        // to the immediately following word start (never skip an intervening word).
        // If the pattern character is whitespace and doesn't match the very next boundary,
        // skip the pattern whitespace before jumping further.
        let mut next = next_word_start(self.t_raw, ti);
        let mut skipped_ws = false;
        while let Some(nj) = next {
            if self.wl[wi] == self.tl[nj] {
                let saved = self.out.len();
                self.out.push((nj as u32, (nj + 1) as u32));
                if self.match_from(wi + 1, nj + 1, true) {
                    return true;
                }
                self.out.truncate(saved);
            }
            if !skipped_ws && is_ws(self.wl[wi]) {
                skipped_ws = true;
                if self.match_from(wi + 1, nj, matched_any) {
                    return true;
                }
            }
            if self.contiguous && matched_any {
                break;
            }
            next = next_word_start(self.t_raw, nj);
        }
        if !skipped_ws && is_ws(self.wl[wi]) && self.match_from(wi + 1, ti, matched_any) {
            return true;
        }
        self.dead[key] = true;
        false
    }
}

/// Matches `word` against word starts in `target`, returning UTF-16 `(start, end)` ranges.
/// When `contiguous` is true, matched words in `target` must be adjacent (no skipped words).
pub fn matches_words(word: &str, target: &str, contiguous: bool) -> Option<Vec<(u32, u32)>> {
    let w: Vec<u16> = word.encode_utf16().collect();
    let t: Vec<u16> = target.encode_utf16().collect();
    if w.is_empty() {
        return Some(vec![(0, 0)]);
    }
    if w.len() > t.len() {
        return None;
    }
    let wl: Vec<u16> = w.iter().map(|&u| lower_u16(u)).collect();
    let tl: Vec<u16> = t.iter().map(|&u| lower_u16(u)).collect();
    let mut matcher = WordMatcher {
        wl: &wl,
        tl: &tl,
        t_raw: &t,
        contiguous,
        out: Vec::with_capacity(wl.len()),
        dead: vec![false; wl.len() * tl.len() * 2],
    };
    if matcher.match_from(0, 0, false) {
        return Some(merge_ranges(matcher.out));
    }
    None
}

/// Matches `word` against `target` as either a case-insensitive contiguous substring or across
/// word starts (matching Code-OSS's command palette `WORD_FILTER`), returning UTF-16 `(start, end)` ranges.
pub fn matches_words_or_substring(word: &str, target: &str) -> Option<Vec<(u32, u32)>> {
    let w: Vec<u16> = word.encode_utf16().collect();
    let t: Vec<u16> = target.encode_utf16().collect();
    if w.is_empty() {
        return Some(vec![(0, 0)]);
    }
    if w.len() > t.len() {
        return None;
    }
    let wl: Vec<u16> = w.iter().map(|&u| lower_u16(u)).collect();
    let tl: Vec<u16> = t.iter().map(|&u| lower_u16(u)).collect();

    // 1. Contiguous case-insensitive substring
    if let Some(pos) = tl.windows(wl.len()).position(|win| win == wl.as_slice()) {
        return Some(vec![(pos as u32, (pos + wl.len()) as u32)]);
    }

    // 2. Word-start matching
    let mut matcher = WordMatcher {
        wl: &wl,
        tl: &tl,
        t_raw: &t,
        contiguous: false,
        out: Vec::with_capacity(wl.len()),
        dead: vec![false; wl.len() * tl.len() * 2],
    };
    if matcher.match_from(0, 0, false) {
        return Some(merge_ranges(matcher.out));
    }
    None
}
