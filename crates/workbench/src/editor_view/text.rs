//! Display text for one line: tabs become spaces up to the next tab stop, and positions map both ways.

pub struct Display {
    pub text: String,
    /// (original byte, display byte) at every char boundary, then the end of the line.
    marks: Vec<(usize, usize)>,
}

impl Display {
    pub fn new(line: &str, tab_size: u32) -> Display {
        let mut text = String::with_capacity(line.len());
        let mut marks = Vec::with_capacity(line.len() + 1);
        let mut utf16 = 0;
        for (i, c) in line.char_indices() {
            marks.push((i, text.len()));
            if c == '\t' {
                let vis = edoctsur_editor::visible_col(line, utf16, tab_size);
                text.extend(std::iter::repeat_n(' ', (tab_size - vis % tab_size) as usize));
            } else {
                text.push(c);
            }
            utf16 += c.len_utf16() as u32;
        }
        marks.push((line.len(), text.len()));
        Display { text, marks }
    }

    /// Display byte offset for an original byte offset (a char boundary).
    pub fn to_display(&self, orig: usize) -> usize {
        let i = self.marks.partition_point(|m| m.0 < orig);
        self.marks[i.min(self.marks.len() - 1)].1
    }

    /// Original byte offset nearest to a display byte offset.
    pub fn to_orig(&self, disp: usize) -> usize {
        let i = self.marks.partition_point(|m| m.1 < disp);
        let Some(next) = self.marks.get(i) else { return self.marks[self.marks.len() - 1].0 };
        match i.checked_sub(1).map(|p| self.marks[p]) {
            Some(prev) if disp - prev.1 < next.1 - disp => prev.0,
            _ => next.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_expand_to_the_next_stop() {
        let d = Display::new("a\tb\t\tc", 4);
        assert_eq!(d.text, "a   b       c");
        assert_eq!(d.to_display(2), 4);
        assert_eq!(d.to_display(5), 12);
    }

    #[test]
    fn display_offsets_map_back_to_the_nearest_boundary() {
        let d = Display::new("\tx", 4); // "    x": the tab is display bytes 0..4
        assert_eq!(d.to_orig(1), 0);
        assert_eq!(d.to_orig(3), 1);
        assert_eq!(d.to_orig(4), 1);
        assert_eq!(d.to_orig(5), 2);
    }

    #[test]
    fn multibyte_text_keeps_byte_offsets() {
        let d = Display::new("\u{1ebf}\tz", 4); // ế is 3 bytes in UTF-8 and one column wide: the tab fills 3 columns
        assert_eq!(d.text, "\u{1ebf}   z");
        assert_eq!(d.to_display(3), 3);
        assert_eq!(d.to_display(4), 6);
    }
}
