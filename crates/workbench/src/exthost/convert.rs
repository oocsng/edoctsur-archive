//! Pure conversions between Code-OSS wire DTOs (1-based UTF-16) and edoctsur/LSP types (0-based UTF-16).

use edoctsur_editor::Selection;
use edoctsur_exthost::uri::uri_path;
use edoctsur_text::{Position, Range};
use lsp_types::{
    DocumentChanges, OneOf, OptionalVersionedTextDocumentIdentifier, TextDocumentEdit, TextEdit,
    WorkspaceEdit,
};
use serde_json::{Value, json};

use edoctsur_lsp::uri::path_to_uri;

fn one_based_u32(v: &Value, key: &str) -> Option<u32> {
    let n = v.get(key)?.as_u64()?.checked_sub(1)?;
    u32::try_from(n).ok()
}

/// Converts a 0-based UTF-16 `Range` to a Code-OSS 1-based UTF-16 `IRange`.
pub fn to_irange(r: Range) -> Value {
    json!({
        "startLineNumber": r.start.line + 1,
        "startColumn": r.start.column + 1,
        "endLineNumber": r.end.line + 1,
        "endColumn": r.end.column + 1,
    })
}

/// Parses a Code-OSS 1-based UTF-16 `IRange` into a 0-based UTF-16 `Range`.
pub fn from_irange(v: &Value) -> Option<Range> {
    let start = Position {
        line: one_based_u32(v, "startLineNumber")?,
        column: one_based_u32(v, "startColumn")?,
    };
    let end = Position {
        line: one_based_u32(v, "endLineNumber")?,
        column: one_based_u32(v, "endColumn")?,
    };
    if start <= end {
        Some(Range { start, end })
    } else {
        Some(Range {
            start: end,
            end: start,
        })
    }
}

/// Parses a Code-OSS 1-based UTF-16 `IRange` into a 0-based UTF-16 `lsp_types::Range`.
pub fn to_lsp_range(v: &Value) -> Option<lsp_types::Range> {
    let r = from_irange(v)?;
    Some(lsp_types::Range {
        start: lsp_types::Position::new(r.start.line, r.start.column),
        end: lsp_types::Position::new(r.end.line, r.end.column),
    })
}

/// Parses a Code-OSS 1-based UTF-16 `ISelection` into a 0-based UTF-16 `Selection`.
pub fn selection(v: &Value) -> Option<Selection> {
    let anchor = Position {
        line: one_based_u32(v, "selectionStartLineNumber")?,
        column: one_based_u32(v, "selectionStartColumn")?,
    };
    let head = Position {
        line: one_based_u32(v, "positionLineNumber")?,
        column: one_based_u32(v, "positionColumn")?,
    };
    Some(Selection { anchor, head })
}

/// Converts a 0-based UTF-16 `Selection` to a Code-OSS 1-based UTF-16 `ISelection`.
pub fn to_iselection(s: Selection) -> Value {
    json!({
        "selectionStartLineNumber": s.anchor.line + 1,
        "selectionStartColumn": s.anchor.column + 1,
        "positionLineNumber": s.head.line + 1,
        "positionColumn": s.head.column + 1,
    })
}

/// Canonical comparison key for a Code-OSS `UriComponents` object.
pub fn uri_key(uri: &Value) -> Option<String> {
    if let Some(p) = uri_path(uri) {
        let s = p.to_string_lossy().replace('\\', "/");
        #[cfg(windows)]
        return Some(format!("file:{}", s.to_lowercase()));
        #[cfg(not(windows))]
        return Some(format!("file:{s}"));
    }
    let obj = uri.as_object()?;
    let scheme = obj.get("scheme")?.as_str()?;
    let path = obj.get("path").and_then(Value::as_str).unwrap_or("");
    Some(format!("{scheme}:{path}"))
}

