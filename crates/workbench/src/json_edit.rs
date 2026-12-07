use jsonc_parser::ast::{Array, Object, Value as AstValue};
use jsonc_parser::common::Ranged;
use jsonc_parser::{CollectOptions, ParseOptions, parse_to_ast};
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seg<'a> {
    Key(&'a str),
    Index(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsonFormat {
    pub tab_size: u32,
    pub insert_spaces: bool,
    pub eol: &'static str,
}

struct Edit {
    offset: usize,
    length: usize,
    content: String,
}

const JSONC_OPTIONS: ParseOptions = ParseOptions {
    allow_comments: true,
    allow_trailing_commas: true,
    allow_loose_object_property_names: false,
    allow_missing_commas: false,
    allow_single_quoted_strings: false,
    allow_hexadecimal_numbers: false,
    allow_unary_plus_numbers: false,
    allow_bare_decimal_point_numbers: false,
    allow_non_finite_numbers: false,
    allow_extended_string_escapes: false,
};

pub fn detect_format(text: &str) -> JsonFormat {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    for line in text.lines() {
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() || trimmed.len() == line.len() {
            continue;
        }
        let leading = &line[..line.len() - trimmed.len()];
        if leading.starts_with('\t') {
            return JsonFormat {
                tab_size: 4,
                insert_spaces: false,
                eol,
            };
        }
        let spaces = leading.bytes().take_while(|&b| b == b' ').count();
        if spaces > 0 {
            return JsonFormat {
                tab_size: spaces as u32,
                insert_spaces: true,
                eol,
            };
        }
    }
    JsonFormat {
        tab_size: 4,
        insert_spaces: true,
        eol,
    }
}

pub fn set_property(
    text: &str,
    path: &[Seg<'_>],
    value: Option<&Value>,
    fmt: JsonFormat,
) -> Result<String, String> {
    let parsed =
        parse_to_ast(text, &CollectOptions::default(), &JSONC_OPTIONS).map_err(|e| e.to_string())?;

    let edit = match parsed.value {
        None => match value {
            None => return Ok(text.to_string()),
            Some(val) => {
                let wrapped = wrap_in_path(path, val.clone())?;
                Some(Edit {
                    offset: 0,
                    length: 0,
                    content: compact_json(&wrapped),
                })
            }
        },
        Some(ref root) if path.is_empty() => {
            let range = root.range();
            Some(Edit {
                offset: range.start,
                length: range.end - range.start,
                content: value.map(compact_json).unwrap_or_default(),
            })
        }
        Some(ref root) => compute_edit(text, root, path, value)?,
    };

    let Some(edit) = edit else {
        return Ok(text.to_string());
    };

    Ok(with_formatting(text, &edit, fmt))
}

fn compute_edit(
    text: &str,
    node: &AstValue<'_>,
    path: &[Seg<'_>],
    value: Option<&Value>,
) -> Result<Option<Edit>, String> {
    match (node, path[0]) {
        (AstValue::Object(obj), Seg::Key(key)) => edit_object(text, obj, key, &path[1..], value),
        (AstValue::Array(arr), Seg::Index(idx)) => edit_array(text, arr, idx, &path[1..], value),
        (_, Seg::Key(_)) => Err("expected object".to_string()),
        (_, Seg::Index(_)) => Err("expected array".to_string()),
    }
}

fn edit_object(
    text: &str,
    obj: &Object<'_>,
    key: &str,
    rest: &[Seg<'_>],
    value: Option<&Value>,
) -> Result<Option<Edit>, String> {
    let existing = obj.properties.iter().position(|p| p.name.as_str() == key);

    if !rest.is_empty() {
        return match existing {
            Some(idx) => compute_edit(text, &obj.properties[idx].value, rest, value),
            None => match value {
                None => Ok(None),
                Some(val) => {
                    let wrapped = wrap_in_path(rest, val.clone())?;
                    Ok(Some(insert_object_prop(obj, key, &wrapped)))
                }
            },
        };
    }

    match (existing, value) {
        (Some(idx), Some(val)) => {
            let range = obj.properties[idx].value.range();
            Ok(Some(Edit {
                offset: range.start,
                length: range.end - range.start,
                content: compact_json(val),
            }))
        }
        (Some(idx), None) => {
            let len = obj.properties.len();
            let (start, end) = if idx > 0 {
                (obj.properties[idx - 1].range.end, obj.properties[idx].range.end)
            } else if len > 1 {
                (obj.range.start + 1, obj.properties[1].range.start)
            } else {
                let end = skip_following_comma(text, obj.properties[0].range.end);
                (obj.range.start + 1, end)
            };
            Ok(Some(Edit {
                offset: start,
                length: end - start,
                content: String::new(),
            }))
        }
        (None, Some(val)) => Ok(Some(insert_object_prop(obj, key, val))),
        (None, None) => Ok(None),
    }
}

fn insert_object_prop(obj: &Object<'_>, key: &str, val: &Value) -> Edit {
    let prop = format!("{}: {}", compact_str(key), compact_json(val));
    if let Some(last) = obj.properties.last() {
        Edit {
            offset: last.range.end,
            length: 0,
            content: format!(",{prop}"),
        }
    } else {
        Edit {
            offset: obj.range.start + 1,
            length: 0,
            content: prop,
        }
    }
}

fn edit_array(
    text: &str,
    arr: &Array<'_>,
    idx: i64,
    rest: &[Seg<'_>],
    value: Option<&Value>,
) -> Result<Option<Edit>, String> {
    if idx < -1 {
        return Err(format!("invalid array index {idx}"));
    }

    let len = arr.elements.len();
    let is_append = idx == -1 || (idx as usize) >= len;

    if !rest.is_empty() {
        if is_append {
            return match value {
                None => Ok(None),
                Some(val) => {
                    let wrapped = wrap_in_path(rest, val.clone())?;
                    Ok(Some(append_array_elem(arr, &wrapped)))
                }
            };
        }
        return compute_edit(text, &arr.elements[idx as usize], rest, value);
    }

    match (is_append, value) {
        // Code-OSS inserts at an existing index; it never replaces the element there.
        (false, Some(val)) if idx == 0 => Ok(Some(Edit {
            offset: arr.range.start + 1,
            length: 0,
            content: format!("{},", compact_json(val)),
        })),
        (false, Some(val)) => Ok(Some(Edit {
            offset: arr.elements[idx as usize - 1].range().end,
            length: 0,
            content: format!(",{}", compact_json(val)),
        })),
        (false, None) => {
            let i = idx as usize;
            let (start, end) = if len == 1 {
                (arr.range.start + 1, arr.range.end - 1)
            } else if i + 1 == len {
                (arr.elements[i - 1].range().end, arr.range.end - 1)
            } else {
                (arr.elements[i].range().start, arr.elements[i + 1].range().start)
            };
            Ok(Some(Edit {
                offset: start,
                length: end - start,
                content: String::new(),
            }))
        }
        (true, Some(val)) => Ok(Some(append_array_elem(arr, val))),
        (true, None) => Ok(None),
    }
}

fn append_array_elem(arr: &Array<'_>, val: &Value) -> Edit {
    let content = compact_json(val);
    if let Some(last) = arr.elements.last() {
        Edit {
            offset: last.range().end,
            length: 0,
            content: format!(",{content}"),
        }
    } else {
        Edit {
            offset: arr.range.start + 1,
            length: 0,
            content,
        }
    }
}

fn wrap_in_path(path: &[Seg<'_>], val: Value) -> Result<Value, String> {
    let mut acc = val;
    for &seg in path.iter().rev() {
        acc = match seg {
            Seg::Key(k) => {
                let mut map = Map::new();
                map.insert(k.to_string(), acc);
                Value::Object(map)
            }
            Seg::Index(i) if i >= -1 => Value::Array(vec![acc]),
            Seg::Index(i) => return Err(format!("invalid array index {i}")),
        };
    }
    Ok(acc)
}

fn compact_json(val: &Value) -> String {
    serde_json::to_string(val).expect("serde_json::Value serialization cannot fail")
}

fn compact_str(s: &str) -> String {
    serde_json::to_string(s).expect("string serialization cannot fail")
}

fn apply_edits(text: &str, edits: &[Edit]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for edit in edits {
        out.push_str(&text[cursor..edit.offset]);
        out.push_str(&edit.content);
        cursor = edit.offset + edit.length;
    }
    out.push_str(&text[cursor..]);
    out
}

fn with_formatting(text: &str, edit: &Edit, fmt: JsonFormat) -> String {
    let spliced = apply_edits(text, std::slice::from_ref(edit));
    let mut range_start = edit.offset;
    let mut range_end = edit.offset + edit.content.len();

    if edit.length == 0 || edit.content.is_empty() {
        range_start = line_start(&spliced, range_start);
        range_end = line_end(&spliced, range_end);
    }

    let format_edits = format_range(&spliced, range_start, range_end, fmt);
    if format_edits.is_empty() {
        spliced
    } else {
        apply_edits(&spliced, &format_edits)
    }
}

fn format_range(text: &str, range_start: usize, range_end: usize, fmt: JsonFormat) -> Vec<Edit> {
    let format_start = line_start(text, range_start);
    let format_end = line_end(text, range_end);
    let format_text = &text[format_start..format_end];

    let initial = initial_indent_level(format_text, fmt.tab_size);
    let unit = if fmt.insert_spaces {
        " ".repeat(fmt.tab_size as usize)
    } else {
        "\t".to_string()
    };
    let eol = detect_first_eol(text, fmt.eol);

    let mut scanner = Scanner::new(format_text, format_start);
    let Ok(mut first) = scanner.next_token() else {
        return Vec::new();
    };
    if first.kind == TokenKind::Eof {
        return Vec::new();
    }

    let mut edits = Vec::new();
    let mut push_edit = |start: usize, end: usize, replacement: &str| {
        if overlaps(start, end, range_start, range_end) && &text[start..end] != replacement {
            edits.push(Edit {
                offset: start,
                length: end - start,
                content: replacement.to_string(),
            });
        }
    };

    push_edit(format_start, first.start, &unit.repeat(initial));

    let Ok(mut second) = scanner.next_token() else {
        return Vec::new();
    };

    let mut level: isize = 0;

    while second.kind != TokenKind::Eof {
        let mut replace_content = String::new();

        if matches!(first.kind, TokenKind::OpenBrace | TokenKind::OpenBracket)
            && !is_matching_close(first.kind, second.kind)
        {
            level += 1;
            replace_content = newline_indent(initial, level, &unit, eol);
        }

        let mut had_inline_comment = false;
        while matches!(second.kind, TokenKind::LineComment | TokenKind::BlockComment)
            && !second.saw_line_break
        {
            push_edit(first.end, second.start, " ");
            first = second;
            replace_content = if first.kind == TokenKind::LineComment {
                newline_indent(initial, level, &unit, eol)
            } else {
                String::new()
            };
            let Ok(next) = scanner.next_token() else {
                return Vec::new();
            };
            second = next;
            had_inline_comment = true;
            if second.kind == TokenKind::Eof {
                break;
            }
        }
        if second.kind == TokenKind::Eof {
            break;
        }

        if matches!(second.kind, TokenKind::CloseBrace | TokenKind::CloseBracket) {
            if is_matching_close(first.kind, second.kind) {
                replace_content.clear();
            } else {
                level -= 1;
                replace_content = newline_indent(initial, level, &unit, eol);
            }
        } else if !had_inline_comment {
            match first.kind {
                TokenKind::OpenBrace | TokenKind::OpenBracket => {}
                TokenKind::Comma | TokenKind::LineComment => {
                    replace_content = newline_indent(initial, level, &unit, eol);
                }
                TokenKind::BlockComment => {
                    replace_content = if second.saw_line_break {
                        newline_indent(initial, level, &unit, eol)
                    } else {
                        " ".to_string()
                    };
                }
                TokenKind::Colon => {
                    replace_content = " ".to_string();
                }
                TokenKind::StringLit if second.kind == TokenKind::Colon => {
                    replace_content.clear();
                }
                TokenKind::StringLit
                | TokenKind::NumberLit
                | TokenKind::Literal
                | TokenKind::CloseBrace
                | TokenKind::CloseBracket => {
                    if matches!(second.kind, TokenKind::LineComment | TokenKind::BlockComment) {
                        replace_content = " ".to_string();
                    } else if second.kind != TokenKind::Comma {
                        return Vec::new();
                    }
                }
                TokenKind::Eof => {}
            }
        }

        if second.saw_line_break
            && matches!(second.kind, TokenKind::LineComment | TokenKind::BlockComment)
        {
            replace_content = newline_indent(initial, level, &unit, eol);
        }

        push_edit(first.end, second.start, &replace_content);
        first = second;
        let Ok(next) = scanner.next_token() else {
            return Vec::new();
        };
        second = next;
    }

    edits
}

fn overlaps(gap_start: usize, gap_end: usize, range_start: usize, range_end: usize) -> bool {
    if gap_start == gap_end {
        gap_start > range_start && gap_start < range_end
    } else {
        gap_start < range_end && gap_end > range_start
    }
}

fn is_matching_close(open: TokenKind, close: TokenKind) -> bool {
    matches!(
        (open, close),
        (TokenKind::OpenBrace, TokenKind::CloseBrace)
            | (TokenKind::OpenBracket, TokenKind::CloseBracket)
    )
}

fn newline_indent(initial: usize, level: isize, unit: &str, eol: &str) -> String {
    let count = (initial as isize + level).max(0) as usize;
    let mut out = String::with_capacity(eol.len() + unit.len() * count);
    out.push_str(eol);
    for _ in 0..count {
        out.push_str(unit);
    }
    out
}

fn initial_indent_level(format_text: &str, tab_size: u32) -> usize {
    let tab = tab_size.max(1) as usize;
    let mut cols = 0;
    for b in format_text.bytes() {
        match b {
            b' ' => cols += 1,
            b'\t' => cols += tab,
            _ => break,
        }
    }
    cols / tab
}

fn detect_first_eol(text: &str, default_eol: &'static str) -> &'static str {
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\r' {
            return if bytes.get(i + 1) == Some(&b'\n') {
                "\r\n"
            } else {
                "\r"
            };
        }
        if b == b'\n' {
            return "\n";
        }
    }
    default_eol
}

fn line_start(text: &str, pos: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = pos.min(bytes.len());
    while i > 0 && !matches!(bytes[i - 1], b'\n' | b'\r') {
        i -= 1;
    }
    i
}

fn line_end(text: &str, pos: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = pos.min(bytes.len());
    while i < bytes.len() && !matches!(bytes[i], b'\n' | b'\r') {
        i += 1;
    }
    i
}

fn skip_following_comma(text: &str, pos: usize) -> usize {
    let mut scanner = Scanner::new(&text[pos..], pos);
    match scanner.next_token() {
        Ok(tok) if tok.kind == TokenKind::Comma => tok.end,
        _ => pos,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenKind {
    OpenBrace,
    CloseBrace,
    OpenBracket,
    CloseBracket,
    Colon,
    Comma,
    StringLit,
    NumberLit,
    Literal,
    LineComment,
    BlockComment,
    Eof,
}

#[derive(Clone, Copy, Debug)]
struct Token {
    kind: TokenKind,
    start: usize,
    end: usize,
    saw_line_break: bool,
}

struct Scanner<'a> {
    bytes: &'a [u8],
    pos: usize,
    base: usize,
}

impl<'a> Scanner<'a> {
    fn new(src: &'a str, base: usize) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
            base,
        }
    }

    fn next_token(&mut self) -> Result<Token, ()> {
        let mut saw_line_break = false;
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b' ' | b'\t' => self.pos += 1,
                b'\r' | b'\n' => {
                    saw_line_break = true;
                    self.pos += 1;
                }
                _ => break,
            }
        }

        let start = self.pos;
        if start >= self.bytes.len() {
            return Ok(Token {
                kind: TokenKind::Eof,
                start: self.base + start,
                end: self.base + start,
                saw_line_break,
            });
        }

        let kind = match self.bytes[start] {
            b'{' => {
                self.pos += 1;
                TokenKind::OpenBrace
            }
            b'}' => {
                self.pos += 1;
                TokenKind::CloseBrace
            }
            b'[' => {
                self.pos += 1;
                TokenKind::OpenBracket
            }
            b']' => {
                self.pos += 1;
                TokenKind::CloseBracket
            }
            b':' => {
                self.pos += 1;
                TokenKind::Colon
            }
            b',' => {
                self.pos += 1;
                TokenKind::Comma
            }
            b'"' => {
                self.scan_string()?;
                TokenKind::StringLit
            }
            b'/' => self.scan_comment()?,
            b'-' | b'0'..=b'9' => {
                self.scan_number()?;
                TokenKind::NumberLit
            }
            b't' => {
                self.expect_keyword(b"true")?;
                TokenKind::Literal
            }
            b'f' => {
                self.expect_keyword(b"false")?;
                TokenKind::Literal
            }
            b'n' => {
                self.expect_keyword(b"null")?;
                TokenKind::Literal
            }
            _ => return Err(()),
        };

        Ok(Token {
            kind,
            start: self.base + start,
            end: self.base + self.pos,
            saw_line_break,
        })
    }

    fn scan_string(&mut self) -> Result<(), ()> {
        self.pos += 1; // opening quote
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b'"' => {
                    self.pos += 1;
                    return Ok(());
                }
                b'\\' => {
                    self.pos += 2;
                    if self.pos > self.bytes.len() {
                        return Err(());
                    }
                }
                b'\r' | b'\n' => return Err(()),
                _ => self.pos += 1,
            }
        }
        Err(())
    }

    fn scan_comment(&mut self) -> Result<TokenKind, ()> {
        if self.pos + 1 >= self.bytes.len() {
            return Err(());
        }
        match self.bytes[self.pos + 1] {
            b'/' => {
                self.pos += 2;
                while self.pos < self.bytes.len()
                    && !matches!(self.bytes[self.pos], b'\r' | b'\n')
                {
                    self.pos += 1;
                }
                Ok(TokenKind::LineComment)
            }
            b'*' => {
                self.pos += 2;
                while self.pos + 1 < self.bytes.len() {
                    if self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/' {
                        self.pos += 2;
                        return Ok(TokenKind::BlockComment);
                    }
                    self.pos += 1;
                }
                Err(())
            }
            _ => Err(()),
        }
    }

    fn scan_number(&mut self) -> Result<(), ()> {
        if self.bytes[self.pos] == b'-' {
            self.pos += 1;
        }
        let digits_start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos == digits_start {
            return Err(());
        }
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'.' {
            self.pos += 1;
            let frac_start = self.pos;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return Err(());
            }
        }
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'e' | b'E') {
            self.pos += 1;
            if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'+' | b'-') {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            if self.pos == exp_start {
                return Err(());
            }
        }
        Ok(())
    }

    fn expect_keyword(&mut self, kw: &[u8]) -> Result<(), ()> {
        if self.bytes[self.pos..].starts_with(kw) {
            let end = self.pos + kw.len();
            if self
                .bytes
                .get(end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                return Err(());
            }
            self.pos = end;
            Ok(())
        } else {
            Err(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detect_format_reads_indentation() {
        assert_eq!(
            detect_format("{\n\t\"a\": 1\n}"),
            JsonFormat {
                tab_size: 4,
                insert_spaces: false,
                eol: "\n",
            }
        );
        assert_eq!(
            detect_format("{\n  \"a\": 1\n}"),
            JsonFormat {
                tab_size: 2,
                insert_spaces: true,
                eol: "\n",
            }
        );
        assert_eq!(
            detect_format("{\n}"),
            JsonFormat {
                tab_size: 4,
                insert_spaces: true,
                eol: "\n",
            }
        );
        assert_eq!(
            detect_format("{\r\n}"),
            JsonFormat {
                tab_size: 4,
                insert_spaces: true,
                eol: "\r\n",
            }
        );
    }

    #[test]
    fn invalid_json_is_an_error() {
        let fmt = JsonFormat {
            tab_size: 4,
            insert_spaces: true,
            eol: "\n",
        };
        let res = set_property(r#"{ "a": 1 "b": 2 }"#, &[Seg::Key("a")], Some(&json!(2)), fmt);
        assert!(res.is_err());
    }

    #[test]
    fn array_root_for_key_is_an_error() {
        let fmt = JsonFormat {
            tab_size: 4,
            insert_spaces: true,
            eol: "\n",
        };
        let res = set_property("[]", &[Seg::Key("a")], Some(&json!(1)), fmt);
        assert!(res.is_err());
    }
}
