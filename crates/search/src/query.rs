use regex::{Captures, Regex, RegexBuilder};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextQuery {
    pub pattern: String,
    pub is_regex: bool,
    pub match_case: bool,
    pub whole_word: bool,
}

pub struct Matcher {
    regex: Option<Regex>,
    multiline: bool,
    whole_word: bool,
    word_separators: String,
}

impl TextQuery {
    pub fn compile(&self, word_separators: &str) -> Result<Matcher, String> {
        if self.pattern.is_empty() {
            return Ok(Matcher { regex: None, multiline: false, whole_word: self.whole_word, word_separators: word_separators.to_string() });
        }
        let (source, multiline) = if self.is_regex {
            (self.pattern.clone(), is_multiline_regex_source(&self.pattern))
        } else {
            (regex::escape(&self.pattern), self.pattern.contains('\n'))
        };
        let regex = RegexBuilder::new(&source)
            .case_insensitive(!self.match_case)
            .multi_line(true)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Matcher { regex: Some(regex), multiline, whole_word: self.whole_word, word_separators: word_separators.to_string() })
    }
}

impl Matcher {
    pub(crate) fn regex(&self) -> Option<&Regex> {
        self.regex.as_ref()
    }

    pub(crate) fn is_multiline(&self) -> bool {
        self.multiline
    }

    pub(crate) fn captures<'t>(&self, text: &'t str) -> Option<Captures<'t>> {
        self.regex.as_ref()?.captures(text)
    }

    pub(crate) fn is_valid_match(&self, text: &str, start: usize, end: usize) -> bool {
        if !self.whole_word {
            return true;
        }
        let is_sep = |c: char| matches!(c, ' ' | '\t' | '\r' | '\n') || self.word_separators.contains(c);
        let left = start == 0
            || text[..start].chars().next_back().is_some_and(is_sep)
            || (start < end && text[start..end].chars().next().is_some_and(is_sep));
        let right = end == text.len()
            || text[end..].chars().next().is_some_and(is_sep)
            || (start < end && text[start..end].chars().next_back().is_some_and(is_sep));
        left && right
    }
}

fn is_multiline_regex_source(s: &str) -> bool {
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\n' {
            return true;
        }
        if c == '\\' {
            match chars.next() {
                Some('n' | 'r' | 'W') => return true,
                Some(_) => {}
                None => break,
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_regex_is_an_error_not_a_panic() {
        for pat in ["(", "(?<=a)b"] {
            let q = TextQuery { pattern: pat.into(), is_regex: true, match_case: false, whole_word: false };
            assert!(q.compile("").is_err(), "expected Err for {pat:?}");
        }
    }
}
