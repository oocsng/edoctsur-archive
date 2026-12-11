//! Pure conversions between Code-OSS wire DTOs (1-based UTF-16) and edoctsur/LSP types (0-based UTF-16).

use edoctsur_editor::Selection;
use edoctsur_exthost::uri::{file_uri, uri_path};
use edoctsur_lsp::uri::{path_to_uri, uri_to_path};
use edoctsur_text::{Position, Range};
use lsp_types::{
    CodeAction, CodeActionDisabled, CodeActionKind, CodeActionOrCommand, CodeDescription, Command,
    Diagnostic, DiagnosticRelatedInformation, DiagnosticSeverity, DiagnosticTag, DocumentChanges,
    Hover, HoverContents, Location, MarkedString, NumberOrString, OneOf,
    OptionalVersionedTextDocumentIdentifier, TextDocumentEdit, TextEdit, Uri, WorkspaceEdit,
};
use serde_json::{Map, Value, json};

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

/// Converts a 0-based UTF-16 `Position` to a Code-OSS 1-based UTF-16 `IPosition`.
pub fn to_iposition(p: Position) -> Value {
    json!({
        "lineNumber": p.line + 1,
        "column": p.column + 1,
    })
}

/// Parses a Code-OSS 1-based UTF-16 `IPosition` into a 0-based UTF-16 `Position`.
pub fn from_iposition(v: &Value) -> Option<Position> {
    Some(Position {
        line: one_based_u32(v, "lineNumber")?,
        column: one_based_u32(v, "column")?,
    })
}

/// Converts a Code-OSS `UriComponents` value into an `lsp_types::Uri`.
pub fn to_lsp_uri(uri: &Value) -> Option<Uri> {
    if let Some(p) = uri_path(uri) {
        return Some(path_to_uri(&p));
    }
    if let Some(ext) = uri.get("external").and_then(Value::as_str)
        && let Ok(parsed) = ext.parse::<Uri>()
    {
        return Some(parsed);
    }
    let scheme = uri.get("scheme").and_then(Value::as_str)?;
    let path = uri.get("path").and_then(Value::as_str).unwrap_or("");
    format!("{scheme}:{path}").parse::<Uri>().ok()
}

/// Converts an `lsp_types::Uri` into a Code-OSS `UriComponents` object.
pub fn lsp_uri_to_components(uri: &Uri) -> Value {
    if let Some(p) = uri_to_path(uri) {
        return file_uri(&p);
    }
    let s = uri.as_str();
    let (scheme, rest) = s.split_once(':').unwrap_or(("file", s));
    json!({
        "$mid": 1,
        "scheme": scheme,
        "authority": "",
        "path": rest,
        "external": s,
    })
}

