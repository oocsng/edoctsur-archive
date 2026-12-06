use std::fs;
use std::path::{Path, PathBuf};

use edoctsur_lsp::client::{Client, Incoming, RpcError, capabilities};
use edoctsur_lsp::servers::ServerCommand;
use futures::executor::block_on;
use lsp_types::notification::Exit;
use lsp_types::request::{HoverRequest, Initialize, Shutdown};
use lsp_types::{
    HoverParams, InitializeParams, Position, TextDocumentIdentifier,
    TextDocumentPositionParams,
};
use serde_json::{Value, json};

fn fake_cmd(dir: &Path, steps: Value) -> (ServerCommand, PathBuf) {
    let script = dir.join("script.json");
    fs::write(&script, serde_json::to_vec(&steps).unwrap()).unwrap();
    let mut log_os = script.clone().into_os_string();
    log_os.push(".log");
    let log = PathBuf::from(log_os);
    let cmd = ServerCommand {
        program: PathBuf::from(env!("CARGO_BIN_EXE_fake-lsp")),
        args: vec![script.to_string_lossy().into_owned()],
    };
    (cmd, log)
}

fn read_log(path: &Path) -> Vec<Value> {
    let text = fs::read_to_string(path).unwrap();
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn hover_params() -> HoverParams {
    HoverParams {
        text_document_position_params: TextDocumentPositionParams {
            text_document: TextDocumentIdentifier {
                uri: "file:///d%3A/test.rs".parse().unwrap(),
            },
            position: Position::new(0, 0),
        },
        work_done_progress_params: Default::default(),
    }
}

#[test]
fn request_gets_its_reply_and_notifications_arrive_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let (cmd, _log) = fake_cmd(
        dir.path(),
        json!([
            {"expect": "initialize"},
            {"reply": {"capabilities": {}}},
            {"send": {"jsonrpc": "2.0", "method": "window/logMessage", "params": {"type": 3, "message": "first"}}},
            {"send": {"jsonrpc": "2.0", "method": "window/logMessage", "params": {"type": 3, "message": "second"}}},
            {"expect": "shutdown"},
            {"reply": null},
            {"expect": "exit"},
            {"exit": 0}
        ]),
    );

    let (client, rx) = Client::spawn(&cmd, json!({})).unwrap();
    let init = block_on(client.request::<Initialize>(InitializeParams {
        capabilities: capabilities(),
        ..Default::default()
    }))
    .unwrap();
    assert!(init.capabilities.hover_provider.is_none());

    let mut notes = Vec::new();
    for _ in 0..2 {
        match block_on(rx.recv()).unwrap() {
            Incoming::Notification { method, params } => {
                assert_eq!(method, "window/logMessage");
                notes.push(params["message"].as_str().unwrap().to_string());
            }
            other => panic!("unexpected incoming: {other:?}"),
        }
    }
    assert_eq!(notes, vec!["first", "second"]);

    block_on(client.request::<Shutdown>(())).unwrap();
    client.notify::<Exit>(()).unwrap();
    assert!(matches!(block_on(rx.recv()).unwrap(), Incoming::Exited(Some(0))));
}

#[test]
fn answers_configuration_progress_and_registration_requests() {
    let dir = tempfile::tempdir().unwrap();
    let (cmd, log_path) = fake_cmd(
        dir.path(),
        json!([
            {"send": {"jsonrpc": "2.0", "id": 10, "method": "workspace/configuration", "params": {"items": [{"section": "rust-analyzer"}]}}},
            {"send": {"jsonrpc": "2.0", "id": 11, "method": "workspace/configuration", "params": {"items": [{}, {"section": "missing"}]}}},
            {"send": {"jsonrpc": "2.0", "id": 12, "method": "window/workDoneProgress/create", "params": {"token": "t1"}}},
            {"send": {"jsonrpc": "2.0", "id": 13, "method": "client/registerCapability", "params": {"registrations": []}}},
            {"send": {"jsonrpc": "2.0", "id": 14, "method": "client/unregisterCapability", "params": {"unregisterations": []}}},
            {"send": {"jsonrpc": "2.0", "id": 15, "method": "window/showMessageRequest", "params": {"type": 3, "message": "hi"}}},
            {"send": {"jsonrpc": "2.0", "id": 16, "method": "x/unknown", "params": {}}},
            {"send": {"jsonrpc": "2.0", "method": "test/sync", "params": null}},
            {"expect": "shutdown"},
            {"reply": null},
            {"expect": "exit"},
            {"exit": 0}
        ]),
    );

    let settings = json!({"rust-analyzer.cargo.features": "all"});
    let (client, rx) = Client::spawn(&cmd, settings.clone()).unwrap();

    // Wait until the reader thread has processed all server requests above.
    match block_on(rx.recv()).unwrap() {
        Incoming::Notification { method, .. } => assert_eq!(method, "test/sync"),
        other => panic!("unexpected incoming: {other:?}"),
    }

    block_on(client.request::<Shutdown>(())).unwrap();
    client.notify::<Exit>(()).unwrap();
    let _ = block_on(rx.recv());

    let logged = read_log(&log_path);
    let reply = |id: i64| -> &Value {
        logged
            .iter()
            .find(|m| m.get("id").and_then(|v| v.as_i64()) == Some(id))
            .unwrap_or_else(|| panic!("missing reply for id {id} in {logged:?}"))
    };

    assert_eq!(reply(10)["result"], json!([{"cargo": {"features": "all"}}]));
    assert_eq!(reply(11)["result"], json!([settings, null]));
    assert_eq!(reply(12)["result"], Value::Null);
    assert_eq!(reply(13)["result"], Value::Null);
    assert_eq!(reply(14)["result"], Value::Null);
    assert_eq!(reply(15)["result"], Value::Null);
    assert_eq!(reply(16)["error"]["code"], json!(-32601));
}

