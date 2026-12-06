//! Word classes and word-wise movement within one line. Columns are UTF-16 units.

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Regular,
    Separator,
    Whitespace,
}

fn class(c: char, separators: &str) -> Class {
    if c == ' ' || c == '\t' {
        Class::Whitespace
    } else if separators.contains(c) {
        Class::Separator
    } else {
        Class::Regular
    }
}

/// Each char with the UTF-16 column it starts at, plus the line length as a final column.
fn chars(line: &str) -> (Vec<(u32, char)>, u32) {
    let mut col = 0;
    let v = line
        .chars()
        .map(|c| {
            let at = col;
            col += c.len_utf16() as u32;
            (at, c)
        })
        .collect();
    (v, col)
}

/// Start of the word left of `col` (skips whitespace, then one run of the same class). 0 when there is none.
pub fn word_start_left(line: &str, col: u32, separators: &str) -> u32 {
    let (cs, _) = chars(line);
    let mut i = cs.iter().take_while(|(at, _)| *at < col).count();
    while i > 0 && class(cs[i - 1].1, separators) == Class::Whitespace {
        i -= 1;
    }
    if i > 0 {
        let k = class(cs[i - 1].1, separators);
        while i > 0 && class(cs[i - 1].1, separators) == k {
            i -= 1;
        }
    }
    cs.get(i).map_or(0, |(at, _)| *at)
}

/// End of the word right of `col`: skips whitespace, one run of separators, then a word. Line end when there is none.
pub fn word_end_right(line: &str, col: u32, separators: &str) -> u32 {
    let (cs, len) = chars(line);
    let mut i = cs.iter().take_while(|(at, _)| *at < col).count();
    while i < cs.len() && class(cs[i].1, separators) == Class::Whitespace {
        i += 1;
    }
    // one separator run, then a word if one follows directly
    while i < cs.len() && class(cs[i].1, separators) == Class::Separator {
        i += 1;
    }
    while i < cs.len() && class(cs[i].1, separators) == Class::Regular {
        i += 1;
    }
    cs.get(i).map_or(len, |(at, _)| *at)
}

/// End of the run right of `col` after skipping whitespace: one run of a single class (what the delete commands remove).
pub fn word_run_end_right(line: &str, col: u32, separators: &str) -> u32 {
    let (cs, len) = chars(line);
    let mut i = cs.iter().take_while(|(at, _)| *at < col).count();
    while i < cs.len() && class(cs[i].1, separators) == Class::Whitespace {
        i += 1;
    }
    if i < cs.len() {
        let k = class(cs[i].1, separators);
        while i < cs.len() && class(cs[i].1, separators) == k {
            i += 1;
        }
    }
    cs.get(i).map_or(len, |(at, _)| *at)
}

/// The word (regular-class run) around `col`, as columns.
pub fn word_at(line: &str, col: u32, separators: &str) -> Option<(u32, u32)> {
    let (cs, len) = chars(line);
    let idx = cs.iter().position(|(at, c)| *at <= col && col < *at + c.len_utf16() as u32).or(if col == len { cs.len().checked_sub(1) } else { None })?;
    // a caret just after a word still belongs to it; just before one too
    let pick = |i: usize| (class(cs[i].1, separators) == Class::Regular).then_some(i);
    let i = pick(idx).or_else(|| idx.checked_sub(1).filter(|_| cs[idx].0 == col).and_then(pick))?;
    let (mut a, mut b) = (i, i);
    while a > 0 && class(cs[a - 1].1, separators) == Class::Regular {
        a -= 1;
    }
    while b + 1 < cs.len() && class(cs[b + 1].1, separators) == Class::Regular {
        b += 1;
    }
    Some((cs[a].0, cs.get(b + 1).map_or(len, |(at, _)| *at)))
}
