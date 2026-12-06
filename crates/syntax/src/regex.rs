use onig::{Regex, RegexOptions, Region, SearchOptions, Syntax};

// Oniguruma 6.9 search option bitflags not exposed as named constants on `onig::SearchOptions`.
const ONIG_OPTION_NOT_BEGIN_STRING: u32 = 1 << 22; // disables `\A`
const ONIG_OPTION_NOT_BEGIN_POSITION: u32 = 1 << 24; // disables `\G`

#[derive(Clone, Debug)]
pub(crate) struct MatchResult {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) captures: Vec<Option<(usize, usize)>>,
}

pub(crate) struct CompiledRegex {
    regex: Option<Regex>,
    pub(crate) has_g_anchor: bool,
}

impl CompiledRegex {
    pub(crate) fn compile(pattern: &str, on_error: impl FnOnce(&str)) -> Self {
        let has_g_anchor = contains_g_anchor(pattern);
        match Regex::with_options(pattern, RegexOptions::REGEX_OPTION_CAPTURE_GROUP, Syntax::default()) {
            Ok(re) => Self {
                regex: Some(re),
                has_g_anchor,
            },
            Err(err) => {
                on_error(err.description());
                Self {
                    regex: None,
                    has_g_anchor: false,
                }
            }
        }
    }

    pub(crate) fn search(
        &self,
        text: &str,
        from: usize,
        allow_a: bool,
        allow_g: bool,
        region: &mut Region,
    ) -> Option<MatchResult> {
        let re = self.regex.as_ref()?;
        let mut bits = 0u32;
        if !allow_a {
            bits |= ONIG_OPTION_NOT_BEGIN_STRING;
        }
        if !allow_g {
            bits |= ONIG_OPTION_NOT_BEGIN_POSITION;
        }
        let opts = SearchOptions::from_bits_retain(bits);
        re.search_with_options(text, from, text.len(), opts, Some(region))?;
        let (start, end) = region.pos(0)?;
        let count = region.len();
        let mut captures = Vec::with_capacity(count);
        for i in 0..count {
            captures.push(region.pos(i));
        }
        Some(MatchResult {
            start,
            end,
            captures,
        })
    }
}

/// Checks if a pattern contains an unescaped `\G` outside character classes.
fn contains_g_anchor(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    let mut i = 0;
    let mut in_class = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                if i + 1 < bytes.len() {
                    if !in_class && bytes[i + 1] == b'G' {
                        return true;
                    }
                    i += 2;
                    continue;
                }
                i += 1;
            }
            b'[' if !in_class => {
                in_class = true;
                i += 1;
                if i < bytes.len() && bytes[i] == b'^' {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b']' {
                    i += 1;
                }
            }
            b']' if in_class => {
                in_class = false;
                i += 1;
            }
            _ => i += 1,
        }
    }
    false
}

