//! Fuzzy matching for the completion list: scores a typed pattern against a candidate word.
//!
//! Reproduces the results of Code-OSS's `fuzzyScore` (checked by a golden file written by
//! `tools/golden/fuzzy.mjs`), written from the observed behaviour of that function and not from its source.
//! Text is compared as UTF-16 units, like JavaScript, so matched offsets are UTF-16 columns.
//!
//! The model, as observed:
//! - A matched word character is worth 1, or 5 or 7 when it is "strong": the character at the same offset as its pattern
//!   character, a camel-case hump, a separator, or the character after a separator. 7 needs the same case as the pattern.
//! - Characters that are an upper-case letter, or follow a separator, are "gap locations".
//! - The first match is penalised for the characters before it, a consecutive match earns 1 (0 at a gap location), and a
//!   gap between matches costs 5 (3 when the next match is a gap location) plus 1 for every skipped character.
//! - The match always costs 5 in all (3 when the last match is a gap location at the end of the word), and matching the
//!   whole word earns 2.
//!
//! The positions are not always those of the best total: the best total is found by dynamic programming over a rougher
//! table, and the matches are then moved right to lengthen runs of three or more consecutive matches.
//!
//! shortcut: astral characters (emoji outside the BMP) are compared as their two surrogate units and do not count as
//! separators the way Code-OSS counts them; upgrade when a golden case needs it.

/// Longest pattern and word considered, in UTF-16 units.
const MAX_LEN: usize = 128;
const NEG: i32 = i32::MIN / 4;
/// Most candidate alignments compared when the table allows several equally good ones.
const MAX_CANDIDATES: usize = 2000;

fn lower(u: u16) -> u16 {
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

/// Separators, and the symbol and emoji characters that count as separators.
fn is_sep(u: u16) -> bool {
    matches!(u, 0x20 | 0x22 | 0x24 | 0x27 | 0x28 | 0x29 | 0x2d | 0x2e | 0x2f | 0x3a | 0x3c | 0x3e | 0x5b | 0x5c | 0x5d | 0x5f | 0x7b | 0x7d | 0x09)
        || matches!(u, 0x231a..=0x231b | 0x23f0 | 0x23f3 | 0x2600..=0x27bf | 0x2b50 | 0x2b55)
}

#[derive(Clone, Copy)]
struct Cell {
    base: i32,
    gap: bool,
}

struct Matcher {
    p: Vec<u16>,
    pl: Vec<u16>,
    w: Vec<u16>,
    wl: Vec<u16>,
}

impl Matcher {
    fn up(&self, j: usize) -> bool {
        self.w[j] != self.wl[j]
    }

    fn sep_before(&self, j: usize) -> bool {
        j > 0 && is_sep(self.wl[j - 1])
    }

    /// Pattern character `i` against word character `j`: None when they differ.
    fn cell(&self, i: usize, j: usize) -> Option<Cell> {
        if self.pl[i] != self.wl[j] {
            return None;
        }
        let strong = if self.p[i] == self.w[j] { 7 } else { 5 };
        let hump = self.up(j) && (j == 0 || !self.up(j - 1));
        let sep_hit = is_sep(self.wl[j]) && (j == 0 || !is_sep(self.wl[j - 1]));
        let base = if j == i || hump {
            strong
        } else if sep_hit || self.sep_before(j) {
            5
        } else {
            1
        };
        Some(Cell { base, gap: self.up(j) || self.sep_before(j) })
    }

    /// The exact score of one alignment (`pos[i]` is where pattern character `i` matched).
    fn total(&self, pos: &[usize]) -> i32 {
        let (n, m) = (self.p.len(), self.w.len());
        let mut t = 0;
        for i in 0..n {
            let c = self.cell(i, pos[i]).expect("a matched pair");
            let open = if c.gap { 3 } else { 5 };
            t += c.base;
            if i == 0 {
                if pos[0] > 0 {
                    t -= open + pos[0] as i32;
                }
            } else if pos[i] == pos[i - 1] + 1 {
                t += i32::from(!c.gap);
            } else {
                t -= open + (pos[i] - pos[i - 1] - 1) as i32;
            }
        }
        let last = self.cell(n - 1, pos[n - 1]).expect("a matched pair");
        t -= if pos[n - 1] == m - 1 && last.gap { 3 } else { 5 };
        if n == m {
            t += 2;
        }
        t
    }
}

const DIAG: u8 = 1;
const LEFT: u8 = 2;

struct Walk<'a> {
    mt: &'a Matcher,
    arrows: &'a [Vec<u8>],
    pos: Vec<usize>,
    seen: usize,
    best: i32,
    chosen: Option<Vec<usize>>,
}

