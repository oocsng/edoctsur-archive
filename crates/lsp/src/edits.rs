use std::fmt;

use edoctsur_text::{Buffer, Edit, Position, Range};
use lsp_types::TextEdit;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    Overlap,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::Overlap => write!(f, "overlapping edits"),
        }
    }
}

impl std::error::Error for EditError {}

/// Clamps LSP edit ranges to `buffer` and rejects overlapping edits before they reach `Buffer::apply`.
pub fn to_buffer_edits(buffer: &Buffer, edits: &[TextEdit]) -> Result<Vec<Edit>, EditError> {
    let mut converted = Vec::with_capacity(edits.len());
    let mut spans = Vec::with_capacity(edits.len());
    for (order, edit) in edits.iter().enumerate() {
        let start = buffer.clamp(Position {
            line: edit.range.start.line,
            column: edit.range.start.character,
        });
        let end = buffer
            .clamp(Position {
                line: edit.range.end.line,
                column: edit.range.end.character,
            })
            .max(start);
        spans.push((start, end, order));
        converted.push(Edit {
            range: Range { start, end },
            text: edit.new_text.replace("\r\n", "\n").replace('\r', "\n"),
        });
    }

    // Match Buffer::apply's (start, order) sort so Ok guarantees Buffer::apply will never panic.
    spans.sort_by_key(|&(start, _, order)| (start, order));
    if !spans.windows(2).all(|w| w[0].1 <= w[1].0) {
        return Err(EditError::Overlap);
    }

    Ok(converted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use edoctsur_text::{Position, Range};
    use lsp_types::{Position as LspPos, Range as LspRange};

    fn lsp_edit(sl: u32, sc: u32, el: u32, ec: u32, text: &str) -> TextEdit {
        TextEdit {
            range: LspRange {
                start: LspPos { line: sl, character: sc },
                end: LspPos { line: el, character: ec },
            },
            new_text: text.to_string(),
        }
    }

    #[test]
    fn edits_past_the_end_are_clamped() {
        let mut buf = Buffer::from_bytes(b"hello\nworld").unwrap();
        let edits = vec![
            lsp_edit(0, 99, 0, 120, "!"),
            lsp_edit(10, 5, 20, 10, "\nend"),
        ];
        let converted = to_buffer_edits(&buf, &edits).expect("clamped edits should succeed");
        assert_eq!(converted.len(), 2);
        assert_eq!(
            converted[0].range,
            Range {
                start: Position { line: 0, column: 5 },
                end: Position { line: 0, column: 5 },
            }
        );
        assert_eq!(
            converted[1].range,
            Range {
                start: Position { line: 1, column: 5 },
                end: Position { line: 1, column: 5 },
            }
        );
        buf.apply(&converted, false);
        assert_eq!(String::from_utf8(buf.to_bytes()).unwrap(), "hello!\nworld\nend");
    }

    #[test]
    fn overlapping_edits_are_rejected_not_panicking() {
        let buf = Buffer::from_bytes(b"abcdef\n123456").unwrap();
        // Overlapping ranges on the same line
        let overlap = vec![lsp_edit(0, 1, 0, 4, "X"), lsp_edit(0, 3, 0, 5, "Y")];
        assert_eq!(to_buffer_edits(&buf, &overlap), Err(EditError::Overlap));

        // Unsorted overlapping ranges
        let unsorted = vec![lsp_edit(0, 2, 1, 2, "X"), lsp_edit(0, 0, 0, 3, "Y")];
        assert_eq!(to_buffer_edits(&buf, &unsorted), Err(EditError::Overlap));

        // Replace followed by an insertion at the same start would panic Buffer::apply
        let replace_then_insert = vec![lsp_edit(0, 2, 0, 4, "X"), lsp_edit(0, 2, 0, 2, "Y")];
        assert_eq!(to_buffer_edits(&buf, &replace_then_insert), Err(EditError::Overlap));

        // Adjacent non-overlapping edits and same-spot insertions are accepted
        let adjacent = vec![lsp_edit(0, 2, 0, 4, "Y"), lsp_edit(0, 0, 0, 2, "X")];
        let mut buf2 = Buffer::from_bytes(b"abcdef").unwrap();
        let converted = to_buffer_edits(&buf2, &adjacent).expect("adjacent edits are valid");
        buf2.apply(&converted, false);
        assert_eq!(String::from_utf8(buf2.to_bytes()).unwrap(), "XYef");
    }
}