#[test]
fn apply_edit_request_is_forwarded_to_the_caller() {
    let dir = tempfile::tempdir().unwrap();
    let (cmd, log_path) = fake_cmd(
        dir.path(),
        json!([
            {"send": {"jsonrpc": "2.0", "id": 7, "method": "workspace/applyEdit", "params": {"label": "format", "edit": {}}}},
            {"expect": "shutdown"},
            {"reply": null},
            {"expect": "exit"},
            {"exit": 0}
        ]),
    );

    let (client, rx) = Client::spawn(&cmd, json!({})).unwrap();
    match block_on(rx.recv()).unwrap() {
        Incoming::ApplyEdit { id, params } => {
            assert_eq!(id, json!(7));
            assert_eq!(params.label.as_deref(), Some("format"));
            client.respond(id, Ok(json!({"applied": true}))).unwrap();
        }
        other => panic!("expected ApplyEdit, got {other:?}"),
    }

    block_on(client.request::<Shutdown>(())).unwrap();
    client.notify::<Exit>(()).unwrap();
    let _ = block_on(rx.recv());

    let logged = read_log(&log_path);
    let resp = logged
        .iter()
        .find(|m| m.get("id") == Some(&json!(7)))
        .expect("applyEdit response logged");
    assert_eq!(resp["result"], json!({"applied": true}));
}

#[test]
fn dropped_request_sends_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let (cmd, log_path) = fake_cmd(
        dir.path(),
        json!([
            {"expect": "textDocument/hover"},
            {"expect": "$/cancelRequest"},
            {"expect": "shutdown"},
            {"reply": null},
            {"expect": "exit"},
            {"exit": 0}
        ]),
    );

    let (client, rx) = Client::spawn(&cmd, json!({})).unwrap();
    let pending = client.request::<HoverRequest>(hover_params());
    drop(pending);

    block_on(client.request::<Shutdown>(())).unwrap();
    client.notify::<Exit>(()).unwrap();
    let _ = block_on(rx.recv());

    let logged = read_log(&log_path);
    let hover_id = logged
        .iter()
        .find(|m| m.get("method").and_then(|v| v.as_str()) == Some("textDocument/hover"))
        .expect("hover logged")["id"]
        .clone();
    let cancel = logged
        .iter()
        .find(|m| m.get("method").and_then(|v| v.as_str()) == Some("$/cancelRequest"))
        .expect("cancel logged");
    assert_eq!(cancel["params"]["id"], hover_id);
}

#[test]
fn stderr_lines_arrive_and_exit_gives_exited_and_fails_pending_requests() {
    let dir = tempfile::tempdir().unwrap();
    let (cmd, _log) = fake_cmd(
        dir.path(),
        json!([
            {"expect": "textDocument/hover"},
            {"stderr": "line one"},
            {"stderr": "line two"},
            {"exit": 42}
        ]),
    );

    let (client, rx) = Client::spawn(&cmd, json!({})).unwrap();
    let pending = client.request::<HoverRequest>(hover_params());

    let err = block_on(pending).unwrap_err();
    assert_eq!(
        err,
        RpcError {
            code: -32099,
            message: "server exited".to_string(),
        }
    );

    let mut stderr = Vec::new();
    let mut exit_code = None;
    while let Ok(msg) = block_on(rx.recv()) {
        match msg {
            Incoming::Stderr(line) => stderr.push(line),
            Incoming::Exited(code) => {
                exit_code = Some(code);
                break;
            }
            other => panic!("unexpected incoming: {other:?}"),
        }
    }
    assert_eq!(stderr, vec!["line one", "line two"]);
    assert_eq!(exit_code, Some(Some(42)));
}

#[test]
fn completion_is_plain_text_with_documentation_resolved_later() {
    let item = capabilities().text_document.unwrap().completion.unwrap().completion_item.unwrap();
    assert_eq!(item.snippet_support, Some(false));
    assert_eq!(item.documentation_format, Some(vec![lsp_types::MarkupKind::Markdown, lsp_types::MarkupKind::PlainText]));
    assert_eq!(item.resolve_support.unwrap().properties, ["documentation", "detail"]);
}

#[test]
fn signature_help_takes_markdown_offsets_and_per_signature_active_parameter() {
    let help = capabilities().text_document.unwrap().signature_help.unwrap();
    let info = help.signature_information.unwrap();
    assert_eq!(info.documentation_format, Some(vec![lsp_types::MarkupKind::Markdown, lsp_types::MarkupKind::PlainText]));
    assert_eq!(info.parameter_information.unwrap().label_offset_support, Some(true));
    assert_eq!(info.active_parameter_support, Some(true));
    assert_eq!(help.context_support, Some(true));
}

#[test]
fn rename_asks_for_prepare_support() {
    let rename = capabilities().text_document.unwrap().rename.unwrap();
    assert_eq!(rename.prepare_support, Some(true));
}