impl Walk<'_> {
    /// Visits every alignment the table allows from cell (i, j) back to the start, diagonal moves first.
    fn visit(&mut self, i: usize, j: usize) {
        if self.seen > MAX_CANDIDATES {
            return;
        }
        if i == 0 {
            self.seen += 1;
            let t = self.mt.total(&self.pos);
            self.best = self.best.max(t);
            if t == self.best {
                self.chosen = Some(self.pos.clone());
            }
            return;
        }
        let a = self.arrows[i][j];
        if a & DIAG != 0 && self.mt.cell(i - 1, j - 1).is_some() {
            self.pos[i - 1] = j - 1;
            self.visit(i - 1, j - 1);
        }
        if a & LEFT != 0 {
            self.visit(i, j - 1);
        }
    }
}

/// How much a set of matches gains from runs of consecutive matches: nothing below three, then growing faster each time.
fn run_gain(pos: &[usize]) -> usize {
    let mut gain = 0;
    let mut run = 1;
    for k in 1..=pos.len() {
        if k < pos.len() && pos[k] == pos[k - 1] + 1 {
            run += 1;
        } else {
            if run >= 3 {
                gain += (run - 1) * (run - 2) / 2;
            }
            run = 1;
        }
    }
    gain
}

/// Scores `pattern` against `word`. `None` when the pattern's characters do not occur in order, or when the first match
/// is not at the start of a word and `first_match_can_be_weak` is false. Otherwise the score (higher is better) and the
/// matched UTF-16 offsets in the word, ascending. Letter case is ignored except that a match of the same case scores more.
pub fn fuzzy_score(pattern: &str, word: &str, first_match_can_be_weak: bool) -> Option<(i32, Vec<u32>)> {
    let p: Vec<u16> = pattern.encode_utf16().take(MAX_LEN).collect();
    let w: Vec<u16> = word.encode_utf16().take(MAX_LEN).collect();
    let (n, m) = (p.len(), w.len());
    if n == 0 || n > m {
        return None;
    }
    let mt = Matcher { pl: p.iter().map(|&u| lower(u)).collect(), wl: w.iter().map(|&u| lower(u)).collect(), p, w };

    // t[i][j]: the best value of matching the first i pattern characters within the first j word characters. Skipping a
    // word character costs 1 and a match is worth at most 1, so the table only sees how many characters are skipped.
    let mut t = vec![vec![NEG; m + 1]; n + 1];
    let mut arrows = vec![vec![0u8; m + 1]; n + 1];
    for (j, v) in t[0].iter_mut().enumerate() {
        *v = -(j as i32);
    }
    for i in 1..=n {
        for j in 1..=m {
            let mut diag = NEG;
            if let Some(c) = mt.cell(i - 1, j - 1)
                && t[i - 1][j - 1] > NEG / 2
            {
                let open = if c.gap { 3 } else { 5 };
                let mut s = c.base;
                if i == 1 && j > 1 {
                    s -= open;
                }
                if i > 1 {
                    if arrows[i - 1][j - 1] & DIAG != 0 {
                        s += i32::from(!c.gap);
                    } else {
                        s -= open;
                    }
                }
                diag = t[i - 1][j - 1] + s.min(1);
            }
            let left = if t[i][j - 1] > NEG / 2 { t[i][j - 1] - 1 } else { NEG };
            let (v, a) = if left > diag {
                (left, LEFT)
            } else if left == diag {
                (left, LEFT | DIAG)
            } else {
                (diag, DIAG)
            };
            if v > NEG / 2 {
                t[i][j] = v;
                arrows[i][j] = a;
            }
        }
    }
    if t[n][m] <= NEG / 2 {
        return None;
    }

    let mut walk = Walk { mt: &mt, arrows: &arrows, pos: vec![0; n], seen: 0, best: i32::MIN, chosen: None };
    walk.visit(n, m);
    let (best, mut pos) = (walk.best, walk.chosen?);
    if !first_match_can_be_weak && mt.cell(0, pos[0]).is_none_or(|c| c.base <= 1) {
        return None;
    }

    // Move matches right (to the next equal character before the following match) while that lengthens a run.
    for _ in 0..50 {
        let mut changed = false;
        for i in 0..n {
            let lo = if i > 0 { pos[i - 1] + 1 } else { 0 };
            let hi = if i + 1 < n { pos[i + 1] } else { m };
            let mut gain = run_gain(&pos);
            let mut at = pos[i];
            for q in lo..hi {
                if q == pos[i] || mt.wl[q] != mt.pl[i] {
                    continue;
                }
                let mut alt = pos.clone();
                alt[i] = q;
                let g = run_gain(&alt);
                if g > gain {
                    gain = g;
                    at = q;
                }
            }
            if at != pos[i] {
                pos[i] = at;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    Some((best, pos.into_iter().map(|p| p as u32).collect()))
}