/// Converts a Code-OSS `IMarkerData` into an `lsp_types::Diagnostic`.
pub fn marker_to_diagnostic(v: &Value) -> Option<Diagnostic> {
    let range = to_lsp_range(v)?;
    let message = v.get("message")?.as_str()?.to_owned();
    let severity = match v.get("severity").and_then(Value::as_u64) {
        Some(1) => Some(DiagnosticSeverity::HINT),
        Some(2) => Some(DiagnosticSeverity::INFORMATION),
        Some(4) => Some(DiagnosticSeverity::WARNING),
        Some(8) | None => Some(DiagnosticSeverity::ERROR),
        Some(_) => Some(DiagnosticSeverity::ERROR),
    };
    let source = v.get("source").and_then(Value::as_str).map(str::to_owned);
    let (code, code_description) = match v.get("code") {
        Some(Value::String(s)) => (Some(NumberOrString::String(s.clone())), None),
        Some(Value::Number(n)) => (
            n.as_i64()
                .and_then(|i| i32::try_from(i).ok())
                .map(NumberOrString::Number)
                .or_else(|| Some(NumberOrString::String(n.to_string()))),
            None,
        ),
        Some(Value::Object(obj)) => {
            let code = obj
                .get("value")
                .and_then(Value::as_str)
                .map(|s| NumberOrString::String(s.to_owned()));
            let desc = obj
                .get("target")
                .and_then(to_lsp_uri)
                .map(|href| CodeDescription { href });
            (code, desc)
        }
        _ => (None, None),
    };
    let tags = v.get("tags").and_then(Value::as_array).map(|arr| {
        arr.iter()
            .filter_map(|t| match t.as_u64() {
                Some(1) => Some(DiagnosticTag::UNNECESSARY),
                Some(2) => Some(DiagnosticTag::DEPRECATED),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    let related_information = v
        .get("relatedInformation")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|ri| {
                    let uri = to_lsp_uri(ri.get("resource")?)?;
                    let range = to_lsp_range(ri)?;
                    let message = ri.get("message")?.as_str()?.to_owned();
                    Some(DiagnosticRelatedInformation {
                        location: Location { uri, range },
                        message,
                    })
                })
                .collect::<Vec<_>>()
        });
    Some(Diagnostic {
        range,
        severity,
        code,
        code_description,
        source,
        message,
        related_information,
        tags,
        data: None,
    })
}

/// Converts an `lsp_types::Diagnostic` into a Code-OSS `IMarkerData` JSON object.
pub fn diagnostic_to_marker(d: &Diagnostic) -> Value {
    let severity: u32 = match d.severity {
        Some(DiagnosticSeverity::HINT) => 1,
        Some(DiagnosticSeverity::INFORMATION) => 2,
        Some(DiagnosticSeverity::WARNING) => 4,
        Some(DiagnosticSeverity::ERROR) | None => 8,
        Some(_) => 8,
    };
    let mut obj = Map::new();
    obj.insert("severity".into(), json!(severity));
    obj.insert("message".into(), json!(d.message));
    obj.insert("startLineNumber".into(), json!(d.range.start.line + 1));
    obj.insert("startColumn".into(), json!(d.range.start.character + 1));
    obj.insert("endLineNumber".into(), json!(d.range.end.line + 1));
    obj.insert("endColumn".into(), json!(d.range.end.character + 1));
    if let Some(src) = &d.source {
        obj.insert("source".into(), json!(src));
    }
    if let Some(code) = &d.code {
        let code_str = match code {
            NumberOrString::Number(n) => n.to_string(),
            NumberOrString::String(s) => s.clone(),
        };
        if let Some(desc) = &d.code_description {
            obj.insert(
                "code".into(),
                json!({
                    "value": code_str,
                    "target": lsp_uri_to_components(&desc.href),
                }),
            );
        } else {
            obj.insert("code".into(), json!(code_str));
        }
    }
    if let Some(tags) = &d.tags {
        let wire_tags: Vec<u32> = tags
            .iter()
            .filter_map(|t| {
                if *t == DiagnosticTag::UNNECESSARY {
                    Some(1)
                } else if *t == DiagnosticTag::DEPRECATED {
                    Some(2)
                } else {
                    None
                }
            })
            .collect();
        if !wire_tags.is_empty() {
            obj.insert("tags".into(), json!(wire_tags));
        }
    }
    if let Some(rel) = &d.related_information {
        let items: Vec<Value> = rel
            .iter()
            .map(|ri| {
                json!({
                    "resource": lsp_uri_to_components(&ri.location.uri),
                    "message": ri.message,
                    "startLineNumber": ri.location.range.start.line + 1,
                    "startColumn": ri.location.range.start.character + 1,
                    "endLineNumber": ri.location.range.end.line + 1,
                    "endColumn": ri.location.range.end.character + 1,
                })
            })
            .collect();
        if !items.is_empty() {
            obj.insert("relatedInformation".into(), Value::Array(items));
        }
    }
    Value::Object(obj)
}

/// Converts a Code-OSS `HoverWithId` / `languages.Hover` into an `lsp_types::Hover`.
pub fn hover(v: &Value) -> Option<Hover> {
    let arr = v.get("contents")?.as_array()?;
    let mut items = Vec::new();
    for entry in arr {
        if let Some(s) = entry.as_str() {
            if !s.trim().is_empty() {
                items.push(MarkedString::String(s.to_owned()));
            }
        } else if let Some(val) = entry.get("value").and_then(Value::as_str)
            && !val.trim().is_empty()
        {
            if let Some(lang) = entry.get("language").and_then(Value::as_str) {
                items.push(MarkedString::LanguageString(lsp_types::LanguageString {
                    language: lang.to_owned(),
                    value: val.to_owned(),
                }));
            } else {
                items.push(MarkedString::String(val.to_owned()));
            }
        }
    }
    if items.is_empty() {
        return None;
    }
    let range = v.get("range").and_then(to_lsp_range);
    Some(Hover {
        contents: HoverContents::Array(items),
        range,
    })
}

/// Converts a Code-OSS `ICommandDto` into an `lsp_types::Command`.
pub fn command(v: &Value) -> Option<Command> {
    let id = v.get("id")?.as_str()?.to_owned();
    let title = v
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let arguments = v.get("arguments").and_then(Value::as_array).cloned();
    Some(Command {
        title,
        command: id,
        arguments,
    })
}

/// Converts a Code-OSS `ICodeActionDto` into an `lsp_types::CodeActionOrCommand`.
pub fn code_action(v: &Value, handle: u32, supports_resolve: bool) -> Option<CodeActionOrCommand> {
    if v.get("_isSynthetic").and_then(Value::as_bool) == Some(true) {
        let mut cmd = command(v.get("command")?)?;
        if cmd.title.is_empty()
            && let Some(t) = v.get("title").and_then(Value::as_str)
        {
            cmd.title = t.to_owned();
        }
        return Some(CodeActionOrCommand::Command(cmd));
    }
    let title = v.get("title")?.as_str()?.to_owned();
    let kind = v
        .get("kind")
        .and_then(Value::as_str)
        .map(|s| CodeActionKind::from(s.to_owned()));
    let diagnostics = v
        .get("diagnostics")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(marker_to_diagnostic).collect());
    let is_preferred = v.get("isPreferred").and_then(Value::as_bool);
    let disabled = v
        .get("disabled")
        .and_then(Value::as_str)
        .map(|reason| CodeActionDisabled {
            reason: reason.to_owned(),
        });
    let edit = v.get("edit").and_then(workspace_edit);
    let command = v.get("command").and_then(command);
    let cache_id = v.get("cacheId").and_then(Value::as_array).and_then(|arr| {
        if arr.len() == 2 {
            Some([
                u32::try_from(arr[0].as_u64()?).ok()?,
                u32::try_from(arr[1].as_u64()?).ok()?,
            ])
        } else {
            None
        }
    });
    let data = Some(json!({
        "__exthost": {
            "handle": handle,
            "cacheId": cache_id,
            "supportsResolve": supports_resolve,
        }
    }));
    Some(CodeActionOrCommand::CodeAction(CodeAction {
        title,
        kind,
        diagnostics,
        edit,
        command,
        is_preferred,
        disabled,
        data,
    }))
}

