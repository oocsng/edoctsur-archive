//! The editor's left margin: glyph margin, line numbers, decoration and folding lanes.
//! Widths follow computeLayout in Code-OSS's editorOptions.js (lineNumbersMinChars 5, lineDecorationsWidth 10 + 16 folding,
//! glyph margin = one line height).

/// lineDecorationsWidth (10) plus the folding lane (16).
pub const DECORATIONS_WIDTH: f32 = 26.0;

/// Width of the line-number column: the larger of the digit count and 5 characters.
pub fn line_numbers_width(line_count: u32, digit_width: f32) -> f32 {
    let digits = line_count.max(1).to_string().len() as f32;
    (digits.max(5.0) * digit_width).round()
}

/// Total gutter width in px: glyph margin + line numbers + decorations.
pub fn gutter_width(line_count: u32, digit_width: f32, line_height: f32, scale: f32) -> f32 {
    line_height + line_numbers_width(line_count, digit_width) + DECORATIONS_WIDTH * scale
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gutter_width_grows_with_digits() {
        let w9 = gutter_width(9, 7.7, 19.0, 1.0);
        let w99999 = gutter_width(99_999, 7.7, 19.0, 1.0);
        let w100000 = gutter_width(100_000, 7.7, 19.0, 1.0);
        assert_eq!(w9, w99999);
        assert!(w100000 > w99999);
    }
}
