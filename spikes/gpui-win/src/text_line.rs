//! Single-line text with IME marked text. Pure logic: UTF-16 ranges in, byte ranges inside.
use std::ops::Range;

pub fn byte_to_utf16(s: &str, byte: usize) -> usize {
    s.char_indices().take_while(|(i, _)| *i < byte).map(|(_, c)| c.len_utf16()).sum()
}

/// Clamps to `s.len()`; an index inside a surrogate pair maps to the start of that char.
pub fn utf16_to_byte(s: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        if units + c.len_utf16() > utf16 {
            return i;
        }
        units += c.len_utf16();
    }
    s.len()
}

pub struct TextLine {
    pub text: String,
    pub selection: Range<usize>,      // bytes
    pub marked: Option<Range<usize>>, // bytes
}

impl TextLine {
    /// Byte range a UTF-16 range refers to; `None` means the marked range, else the selection.
    fn target(&self, range16: Option<Range<usize>>) -> Range<usize> {
        match range16 {
            Some(r) => {
                let (a, b) = (utf16_to_byte(&self.text, r.start), utf16_to_byte(&self.text, r.end));
                a.min(b)..a.max(b)
            }
            None => self.marked.clone().unwrap_or_else(|| self.selection.clone()),
        }
    }

    /// `None` replaces the marked range, or the selection when nothing is marked. Clears the mark; caret goes after the insert.
    pub fn replace(&mut self, range16: Option<Range<usize>>, new: &str) {
        let r = self.target(range16);
        self.text.replace_range(r.clone(), new);
        let caret = r.start + new.len();
        self.selection = caret..caret;
        self.marked = None;
    }

    /// Like `replace`, but the inserted text becomes the marked range. `sel16` is relative to `new`.
    pub fn replace_and_mark(&mut self, range16: Option<Range<usize>>, new: &str, sel16: Option<Range<usize>>) {
        let r = self.target(range16);
        self.text.replace_range(r.clone(), new);
        self.marked = Some(r.start..r.start + new.len());
        self.selection = match sel16 {
            Some(s) => {
                let (a, b) = (utf16_to_byte(new, s.start), utf16_to_byte(new, s.end));
                r.start + a.min(b)..r.start + a.max(b)
            }
            None => r.start + new.len()..r.start + new.len(),
        };
    }

    pub fn unmark(&mut self) {
        self.marked = None;
    }

    /// Deletes the selection, or the char before the caret. No-op while composing (the IME owns that text).
    pub fn backspace(&mut self) {
        if self.marked.is_some() {
            return;
        }
        let r = if self.selection.is_empty() {
            let end = self.selection.start;
            let start = self.text[..end].char_indices().next_back().map_or(0, |(i, _)| i);
            start..end
        } else {
            self.selection.clone()
        };
        self.text.replace_range(r.clone(), "");
        self.selection = r.start..r.start;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = "Tiếng Việt 🦀";

    #[test]
    fn utf16_lengths() {
        assert_eq!(byte_to_utf16(S, S.len()), 13);
    }

    #[test]
    fn utf16_to_byte_multibyte() {
        assert_eq!(utf16_to_byte(S, 2), 2);
        assert_eq!(utf16_to_byte(S, 3), 5);
        assert_eq!(utf16_to_byte(S, 13), S.len());
        assert_eq!(utf16_to_byte(S, 99), S.len());
    }

    #[test]
    fn utf16_to_byte_inside_surrogate_clamps() {
        assert_eq!(utf16_to_byte(S, 12), S.len() - 4);
    }

    #[test]
    fn telex_composition_sequence() {
        let mut t = TextLine { text: String::new(), selection: 0..0, marked: None };
        t.replace_and_mark(None, "ti", None);
        t.replace_and_mark(None, "tiê", None);
        assert_eq!((t.text.as_str(), t.marked.clone()), ("tiê", Some(0.."tiê".len())));
        t.replace(None, "tiếng");
        assert_eq!((t.text.as_str(), t.marked.clone(), t.selection.clone()), ("tiếng", None, "tiếng".len().."tiếng".len()));
    }

    #[test]
    fn unmark_keeps_text() {
        let mut t = TextLine { text: String::new(), selection: 0..0, marked: None };
        t.replace_and_mark(None, "a", None);
        t.unmark();
        assert_eq!(t.text, "a");
        assert_eq!(t.marked, None);
    }

    #[test]
    fn replace_with_range_splitting_a_surrogate_pair_does_not_panic() {
        let mut t = TextLine { text: S.to_string(), selection: S.len()..S.len(), marked: None };
        t.replace(Some(12..13), "x"); // 12 is inside the crab's surrogate pair
        assert!(t.text.starts_with("Tiếng Việt "));
        assert!(t.text.ends_with('x'));
    }

    #[test]
    fn backspace_removes_a_whole_char() {
        let mut t = TextLine { text: S.to_string(), selection: S.len()..S.len(), marked: None };
        t.backspace(); // the crab is 4 bytes, 2 UTF-16 units
        assert_eq!(t.text, "Tiếng Việt ");
        t.selection = 5..5;
        t.backspace(); // ế is 3 bytes
        assert_eq!(t.text, "Ting Việt ");
        t.selection = 0..0;
        t.backspace();
        assert_eq!(t.text, "Ting Việt ");
    }

    #[test]
    fn backspace_ignored_while_composing() {
        let mut t = TextLine { text: "ab".into(), selection: 2..2, marked: Some(1..2) };
        t.backspace();
        assert_eq!(t.text, "ab");
    }

    #[test]
    fn replace_and_mark_selection_is_relative_to_new_text() {
        let mut t = TextLine { text: "ab".into(), selection: 2..2, marked: None };
        t.replace_and_mark(None, "ếx", Some(1..1));
        assert_eq!(t.text, "abếx");
        assert_eq!(t.marked, Some(2..6));
        assert_eq!(t.selection, 5..5); // after the ế (3 bytes) inside the marked text
    }
}
