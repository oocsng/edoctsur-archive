use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::io::{self, BufRead, BufReader};
use std::marker::PhantomData;
use std::pin::Pin;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::thread;
use std::time::Duration;

use lsp_types::{
    ApplyWorkspaceEditParams, ClientCapabilities, CodeActionCapabilityResolveSupport,
    CodeActionClientCapabilities, CodeActionKind, CodeActionKindLiteralSupport,
    CodeActionLiteralSupport, CompletionClientCapabilities, CompletionItemCapability,
    CompletionItemCapabilityResolveSupport, DiagnosticTag, DynamicRegistrationClientCapabilities, GotoCapability, HoverClientCapabilities, MarkupKind,
    ParameterInformationSettings, PublishDiagnosticsClientCapabilities, RenameClientCapabilities,
    SemanticTokenModifier, SemanticTokenType, SemanticTokensClientCapabilities,
    SemanticTokensClientCapabilitiesRequests, SemanticTokensFullOptions,
    SignatureHelpClientCapabilities, SignatureInformationSettings, TagSupport,
    TextDocumentClientCapabilities, TokenFormat, WindowClientCapabilities,
    WorkspaceClientCapabilities, WorkspaceEditClientCapabilities,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::servers::ServerCommand;
use crate::transport::{read_message, write_message};

const SERVER_EXITED_CODE: i64 = -32099;
const METHOD_NOT_FOUND_CODE: i64 = -32601;
const INVALID_PARAMS_CODE: i64 = -32602;
const INTERNAL_ERROR_CODE: i64 = -32603;

type PendingMap = Mutex<HashMap<i64, async_channel::Sender<Result<Value, RpcError>>>>;
type ResponseFuture = Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    fn server_exited() -> Self {
        Self {
            code: SERVER_EXITED_CODE,
            message: "server exited".to_string(),
        }
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RPC error {}: {}", self.code, self.message)
    }
}

impl std::error::Error for RpcError {}

#[derive(Debug)]
pub enum Incoming {
    Notification {
        method: String,
        params: Value,
    },
    ApplyEdit {
        id: Value,
        params: ApplyWorkspaceEditParams,
    },
    Stderr(String),
    Exited(Option<i32>),
}

pub struct Pending<T> {
    id: i64,
    completed: bool,
    fut: ResponseFuture,
    pending: Arc<PendingMap>,
    writer: Arc<Mutex<ChildStdin>>,
    _marker: PhantomData<fn() -> T>,
}

impl<T: DeserializeOwned> Future for Pending<T> {
    type Output = Result<T, RpcError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match self.fut.as_mut().poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(received) => {
                self.completed = true;
                let res = match received {
                    Ok(val) => serde_json::from_value(val).map_err(|e| RpcError {
                        code: INTERNAL_ERROR_CODE,
                        message: format!("invalid response: {e}"),
                    }),
                    Err(err) => Err(err),
                };
                Poll::Ready(res)
            }
        }
    }
}

impl<T> Drop for Pending<T> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let still_pending = self.pending.lock().unwrap().remove(&self.id).is_some();
        if still_pending {
            let cancel = json!({
                "jsonrpc": "2.0",
                "method": "$/cancelRequest",
                "params": { "id": self.id },
            });
            let _ = write_to_stdin(&self.writer, &cancel);
        }
    }
}

pub struct Client {
    next_id: AtomicI64,
    writer: Arc<Mutex<ChildStdin>>,
    pending: Arc<PendingMap>,
    child: Arc<Mutex<Child>>,
}

impl Client {
    pub fn spawn(
        cmd: &ServerCommand,
        settings: Value,
    ) -> io::Result<(Client, async_channel::Receiver<Incoming>)> {
        let mut command = Command::new(&cmd.program);
        command
            .args(&cmd.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = command.spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");

        let writer = Arc::new(Mutex::new(stdin));
        let pending: Arc<PendingMap> = Arc::new(Mutex::new(HashMap::new()));
        let child = Arc::new(Mutex::new(child));
        let (incoming_tx, incoming_rx) = async_channel::unbounded();

        let stderr_tx = incoming_tx.clone();
        let stderr_thread = thread::Builder::new()
            .name("lsp-stderr".into())
            .spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines() {
                    match line {
                        Ok(text) => {
                            let _ = stderr_tx.send_blocking(Incoming::Stderr(text));
                        }
                        Err(_) => break,
                    }
                }
            })?;

