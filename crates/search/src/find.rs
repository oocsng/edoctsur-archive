use crate::query::Matcher;
use edoctsur_text::{Buffer, Position, Range};

pub const MATCHES_LIMIT: usize = 19999;

pub fn find_in_line(line: &str, m: &Matcher) -> Vec<std::ops::Range<u32>> {
    let Some(re) = m.regex() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut last_byte = 0usize;
    let mut last_col = 0u32;
    for mat in re.find_iter(line) {
        if !m.is_valid_match(line, mat.start(), mat.end()) {
            continue;
        }
        last_col += line[last_byte..mat.start()].encode_utf16().count() as u32;
        last_byte = mat.start();
        let start_col = last_col;
        last_col += line[last_byte..mat.end()].encode_utf16().count() as u32;
        last_byte = mat.end();
        out.push(start_col..last_col);
    }
    out
}

pub fn find_in_buffer(buf: &Buffer, m: &Matcher, scope: Option<&[Range]>, limit: usize) -> Vec<Range> {
    let Some(re) = m.regex() else {
        return Vec::new();
    };
    if limit == 0 || matches!(scope, Some([])) {
        return Vec::new();
    }
    if m.is_multiline() {
        find_multiline(buf, m, re, scope, limit)
    } else {
        find_single_line(buf, m, scope, limit)
    }
}

fn find_single_line(buf: &Buffer, m: &Matcher, scope: Option<&[Range]>, limit: usize) -> Vec<Range> {
    let line_count = buf.line_count();
    let (start_line, end_line) = match scope {
        None => (0, line_count),
        Some(scopes) => {
            let min = scopes.iter().map(|r| r.start.line).min().unwrap_or(0);
            let max = scopes.iter().map(|r| r.end.line.saturating_add(1)).max().unwrap_or(0).min(line_count);
            (min, max)
        }
    };
    let mut out = Vec::new();
    for line_idx in start_line..end_line {
        let line = buf.line(line_idx);
        for cols in find_in_line(&line, m) {
            let range = Range {
                start: Position { line: line_idx, column: cols.start },
                end: Position { line: line_idx, column: cols.end },
            };
            if let Some(scopes) = scope
                && !scopes.iter().any(|sc| range.start >= sc.start && range.end <= sc.end)
            {
                continue;
            }
            out.push(range);
            if out.len() >= limit {
                return out;
            }
        }
    }
    out
}

fn find_multiline(buf: &Buffer, m: &Matcher, re: &regex::Regex, scope: Option<&[Range]>, limit: usize) -> Vec<Range> {
    let full = buf.text_in(Range {
        start: Position { line: 0, column: 0 },
        end: Position { line: buf.line_count(), column: 0 },
    });
    let mut line_starts = vec![0usize];
    for (i, b) in full.bytes().enumerate() {
        if b == b'\n' {
            line_starts.push(i + 1);
        }
    }
    let byte_to_pos = |byte: usize| -> Position {
        let line = line_starts.partition_point(|&s| s <= byte).saturating_sub(1);
        let col = full[line_starts[line]..byte].encode_utf16().count() as u32;
        Position { line: line as u32, column: col }
    };
    let mut out = Vec::new();
    for mat in re.find_iter(&full) {
        if !m.is_valid_match(&full, mat.start(), mat.end()) {
            continue;
        }
        let range = Range { start: byte_to_pos(mat.start()), end: byte_to_pos(mat.end()) };
        if let Some(scopes) = scope
            && !scopes.iter().any(|sc| range.start >= sc.start && range.end <= sc.end)
        {
            continue;
        }
        out.push(range);
        if out.len() >= limit {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::TextQuery;
    use edoctsur_text::Position;

    const USUAL_SEPARATORS: &str = "`~!@#$%^&*()-=+[{]}\\|;:'\",.<>/?";

    fn buf(s: &str) -> Buffer {
        Buffer::from_bytes(s.as_bytes()).unwrap()
    }

    fn pos(line: u32, column: u32) -> Position {
        Position { line, column }
    }

    fn range(sl: u32, sc: u32, el: u32, ec: u32) -> Range {
        Range { start: pos(sl, sc), end: pos(el, ec) }
    }

    #[test]
    fn literal_is_case_insensitive_by_default() {
        let b = buf("foo Foo FOO bar");
        let q = TextQuery { pattern: "foo".into(), is_regex: false, match_case: false, whole_word: false };
        let m = q.compile(USUAL_SEPARATORS).unwrap();
        assert_eq!(find_in_buffer(&b, &m, None, MATCHES_LIMIT), vec![range(0, 0, 0, 3), range(0, 4, 0, 7), range(0, 8, 0, 11)]);

        let q_case = TextQuery { match_case: true, ..q };
        let m_case = q_case.compile(USUAL_SEPARATORS).unwrap();
        assert_eq!(find_in_buffer(&b, &m_case, None, MATCHES_LIMIT), vec![range(0, 0, 0, 3)]);
    }

    #[test]
    fn whole_word_uses_word_separators() {
        let b = buf("foo.bar (foo) foobar _foo foo_");
        let q = TextQuery { pattern: "foo".into(), is_regex: false, match_case: false, whole_word: true };
        let m = q.compile(USUAL_SEPARATORS).unwrap();
        assert_eq!(find_in_buffer(&b, &m, None, MATCHES_LIMIT), vec![range(0, 0, 0, 3), range(0, 9, 0, 12)]);
    }

    #[test]
    fn matches_report_utf16_columns() {
        let line = "Tiếng 😀 foo";
        let q = TextQuery { pattern: "foo".into(), is_regex: false, match_case: false, whole_word: false };
        let m = q.compile(USUAL_SEPARATORS).unwrap();
        assert_eq!(find_in_line(line, &m), vec![9..12]);
        assert_eq!(find_in_buffer(&buf(line), &m, None, MATCHES_LIMIT), vec![range(0, 9, 0, 12)]);
    }

    #[test]
    fn multiline_regex_crosses_lines() {
        let b = buf("a\nb");
        let q_nl = TextQuery { pattern: r"a\nb".into(), is_regex: true, match_case: false, whole_word: false };
        let m_nl = q_nl.compile(USUAL_SEPARATORS).unwrap();
        assert_eq!(find_in_buffer(&b, &m_nl, None, MATCHES_LIMIT), vec![range(0, 0, 1, 1)]);

        let q_ws = TextQuery { pattern: r"a\sb".into(), is_regex: true, match_case: false, whole_word: false };
        let m_ws = q_ws.compile(USUAL_SEPARATORS).unwrap();
        assert_eq!(find_in_buffer(&b, &m_ws, None, MATCHES_LIMIT), vec![]);
    }

    #[test]
    fn limit_stops_at_matches_limit() {
        let text = "a\n".repeat(20_000);
        let b = buf(&text);
        let q = TextQuery { pattern: "a".into(), is_regex: false, match_case: false, whole_word: false };
        let m = q.compile(USUAL_SEPARATORS).unwrap();
        assert_eq!(find_in_buffer(&b, &m, None, MATCHES_LIMIT).len(), MATCHES_LIMIT);
    }

    #[test]
    fn scope_limits_matches() {
        let b = buf("foo bar foo\nfoo baz foo\nfoo");
        let q = TextQuery { pattern: "foo".into(), is_regex: false, match_case: false, whole_word: false };
        let m = q.compile(USUAL_SEPARATORS).unwrap();
        let scope = [range(0, 4, 1, 8)];
        assert_eq!(find_in_buffer(&b, &m, Some(&scope), MATCHES_LIMIT), vec![range(0, 8, 0, 11), range(1, 0, 1, 3)]);
    }
}
