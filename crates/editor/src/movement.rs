//! Column arithmetic on one line. Columns are UTF-16 units; "visible" columns expand tabs.
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

pub fn col_len(line: &str) -> u32 {
    line.encode_utf16().count() as u32
}

/// Byte offset of a UTF-16 column.
pub fn col_to_byte(line: &str, col: u32) -> usize {
    let mut at = 0;
    for (i, c) in line.char_indices() {
        if at >= col {
            return i;
        }
        at += c.len_utf16() as u32;
    }
    line.len()
}

/// Columns where a grapheme cluster starts, plus the line length.
fn cluster_cols(line: &str) -> Vec<u32> {
    let mut cols = Vec::new();
    let mut at = 0;
    for g in line.graphemes(true) {
        cols.push(at);
        at += g.encode_utf16().count() as u32;
    }
    cols.push(at);
    cols
}

/// Start of the grapheme cluster left of `col`. 0 stays 0.
pub fn prev_col(line: &str, col: u32) -> u32 {
    cluster_cols(line).into_iter().take_while(|c| *c < col).last().unwrap_or(0)
}

/// End of the grapheme cluster that contains or follows `col`.
pub fn next_col(line: &str, col: u32) -> u32 {
    let cols = cluster_cols(line);
    cols.iter().copied().find(|c| *c > col).unwrap_or(*cols.last().unwrap())
}

/// Start of the char (code point) left of `col`, for DeleteLeft.
pub fn prev_char_col(line: &str, col: u32) -> u32 {
    let mut at = 0;
    for c in line.chars() {
        let next = at + c.len_utf16() as u32;
        if next >= col {
            return at;
        }
        at = next;
    }
    at
}

/// Visible width of a char at visible column `vis`: tabs reach the next tab stop, wide chars two, combining marks zero, the rest one.
fn width(c: char, vis: u32, tab: u32) -> u32 {
    if c == '\t' {
        tab - vis % tab
    } else {
        match UnicodeWidthChar::width(c) {
            Some(w) => w as u32,
            None => 1,
        }
    }
}

pub fn visible_col(line: &str, col: u32, tab: u32) -> u32 {
    let (mut at, mut vis) = (0, 0);
    for c in line.chars() {
        if at >= col {
            break;
        }
        vis += width(c, vis, tab);
        at += c.len_utf16() as u32;
    }
    vis
}

/// The column whose visible column is closest to `vis`; a tie goes to the earlier column.
pub fn col_from_visible(line: &str, vis: u32, tab: u32) -> u32 {
    let (mut at, mut cur) = (0, 0);
    for c in line.chars() {
        let after = cur + width(c, cur, tab);
        if vis <= cur {
            break;
        }
        if vis < after {
            return if after - vis < vis - cur { at + c.len_utf16() as u32 } else { at };
        }
        cur = after;
        at += c.len_utf16() as u32;
    }
    at
}

/// Column of the first char that is not a space or tab; None when the line is all whitespace.
pub fn first_non_ws(line: &str) -> Option<u32> {
    let mut at = 0;
    for c in line.chars() {
        if c != ' ' && c != '\t' {
            return Some(at);
        }
        at += c.len_utf16() as u32;
    }
    None
}

/// Leading whitespace of the line.
pub fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}