/// Returns true if `pattern` contains an unescaped `\1`..`\9` backreference.
pub(crate) fn has_backrefs(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next.is_ascii_digit() && next != b'0' {
                return true;
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    false
}

/// Substitutes unescaped `\1`..`\9` in an `end` regex with regex-escaped capture text
/// from the matching `begin` regex.
pub(crate) fn resolve_backrefs(
    pattern: &str,
    line: &str,
    captures: &[Option<(usize, usize)>],
) -> String {
    let bytes = pattern.as_bytes();
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next.is_ascii_digit() && next != b'0' {
                let idx = (next - b'0') as usize;
                if let Some(Some((s, e))) = captures.get(idx)
                    && let Some(slice) = line.get(*s..*e)
                {
                    escape_regex_into(slice, &mut out);
                }
                i += 2;
                continue;
            }
            // Keep other escape sequences (including `\\`) intact.
            let ch_len = pattern[i + 1..]
                .chars()
                .next()
                .map_or(0, char::len_utf8);
            out.push_str(&pattern[i..i + 1 + ch_len]);
            i += 1 + ch_len;
        } else {
            let ch = pattern[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn escape_regex_into(s: &str, out: &mut String) {
    for ch in s.chars() {
        if matches!(
            ch,
            '\\' | '.' | '+' | '*' | '?' | '^' | '$' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '-' | '#'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
}

/// Substitutes `$n`, `${n:/downcase}`, and `${n:/upcase}` in a TextMate scope `name` or `contentName`.
pub(crate) fn substitute_scope_name(
    template: &str,
    line: &str,
    captures: &[Option<(usize, usize)>],
) -> String {
    if !template.contains('$') {
        return template.to_owned();
    }
    let bytes = template.as_bytes();
    let mut out = String::with_capacity(template.len() + 8);
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            if i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
                if let Ok(idx) = template[start..end].parse::<usize>() {
                    push_capture_scope(line, captures, idx, None, &mut out);
                    i = end;
                    continue;
                }
            } else if i + 2 < bytes.len()
                && bytes[i + 1] == b'{'
                && let Some(close_rel) = template[i + 2..].find('}')
                && let Some((idx, transform)) =
                    parse_braced_capture(&template[i + 2..i + 2 + close_rel])
            {
                push_capture_scope(line, captures, idx, transform, &mut out);
                i = i + 2 + close_rel + 1;
                continue;
            }
        }
        let ch = template[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[derive(Clone, Copy)]
enum ScopeTransform {
    Downcase,
    Upcase,
}

fn parse_braced_capture(inner: &str) -> Option<(usize, Option<ScopeTransform>)> {
    if let Some((num, rest)) = inner.split_once(":/") {
        let idx = num.parse::<usize>().ok()?;
        let transform = match rest {
            "downcase" => Some(ScopeTransform::Downcase),
            "upcase" => Some(ScopeTransform::Upcase),
            _ => None,
        };
        Some((idx, transform))
    } else {
        let idx = inner.parse::<usize>().ok()?;
        Some((idx, None))
    }
}

fn push_capture_scope(
    line: &str,
    captures: &[Option<(usize, usize)>],
    idx: usize,
    transform: Option<ScopeTransform>,
    out: &mut String,
) {
    let Some(Some((s, e))) = captures.get(idx) else {
        return;
    };
    let Some(raw) = line.get(*s..*e) else {
        return;
    };
    let trimmed = raw.trim_start_matches('.');
    match transform {
        Some(ScopeTransform::Downcase) => out.push_str(&trimmed.to_lowercase()),
        Some(ScopeTransform::Upcase) => out.push_str(&trimmed.to_uppercase()),
        None => out.push_str(trimmed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchor_flags_control_a_and_g() {
        let re_a = CompiledRegex::compile(r"\Afoo", |e| panic!("{e}"));
        let mut reg = Region::new();
        assert!(re_a.search("foo\n", 0, true, false, &mut reg).is_some());
        assert!(re_a.search("foo\n", 0, false, false, &mut reg).is_none());

        let re_g = CompiledRegex::compile(r"\Gbar", |e| panic!("{e}"));
        assert!(re_g.has_g_anchor);
        assert!(re_g.search("xxbar\n", 2, false, true, &mut reg).is_some());
        assert!(re_g.search("xxbar\n", 2, false, false, &mut reg).is_none());
        // With allow_g=true at pos 0, \G matches only at 0, not at 2.
        assert!(re_g.search("xxbar\n", 0, false, true, &mut reg).is_none());
    }

    #[test]
    fn backrefs_escape_regex_metacharacters() {
        let line = "r##\"hello\"##";
        let caps = vec![Some((0, 4)), Some((1, 3))];
        assert_eq!(resolve_backrefs(r#""\1"#, line, &caps), r#""\#\#"#);
        assert_eq!(resolve_backrefs(r#"\\1"#, line, &caps), r#"\\1"#);
    }

    #[test]
    fn scope_name_substitutes_digits_and_transforms() {
        let line = "  PUBLIC .Foo";
        let caps = vec![Some((0, line.len())), Some((2, 8)), Some((9, 13))];
        assert_eq!(
            substitute_scope_name("storage.${1:/downcase}.$2.$reference", line, &caps),
            "storage.public.Foo.$reference"
        );
    }
}