/// Converts a Code-OSS `IWorkspaceEditDto` (or `{ "value": IWorkspaceEditDto }`) into `lsp_types::WorkspaceEdit`.
///
/// Rejects unsupported file/cell operations by returning `None`.
pub fn workspace_edit(dto: &Value) -> Option<WorkspaceEdit> {
    let root = dto.get("value").filter(|v| v.get("edits").is_some()).unwrap_or(dto);
    let edits = root.get("edits")?.as_array()?;
    let mut doc_edits: Vec<TextDocumentEdit> = Vec::new();

    for entry in edits {
        // File or notebook cell operations are not supported yet.
        if entry.get("oldResource").is_some()
            || entry.get("newResource").is_some()
            || entry.get("cellEdit").is_some()
        {
            return None;
        }
        let text_edit = entry.get("textEdit")?;
        let resource = entry.get("resource")?;
        let path = uri_path(resource)?;
        let uri = path_to_uri(&path);
        let range = to_lsp_range(text_edit.get("range")?)?;
        let new_text = text_edit
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let lsp_edit = OneOf::Left(TextEdit { range, new_text });

        if let Some(last) = doc_edits.last_mut()
            && last.text_document.uri == uri
        {
            last.edits.push(lsp_edit);
        } else {
            doc_edits.push(TextDocumentEdit {
                text_document: OptionalVersionedTextDocumentIdentifier { uri, version: None },
                edits: vec![lsp_edit],
            });
        }
    }

    Some(WorkspaceEdit {
        document_changes: Some(DocumentChanges::Edits(doc_edits)),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use edoctsur_exthost::uri::file_uri;
    use edoctsur_text::Buffer;
    use std::path::Path;

    #[test]
    fn irange_roundtrip_non_ascii() {
        let sample = "ti\u{1EBF}ng vi\u{1EC7}t \u{1F980} x";
        let buf = Buffer::from_bytes(sample.as_bytes()).unwrap();
        // "tiếng việt " = 11 UTF-16 code units; "🦀" = 2 UTF-16 code units -> column 13 is right after crab.
        assert_eq!(buf.line_len(0), 15);
        let r = Range {
            start: Position { line: 0, column: 13 },
            end: Position { line: 0, column: 15 },
        };
        let wire = to_irange(r);
        assert_eq!(wire["startLineNumber"], 1);
        assert_eq!(wire["startColumn"], 14);
        assert_eq!(wire["endLineNumber"], 1);
        assert_eq!(wire["endColumn"], 16);
        assert_eq!(from_irange(&wire), Some(r));

        let buf2 = Buffer::from_bytes("\u{1F980}\nx".as_bytes()).unwrap();
        assert_eq!(buf2.utf16_offset(Position { line: 1, column: 0 }), 3);

        let buf_crlf = Buffer::from_bytes("\u{1F980}\r\nx".as_bytes()).unwrap();
        assert_eq!(buf_crlf.utf16_offset(Position { line: 1, column: 0 }), 4);
    }

    #[test]
    fn selection_roundtrip_preserves_direction() {
        let s = Selection {
            anchor: Position { line: 2, column: 5 },
            head: Position { line: 0, column: 1 },
        };
        let wire = to_iselection(s);
        assert_eq!(wire["selectionStartLineNumber"], 3);
        assert_eq!(wire["selectionStartColumn"], 6);
        assert_eq!(wire["positionLineNumber"], 1);
        assert_eq!(wire["positionColumn"], 2);
        assert_eq!(selection(&wire), Some(s));
    }

    #[test]
    fn workspace_edit_converts_text_edits_and_rejects_file_ops() {
        let dto = json!({
            "edits": [
                {
                    "resource": file_uri(Path::new("C:/fixture/a.rs")),
                    "textEdit": {
                        "range": { "startLineNumber": 1, "startColumn": 1, "endLineNumber": 1, "endColumn": 4 },
                        "text": "pub"
                    },
                    "versionId": 2
                }
            ]
        });
        let ws = workspace_edit(&dto).expect("valid workspace edit");
        let Some(DocumentChanges::Edits(edits)) = ws.document_changes else {
            panic!("expected DocumentChanges::Edits");
        };
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].edits.len(), 1);

        let file_op = json!({
            "edits": [{ "newResource": file_uri(Path::new("C:/fixture/new.rs")) }]
        });
        assert!(workspace_edit(&file_op).is_none());
    }
}