        let stdout_writer = Arc::clone(&writer);
        let stdout_pending = Arc::clone(&pending);
        let stdout_child = Arc::clone(&child);
        thread::Builder::new()
            .name("lsp-stdout".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                while let Ok(Some(msg)) = read_message(&mut reader) {
                    dispatch_incoming(
                        msg,
                        &settings,
                        &stdout_writer,
                        &stdout_pending,
                        &incoming_tx,
                    );
                }

                for (_, tx) in stdout_pending.lock().unwrap().drain() {
                    let _ = tx.send_blocking(Err(RpcError::server_exited()));
                }

                // Drain stderr before reporting exit so callers see every stderr line first.
                let _ = stderr_thread.join();

                // Release the child mutex between try_wait polls so Client::kill never blocks.
                let code = loop {
                    let status = stdout_child.lock().unwrap().try_wait();
                    match status {
                        Ok(Some(exit)) => break exit.code(),
                        Ok(None) => thread::sleep(Duration::from_millis(5)),
                        Err(_) => break None,
                    }
                };
                let _ = incoming_tx.send_blocking(Incoming::Exited(code));
            })?;

        Ok((
            Client {
                next_id: AtomicI64::new(1),
                writer,
                pending,
                child,
            },
            incoming_rx,
        ))
    }

    pub fn request<R: lsp_types::request::Request>(&self, params: R::Params) -> Pending<R::Result> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = async_channel::bounded(1);

        let params_val = match serde_json::to_value(params) {
            Ok(v) => v,
            Err(e) => {
                let _ = tx.send_blocking(Err(RpcError {
                    code: INTERNAL_ERROR_CODE,
                    message: format!("failed to serialize params: {e}"),
                }));
                return Pending {
                    id,
                    completed: true,
                    fut: Box::pin(async move {
                        rx.recv().await.unwrap_or_else(|_| Err(RpcError::server_exited()))
                    }),
                    pending: Arc::clone(&self.pending),
                    writer: Arc::clone(&self.writer),
                    _marker: PhantomData,
                };
            }
        };

        self.pending.lock().unwrap().insert(id, tx);
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": R::METHOD,
            "params": params_val,
        });

        let mut completed = false;
        if write_to_stdin(&self.writer, &msg).is_err() {
            if let Some(tx) = self.pending.lock().unwrap().remove(&id) {
                let _ = tx.send_blocking(Err(RpcError::server_exited()));
            }
            completed = true;
        }

        Pending {
            id,
            completed,
            fut: Box::pin(async move {
                rx.recv().await.unwrap_or_else(|_| Err(RpcError::server_exited()))
            }),
            pending: Arc::clone(&self.pending),
            writer: Arc::clone(&self.writer),
            _marker: PhantomData,
        }
    }

    pub fn notify<N: lsp_types::notification::Notification>(
        &self,
        params: N::Params,
    ) -> io::Result<()> {
        let params_val = serde_json::to_value(params)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let msg = json!({
            "jsonrpc": "2.0",
            "method": N::METHOD,
            "params": params_val,
        });
        write_to_stdin(&self.writer, &msg)
    }

    pub fn respond(&self, id: Value, result: Result<Value, RpcError>) -> io::Result<()> {
        send_response(&self.writer, id, result)
    }

    pub fn kill(&self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

pub fn capabilities() -> ClientCapabilities {
    let goto = GotoCapability {
        dynamic_registration: Some(false),
        link_support: Some(true),
    };
    ClientCapabilities {
        workspace: Some(WorkspaceClientCapabilities {
            apply_edit: Some(true),
            configuration: Some(true),
            workspace_edit: Some(WorkspaceEditClientCapabilities {
                document_changes: Some(true),
                resource_operations: Some(Vec::new()),
                ..Default::default()
            }),
            execute_command: Some(DynamicRegistrationClientCapabilities {
                dynamic_registration: Some(false),
            }),
            ..Default::default()
        }),
        window: Some(WindowClientCapabilities {
            work_done_progress: Some(true),
            ..Default::default()
        }),
        text_document: Some(TextDocumentClientCapabilities {
            publish_diagnostics: Some(PublishDiagnosticsClientCapabilities {
                related_information: Some(true),
                tag_support: Some(TagSupport {
                    value_set: vec![DiagnosticTag::UNNECESSARY, DiagnosticTag::DEPRECATED],
                }),
                ..Default::default()
            }),
            hover: Some(HoverClientCapabilities {
                dynamic_registration: Some(false),
                content_format: Some(vec![MarkupKind::Markdown, MarkupKind::PlainText]),
            }),
            formatting: Some(DynamicRegistrationClientCapabilities {
                dynamic_registration: Some(false),
            }),
            document_highlight: Some(DynamicRegistrationClientCapabilities {
                dynamic_registration: Some(false),
            }),
            completion: Some(CompletionClientCapabilities {
                dynamic_registration: Some(false),
                completion_item: Some(CompletionItemCapability {
                    snippet_support: Some(false),
                    documentation_format: Some(vec![MarkupKind::Markdown, MarkupKind::PlainText]),
                    resolve_support: Some(CompletionItemCapabilityResolveSupport {
                        properties: vec!["documentation".into(), "detail".into()],
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            signature_help: Some(SignatureHelpClientCapabilities {
                dynamic_registration: Some(false),
                signature_information: Some(SignatureInformationSettings {
                    documentation_format: Some(vec![MarkupKind::Markdown, MarkupKind::PlainText]),
                    parameter_information: Some(ParameterInformationSettings { label_offset_support: Some(true) }),
                    active_parameter_support: Some(true),
                }),
                context_support: Some(true),
            }),
            rename: Some(RenameClientCapabilities { dynamic_registration: Some(false), prepare_support: Some(true), ..Default::default() }),
            code_action: Some(CodeActionClientCapabilities {
                dynamic_registration: Some(false),
                code_action_literal_support: Some(CodeActionLiteralSupport {
                    code_action_kind: CodeActionKindLiteralSupport {
                        value_set: vec![
                            CodeActionKind::EMPTY.as_str().into(),
                            CodeActionKind::QUICKFIX.as_str().into(),
                            CodeActionKind::REFACTOR.as_str().into(),
                            CodeActionKind::REFACTOR_EXTRACT.as_str().into(),
                            CodeActionKind::REFACTOR_INLINE.as_str().into(),
                            CodeActionKind::REFACTOR_REWRITE.as_str().into(),
                            CodeActionKind::SOURCE.as_str().into(),
                            CodeActionKind::SOURCE_ORGANIZE_IMPORTS.as_str().into(),
                            CodeActionKind::SOURCE_FIX_ALL.as_str().into(),
                        ],
                    },
                }),
                is_preferred_support: Some(true),
                data_support: Some(true),
                resolve_support: Some(CodeActionCapabilityResolveSupport {
                    properties: vec!["edit".into()],
                }),
                ..Default::default()
            }),
            definition: Some(goto),
            implementation: Some(goto),
            type_definition: Some(goto),
            references: Some(DynamicRegistrationClientCapabilities {
                dynamic_registration: Some(false),
            }),
            semantic_tokens: Some(SemanticTokensClientCapabilities {
                dynamic_registration: Some(false),
                requests: SemanticTokensClientCapabilitiesRequests {
                    range: Some(false),
                    full: Some(SemanticTokensFullOptions::Bool(true)),
                },
                token_types: vec![
                    SemanticTokenType::NAMESPACE,
                    SemanticTokenType::TYPE,
                    SemanticTokenType::CLASS,
                    SemanticTokenType::ENUM,
                    SemanticTokenType::INTERFACE,
                    SemanticTokenType::STRUCT,
                    SemanticTokenType::TYPE_PARAMETER,
                    SemanticTokenType::PARAMETER,
                    SemanticTokenType::VARIABLE,
                    SemanticTokenType::PROPERTY,
                    SemanticTokenType::ENUM_MEMBER,
                    SemanticTokenType::EVENT,
                    SemanticTokenType::FUNCTION,
                    SemanticTokenType::METHOD,
                    SemanticTokenType::MACRO,
                    SemanticTokenType::KEYWORD,
                    SemanticTokenType::MODIFIER,
                    SemanticTokenType::COMMENT,
                    SemanticTokenType::STRING,
                    SemanticTokenType::NUMBER,
                    SemanticTokenType::REGEXP,
                    SemanticTokenType::OPERATOR,
                    SemanticTokenType::DECORATOR,
                ],
                token_modifiers: vec![
                    SemanticTokenModifier::DECLARATION,
                    SemanticTokenModifier::DEFINITION,
                    SemanticTokenModifier::READONLY,
                    SemanticTokenModifier::STATIC,
                    SemanticTokenModifier::DEPRECATED,
                    SemanticTokenModifier::ABSTRACT,
                    SemanticTokenModifier::ASYNC,
                    SemanticTokenModifier::MODIFICATION,
                    SemanticTokenModifier::DOCUMENTATION,
                    SemanticTokenModifier::DEFAULT_LIBRARY,
                ],
                formats: vec![TokenFormat::RELATIVE],
                overlapping_token_support: Some(false),
                multiline_token_support: Some(false),
                server_cancel_support: Some(false),
                augments_syntax_tokens: Some(true),
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn write_to_stdin(writer: &Mutex<ChildStdin>, msg: &Value) -> io::Result<()> {
    let mut guard = writer.lock().unwrap();
    write_message(&mut *guard, msg)
}

fn send_response(
    writer: &Mutex<ChildStdin>,
    id: Value,
    result: Result<Value, RpcError>,
) -> io::Result<()> {
    let msg = match result {
        Ok(val) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": val,
        }),
        Err(err) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": err.code,
                "message": err.message,
            },
        }),
    };
    write_to_stdin(writer, &msg)
}

fn dispatch_incoming(
    msg: Value,
    settings: &Value,
    writer: &Mutex<ChildStdin>,
    pending: &PendingMap,
    incoming_tx: &async_channel::Sender<Incoming>,
) {
    let method = msg.get("method").and_then(|v| v.as_str());
    let id = msg.get("id").cloned();

    match (id, method) {
        (Some(id), Some(method)) => {
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            handle_server_request(id, method, params, settings, writer, incoming_tx);
        }
        (None, Some(method)) => {
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            let _ = incoming_tx.send_blocking(Incoming::Notification {
                method: method.to_string(),
                params,
            });
        }
        (Some(id), None) => {
            if let Some(req_id) = id.as_i64()
                && let Some(tx) = pending.lock().unwrap().remove(&req_id)
            {
                let reply = if let Some(err) = msg.get("error").filter(|v| !v.is_null()) {
                    let code = err
                        .get("code")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(INTERNAL_ERROR_CODE);
                    let message = err
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    Err(RpcError { code, message })
                } else {
                    Ok(msg.get("result").cloned().unwrap_or(Value::Null))
                };
                let _ = tx.send_blocking(reply);
            }
        }
        (None, None) => {}
    }
}

fn handle_server_request(
    id: Value,
    method: &str,
    params: Value,
    settings: &Value,
    writer: &Mutex<ChildStdin>,
    incoming_tx: &async_channel::Sender<Incoming>,
) {
    match method {
        "workspace/applyEdit" => match serde_json::from_value::<ApplyWorkspaceEditParams>(params) {
            Ok(edit_params) => {
                let _ = incoming_tx.send_blocking(Incoming::ApplyEdit {
                    id,
                    params: edit_params,
                });
            }
            Err(e) => {
                let _ = send_response(
                    writer,
                    id,
                    Err(RpcError {
                        code: INVALID_PARAMS_CODE,
                        message: format!("invalid params: {e}"),
                    }),
                );
            }
        },
        "workspace/configuration" => {
            let results = params
                .get("items")
                .and_then(|v| v.as_array())
                .map(|items| {
                    items
                        .iter()
                        .map(|item| {
                            let section = item.get("section").and_then(|v| v.as_str());
                            configuration_section(settings, section)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let _ = send_response(writer, id, Ok(Value::Array(results)));
        }
        "window/workDoneProgress/create"
        | "client/registerCapability"
        | "client/unregisterCapability"
        | "window/showMessageRequest" => {
            let _ = send_response(writer, id, Ok(Value::Null));
        }
        _ => {
            let _ = send_response(
                writer,
                id,
                Err(RpcError {
                    code: METHOD_NOT_FOUND_CODE,
                    message: format!("method not found: {method}"),
                }),
            );
        }
    }
}

fn insert_nested(map: &mut Map<String, Value>, path: &str, value: Value) {
    match path.split_once('.') {
        Some((head, rest)) => {
            let entry = map
                .entry(head.to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if !entry.is_object() {
                *entry = Value::Object(Map::new());
            }
            if let Some(sub) = entry.as_object_mut() {
                insert_nested(sub, rest, value);
            }
        }
        None => {
            map.insert(path.to_string(), value);
        }
    }
}

fn configuration_section(settings: &Value, section: Option<&str>) -> Value {
    let Some(section) = section.filter(|s| !s.is_empty()) else {
        return settings.clone();
    };
    let Some(obj) = settings.as_object() else {
        return Value::Null;
    };

    let prefix = format!("{section}.");
    let mut nested = Map::new();
    let mut found_prefixed = false;

    if let Some(direct) = obj.get(section) {
        if let Some(direct_obj) = direct.as_object() {
            nested = direct_obj.clone();
            found_prefixed = true;
        } else {
            return direct.clone();
        }
    }

    for (key, val) in obj {
        if let Some(rest) = key.strip_prefix(&prefix) {
            insert_nested(&mut nested, rest, val.clone());
            found_prefixed = true;
        }
    }

    if found_prefixed {
        Value::Object(nested)
    } else {
        Value::Null
    }
}
