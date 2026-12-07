use crate::query::Matcher;
use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaseOp {
    UpperFirst,
    UpperAll,
    LowerFirst,
    LowerAll,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Static(String),
    Match { index: usize, case_ops: Vec<CaseOp> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplacePattern {
    pieces: Vec<Piece>,
}

impl ReplacePattern {
    pub fn parse(s: &str, is_regex: bool) -> ReplacePattern {
        if !is_regex {
            return ReplacePattern { pieces: vec![Piece::Static(s.to_string())] };
        }
        let bytes = s.as_bytes();
        let mut pieces = Vec::new();
        let mut static_buf = String::new();
        let mut case_ops = Vec::new();
        let mut i = 0;

        let flush_static = |buf: &mut String, pieces: &mut Vec<Piece>| {
            if !buf.is_empty() {
                pieces.push(Piece::Static(std::mem::take(buf)));
            }
        };

        while i < bytes.len() {
            match bytes[i] {
                b'\\' => {
                    if i + 1 >= bytes.len() {
                        static_buf.push('\\');
                        i += 1;
                    } else {
                        match bytes[i + 1] {
                            b'\\' => {
                                static_buf.push('\\');
                                i += 2;
                            }
                            b'n' => {
                                static_buf.push('\n');
                                i += 2;
                            }
                            b't' => {
                                static_buf.push('\t');
                                i += 2;
                            }
                            b'u' => {
                                case_ops.push(CaseOp::UpperFirst);
                                i += 2;
                            }
                            b'U' => {
                                case_ops.push(CaseOp::UpperAll);
                                i += 2;
                            }
                            b'l' => {
                                case_ops.push(CaseOp::LowerFirst);
                                i += 2;
                            }
                            b'L' => {
                                case_ops.push(CaseOp::LowerAll);
                                i += 2;
                            }
                            _ => {
                                static_buf.push('\\');
                                if let Some(c) = s[i + 1..].chars().next() {
                                    static_buf.push(c);
                                    i += 1 + c.len_utf8();
                                } else {
                                    i += 1;
                                }
                            }
                        }
                    }
                }
                b'$' => {
                    if i + 1 >= bytes.len() {
                        static_buf.push('$');
                        i += 1;
                    } else {
                        match bytes[i + 1] {
                            b'$' => {
                                static_buf.push('$');
                                i += 2;
                            }
                            b'&' | b'0' => {
                                flush_static(&mut static_buf, &mut pieces);
                                pieces.push(Piece::Match { index: 0, case_ops: std::mem::take(&mut case_ops) });
                                i += 2;
                            }
                            b'1'..=b'9' => {
                                let mut idx = (bytes[i + 1] - b'0') as usize;
                                i += 2;
                                if i < bytes.len() && bytes[i].is_ascii_digit() {
                                    idx = idx * 10 + (bytes[i] - b'0') as usize;
                                    i += 1;
                                }
                                flush_static(&mut static_buf, &mut pieces);
                                pieces.push(Piece::Match { index: idx, case_ops: std::mem::take(&mut case_ops) });
                            }
                            _ => {
                                static_buf.push('$');
                                i += 1;
                            }
                        }
                    }
                }
                _ => {
                    let c = s[i..].chars().next().unwrap();
                    static_buf.push(c);
                    i += c.len_utf8();
                }
            }
        }
        flush_static(&mut static_buf, &mut pieces);
        ReplacePattern { pieces }
    }

    pub fn expand(&self, m: &Matcher, matched: &str) -> String {
        let has_match = self.pieces.iter().any(|p| matches!(p, Piece::Match { .. }));
        let caps = if has_match { m.captures(matched) } else { None };
        let group_count = caps.as_ref().map_or(0, |c| c.len());
        let mut out = String::new();

        for piece in &self.pieces {
            match piece {
                Piece::Static(s) => out.push_str(s),
                Piece::Match { index, case_ops } => match &caps {
                    Some(caps) if *index < group_count => {
                        let val = caps.get(*index).map_or("", |g| g.as_str());
                        out.push_str(&apply_case_ops(val, case_ops));
                    }
                    Some(caps) if *index >= 10 && (*index / 10) < group_count => {
                        let val = caps.get(*index / 10).map_or("", |g| g.as_str());
                        out.push_str(&apply_case_ops(val, case_ops));
                        out.push(char::from(b'0' + (*index % 10) as u8));
                    }
                    None if *index == 0 => {
                        out.push_str(&apply_case_ops(matched, case_ops));
                    }
                    _ => {
                        let _ = write!(out, "${index}");
                    }
                },
            }
        }
        out
    }
}

fn apply_case_ops(s: &str, ops: &[CaseOp]) -> String {
    if ops.is_empty() || s.is_empty() {
        return s.to_string();
    }
    let mut cur = s.to_string();
    for &op in ops.iter().rev() {
        match op {
            CaseOp::UpperAll => cur = cur.to_uppercase(),
            CaseOp::LowerAll => cur = cur.to_lowercase(),
            CaseOp::UpperFirst => {
                if let Some(c) = cur.chars().next() {
                    let mut next: String = c.to_uppercase().collect();
                    next.push_str(&cur[c.len_utf8()..]);
                    cur = next;
                }
            }
            CaseOp::LowerFirst => {
                if let Some(c) = cur.chars().next() {
                    let mut next: String = c.to_lowercase().collect();
                    next.push_str(&cur[c.len_utf8()..]);
                    cur = next;
                }
            }
        }
    }
    cur
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::TextQuery;

    #[test]
    fn literal_replace_does_not_expand_escapes() {
        let m = TextQuery { pattern: "foo".into(), is_regex: false, match_case: false, whole_word: false }.compile("").unwrap();
        let rep = ReplacePattern::parse(r"$1 \n \u$& $$", false);
        assert_eq!(rep.expand(&m, "foo"), r"$1 \n \u$& $$");
    }
}