/// Extracts `(provider_handle, Option<cache_id>, supports_resolve)` attached by `convert::code_action`.
pub fn ext_code_action_meta(action: &CodeAction) -> Option<(u32, Option<[u32; 2]>, bool)> {
    let meta = action.data.as_ref()?.get("__exthost")?;
    let handle = u32::try_from(meta.get("handle")?.as_u64()?).ok()?;
    let supports_resolve = meta
        .get("supportsResolve")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let cache_id = meta
        .get("cacheId")
        .and_then(Value::as_array)
        .and_then(|arr| {
            if arr.len() == 2 {
                Some([
                    u32::try_from(arr[0].as_u64()?).ok()?,
                    u32::try_from(arr[1].as_u64()?).ok()?,
                ])
            } else {
                None
            }
        });
    Some((handle, cache_id, supports_resolve))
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

    #[test]
    fn marker_diagnostic_roundtrip_severities_and_non_ascii() {
        for (wire_sev, lsp_sev) in [
            (1u64, DiagnosticSeverity::HINT),
            (2, DiagnosticSeverity::INFORMATION),
            (4, DiagnosticSeverity::WARNING),
            (8, DiagnosticSeverity::ERROR),
        ] {
            let marker = json!({
                "severity": wire_sev,
                "message": "ti\u{1EBF}ng vi\u{1EC7}t \u{1F980}",
                "source": "cSpell",
                "code": "UnknownWord",
                "startLineNumber": 1,
                "startColumn": 14,
                "endLineNumber": 1,
                "endColumn": 16,
            });
            let diag = marker_to_diagnostic(&marker).expect("marker converts");
            assert_eq!(diag.severity, Some(lsp_sev));
            assert_eq!(diag.range.start.line, 0);
            assert_eq!(diag.range.start.character, 13);
            assert_eq!(diag.range.end.character, 15);
            assert_eq!(diag.source.as_deref(), Some("cSpell"));

            let back = diagnostic_to_marker(&diag);
            assert_eq!(back["severity"], wire_sev);
            assert_eq!(back["startLineNumber"], 1);
            assert_eq!(back["startColumn"], 14);
            assert_eq!(back["endColumn"], 16);
            assert_eq!(back["message"], "ti\u{1EBF}ng vi\u{1EC7}t \u{1F980}");
        }
    }

    #[test]
    fn hover_and_code_action_dto_convert() {
        let h = hover(&json!({
            "id": 7,
            "contents": [
                { "value": "**cSpell**: Unknown word" },
                { "language": "rust", "value": "let x = 1;" }
            ],
            "range": { "startLineNumber": 2, "startColumn": 1, "endLineNumber": 2, "endColumn": 5 }
        }))
        .expect("hover converts");
        assert!(h.range.is_some());
        let HoverContents::Array(items) = h.contents else {
            panic!("expected HoverContents::Array");
        };
        assert_eq!(items.len(), 2);

        let synth = code_action(
            &json!({
                "_isSynthetic": true,
                "title": "Add word",
                "command": { "id": "cSpell.addWord", "title": "Add word", "arguments": ["foo"] }
            }),
            3,
            false,
        )
        .expect("synthetic command converts");
        let CodeActionOrCommand::Command(cmd) = synth else {
            panic!("expected Command");
        };
        assert_eq!(cmd.command, "cSpell.addWord");
        assert_eq!(cmd.arguments, Some(vec![json!("foo")]));

        let action = code_action(
            &json!({
                "cacheId": [9, 0],
                "title": "Fix spelling",
                "kind": "quickfix",
                "isPreferred": true
            }),
            3,
            true,
        )
        .expect("code action converts");
        let CodeActionOrCommand::CodeAction(ca) = action else {
            panic!("expected CodeAction");
        };
        assert_eq!(ca.is_preferred, Some(true));
        assert_eq!(ext_code_action_meta(&ca), Some((3, Some([9, 0]), true)));
    }
}
