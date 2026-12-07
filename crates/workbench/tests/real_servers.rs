use std::future::Future;
use std::path::Path;
use std::pin::pin;
use std::process::{Command, Stdio};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use edoctsur_lsp::client::RpcError;
use edoctsur_lsp::edits::to_buffer_edits;
use edoctsur_lsp::servers::{ServerCommand, for_language, resolve};
use edoctsur_lsp::uri::path_to_uri;
use edoctsur_syntax::semantic::decode as decode_semantic_tokens;
use edoctsur_text::Buffer;
use edoctsur_workbench::lsp::LanguageServers;
use gpui::{AppContext, TestAppContext};
use lsp_types::request::{
    CodeActionRequest, Completion, Formatting, GotoDefinition, HoverRequest,
    PrepareRenameRequest, References, Rename, SemanticTokensFullRequest, SignatureHelpRequest,
};
use lsp_types::{
    CodeActionContext, CodeActionOrCommand, CodeActionParams, CompletionContext, CompletionParams,
    CompletionResponse, CompletionTriggerKind, DiagnosticSeverity, DocumentFormattingParams,
    FormattingOptions, GotoDefinitionParams, GotoDefinitionResponse, HoverContents, HoverParams,
    PartialResultParams, Position, PrepareRenameResponse, Range, ReferenceContext,
    ReferenceParams, RenameParams, SemanticTokensParams, SemanticTokensResult,
    SemanticTokensServerCapabilities, SignatureHelpParams, TextDocumentIdentifier,
    TextDocumentPositionParams, WorkDoneProgressParams,
};
use serde_json::json;

const TIMEOUT: Duration = Duration::from_secs(30);

fn resolve_runnable(language_id: &str, probe_args: &[&str]) -> Option<ServerCommand> {
    let spec = for_language(language_id)?;
    let path = std::env::var_os("PATH");
    let pathext = std::env::var_os("PATHEXT");
    let cmd = resolve(spec, &json!({}), path.as_deref(), pathext.as_deref())?;

    let mut probe = Command::new(&cmd.program);
    probe
        .args(probe_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        probe.creation_flags(CREATE_NO_WINDOW);
    }

    // An empty probe means "on PATH is enough": basedpyright-langserver has no --version and exits non-zero without --stdio.
    let ok = probe_args.is_empty() || probe.status().is_ok_and(|s| s.success());
    ok.then_some(cmd)
}

fn wait_until(
    cx: &mut TestAppContext,
    timeout: Duration,
    label: &str,
    mut pred: impl FnMut(&mut TestAppContext) -> bool,
) {
    let deadline = Instant::now() + timeout;
    loop {
        cx.run_until_parked();
        if pred(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {label}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn await_response<T>(
    cx: &mut TestAppContext,
    fut: impl Future<Output = Result<T, RpcError>>,
    timeout: Duration,
    label: &str,
) -> Result<T, RpcError> {
    let mut fut = pin!(fut);
    let waker = Waker::noop();
    let mut task_cx = Context::from_waker(waker);
    let deadline = Instant::now() + timeout;
    loop {
        cx.run_until_parked();
        if let Poll::Ready(res) = fut.as_mut().poll(&mut task_cx) {
            return res;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {label}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn td_pos(path: &Path, line: u32, character: u32) -> TextDocumentPositionParams {
    TextDocumentPositionParams {
        text_document: TextDocumentIdentifier {
            uri: path_to_uri(path),
        },
        position: Position::new(line, character),
    }
}

#[gpui::test]
#[ignore]
fn rust_analyzer_diagnostics_and_hover(cx: &mut TestAppContext) {
    if resolve_runnable("rust", &["--version"]).is_none() {
        eprintln!("skipping rust_analyzer_diagnostics_and_hover: rust-analyzer not available on PATH");
        return;
    }

    cx.background_executor.allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let src_dir = dir.path().join("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"smoke\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    let main_rs = src_dir.join("main.rs");
    let source = "fn greet() -> i32 { 42 }\nfn main() {\n    let x: i32 = greet();\n    let _y: &str = x;\n}\n";
    std::fs::write(&main_rs, source).unwrap();

    let servers = cx.new(|_| {
        let mut s = LanguageServers::new(json!({}));
        s.set_folder(Some(dir.path().to_path_buf()));
        s
    });
    let doc = servers
        .update(cx, |s, cx| s.open(&main_rs, "rust", source.to_string(), cx))
        .expect("open rust file");

    wait_until(cx, TIMEOUT, "rust-analyzer ready", |cx| {
        servers.read_with(cx, |s, _| s.server_for(doc).is_some())
    });

    wait_until(cx, Duration::from_secs(60), "rust-analyzer diagnostics", |cx| {
        servers.read_with(cx, |s, _| {
            s.diagnostics()
                .for_path(&main_rs)
                .iter()
                .any(|d| d.severity == Some(DiagnosticSeverity::ERROR))
        })
    });

    let (client, _, _) = servers.read_with(cx, |s, _| s.server_for(doc).unwrap());
    let hover = await_response(
        cx,
        client.request::<HoverRequest>(HoverParams {
            text_document_position_params: td_pos(&main_rs, 2, 18),
            work_done_progress_params: WorkDoneProgressParams::default(),
        }),
        TIMEOUT,
        "rust-analyzer hover",
    )
    .expect("hover request succeeds")
    .expect("hover on greet() returns content");

    let text = match hover.contents {
        HoverContents::Markup(m) => m.value,
        HoverContents::Scalar(s) => format!("{s:?}"),
        HoverContents::Array(a) => format!("{a:?}"),
    };
    assert!(text.contains("greet"), "expected greet in hover, got: {text}");

    let fut = servers.update(cx, |s, _| s.shutdown());
    futures::executor::block_on(fut);
}

#[gpui::test]
#[ignore]
fn clangd_diagnostics(cx: &mut TestAppContext) {
    if resolve_runnable("c", &["--version"]).is_none() {
        eprintln!("skipping clangd_diagnostics: clangd not available on PATH");
        return;
    }

    cx.background_executor.allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let main_c = dir.path().join("main.c");
    let source = "int main(void) {\n    return undeclared_symbol;\n}\n";
    std::fs::write(&main_c, source).unwrap();

    let servers = cx.new(|_| {
        let mut s = LanguageServers::new(json!({}));
        s.set_folder(Some(dir.path().to_path_buf()));
        s
    });
    let doc = servers
        .update(cx, |s, cx| s.open(&main_c, "c", source.to_string(), cx))
        .expect("open C file");

    wait_until(cx, TIMEOUT, "clangd ready", |cx| {
        servers.read_with(cx, |s, _| s.server_for(doc).is_some())
    });

    wait_until(cx, TIMEOUT, "clangd diagnostics", |cx| {
        servers.read_with(cx, |s, _| {
            s.diagnostics()
                .for_path(&main_c)
                .iter()
                .any(|d| d.severity == Some(DiagnosticSeverity::ERROR))
        })
    });

    let diags = servers.read_with(cx, |s, _| s.diagnostics().for_path(&main_c).to_vec());
    assert!(
        diags
            .iter()
            .any(|d| d.severity == Some(DiagnosticSeverity::ERROR)),
        "expected at least one error diagnostic, got: {diags:?}"
    );

    let fut = servers.update(cx, |s, _| s.shutdown());
    futures::executor::block_on(fut);
}

#[gpui::test]
#[ignore]
fn clangd_features(cx: &mut TestAppContext) {
    if resolve_runnable("c", &["--version"]).is_none() {
        eprintln!("skipping clangd_features: clangd not available on PATH");
        return;
    }

    cx.background_executor.allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let main_c = dir.path().join("main.c");
    // Unformatted spacing on line 0 exercises formatting; typo `total_su` on line 3 exercises diagnostics + quick fix.
    let source = concat!(
        "int add_nums(int a,int b) { return a+b; }\n",
        "int main(void) {\n",
        "    int total_sum = add_nums(1, 2);\n",
        "    return total_su;\n",
        "}\n",
    );
    std::fs::write(&main_c, source).unwrap();

    let servers = cx.new(|_| {
        let mut s = LanguageServers::new(json!({}));
        s.set_folder(Some(dir.path().to_path_buf()));
        s
    });
    let doc = servers
        .update(cx, |s, cx| s.open(&main_c, "c", source.to_string(), cx))
        .expect("open C file");

    wait_until(cx, TIMEOUT, "clangd ready", |cx| {
        servers.read_with(cx, |s, _| s.server_for(doc).is_some())
    });

    // 1. Diagnostics
    wait_until(cx, TIMEOUT, "clangd diagnostics", |cx| {
        servers.read_with(cx, |s, _| {
            s.diagnostics()
                .for_path(&main_c)
                .iter()
                .any(|d| d.severity == Some(DiagnosticSeverity::ERROR))
        })
    });

    let (client, caps, _) = servers.read_with(cx, |s, _| s.server_for(doc).unwrap());

    // 2. Hover on `add_nums` at line 2, col 22
    let hover = await_response(
        cx,
        client.request::<HoverRequest>(HoverParams {
            text_document_position_params: td_pos(&main_c, 2, 22),
            work_done_progress_params: WorkDoneProgressParams::default(),
        }),
        TIMEOUT,
        "clangd hover",
    )
    .expect("hover succeeds")
    .expect("hover returns content");
    let hover_text = match hover.contents {
        HoverContents::Markup(m) => m.value,
        HoverContents::Scalar(s) => format!("{s:?}"),
        HoverContents::Array(a) => format!("{a:?}"),
    };
    assert!(
        hover_text.contains("add_nums"),
        "expected add_nums in hover, got: {hover_text}"
    );

    // 3. Go to definition from call `add_nums(1, 2)` to line 0
    let def = await_response(
        cx,
        client.request::<GotoDefinition>(GotoDefinitionParams {
            text_document_position_params: td_pos(&main_c, 2, 22),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        }),
        TIMEOUT,
        "clangd definition",
    )
    .expect("definition succeeds")
    .expect("definition returns location");
    let def_line = match def {
        GotoDefinitionResponse::Scalar(loc) => loc.range.start.line,
        GotoDefinitionResponse::Array(locs) => locs[0].range.start.line,
        GotoDefinitionResponse::Link(links) => links[0].target_selection_range.start.line,
    };
    assert_eq!(def_line, 0, "expected definition on line 0");

    // 4. References on `add_nums` at line 0, col 5
    let refs = await_response(
        cx,
        client.request::<References>(ReferenceParams {
            text_document_position: td_pos(&main_c, 0, 5),
            context: ReferenceContext {
                include_declaration: true,
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        }),
        TIMEOUT,
        "clangd references",
    )
    .expect("references succeeds")
    .expect("references returns locations");
    assert!(
        refs.len() >= 2,
        "expected at least 2 references (decl + call), got: {refs:?}"
    );

    // 5. Formatting + edoctsur_lsp::edits::to_buffer_edits validation
    let edits = await_response(
        cx,
        client.request::<Formatting>(DocumentFormattingParams {
            text_document: TextDocumentIdentifier {
                uri: path_to_uri(&main_c),
            },
            options: FormattingOptions {
                tab_size: 4,
                insert_spaces: true,
                ..Default::default()
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
        }),
        TIMEOUT,
        "clangd formatting",
    )
    .expect("formatting succeeds")
    .expect("formatting returns edits");
    assert!(!edits.is_empty(), "expected non-empty formatting edits");
    let mut buf = Buffer::from_bytes(source.as_bytes()).unwrap();
    let buf_edits = to_buffer_edits(&buf, &edits).expect("server edits convert cleanly");
    buf.apply(&buf_edits, false);
    assert_ne!(
        String::from_utf8(buf.to_bytes()).unwrap(),
        source,
        "formatting should change buffer text"
    );

    // 6. Completion after `add_` at line 2, col 24
    let comp = await_response(
        cx,
        client.request::<Completion>(CompletionParams {
            text_document_position: td_pos(&main_c, 2, 24),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            context: Some(CompletionContext {
                trigger_kind: CompletionTriggerKind::INVOKED,
                trigger_character: None,
            }),
        }),
        TIMEOUT,
        "clangd completion",
    )
    .expect("completion succeeds")
    .expect("completion returns items");
    let comp_items = match comp {
        CompletionResponse::Array(items) => items,
        CompletionResponse::List(list) => list.items,
    };
    assert!(
        comp_items.iter().any(|i| i.label.contains("add_nums")),
        "expected add_nums in completion, got: {:?}",
        comp_items.iter().map(|i| &i.label).collect::<Vec<_>>()
    );

    // 7. Signature help inside `add_nums(1, 2)` at line 2, col 30
    let sig = await_response(
        cx,
        client.request::<SignatureHelpRequest>(SignatureHelpParams {
            text_document_position_params: td_pos(&main_c, 2, 30),
            work_done_progress_params: WorkDoneProgressParams::default(),
            context: None,
        }),
        TIMEOUT,
        "clangd signatureHelp",
    )
    .expect("signatureHelp succeeds")
    .expect("signatureHelp returns signatures");
    assert!(
        !sig.signatures.is_empty() && sig.signatures[0].label.contains("add_nums"),
        "expected add_nums signature, got: {sig:?}"
    );

    // 8. Prepare rename + rename `add_nums` -> `sum_nums`
    let prep = await_response(
        cx,
        client.request::<PrepareRenameRequest>(td_pos(&main_c, 0, 5)),
        TIMEOUT,
        "clangd prepareRename",
    )
    .expect("prepareRename succeeds")
    .expect("prepareRename returns range");
    let prep_range = match prep {
        PrepareRenameResponse::Range(r) => r,
        PrepareRenameResponse::RangeWithPlaceholder { range, .. } => range,
        PrepareRenameResponse::DefaultBehavior { .. } => Range::default(),
    };
    assert_eq!(prep_range.start.line, 0);

    let renamed = await_response(
        cx,
        client.request::<Rename>(RenameParams {
            text_document_position: td_pos(&main_c, 0, 5),
            new_name: "sum_nums".to_string(),
            work_done_progress_params: WorkDoneProgressParams::default(),
        }),
        TIMEOUT,
        "clangd rename",
    )
    .expect("rename succeeds")
    .expect("rename returns workspace edit");
    let edit_count = renamed
        .changes
        .as_ref()
        .map(|m| m.values().map(Vec::len).sum::<usize>())
        .unwrap_or(0);
    assert!(
        edit_count >= 2,
        "expected at least 2 rename edits, got: {renamed:?}"
    );

    // 9. Code actions on the typo diagnostic (`total_su` -> `total_sum`) at line 3
    let line3_diags: Vec<_> = servers.read_with(cx, |s, _| {
        s.diagnostics()
            .for_path(&main_c)
            .iter()
            .filter(|d| d.range.start.line == 3)
            .cloned()
            .collect()
    });
    let action_range = line3_diags
        .first()
        .map(|d| d.range)
        .unwrap_or_else(|| Range::new(Position::new(3, 11), Position::new(3, 19)));
    let actions = await_response(
        cx,
        client.request::<CodeActionRequest>(CodeActionParams {
            text_document: TextDocumentIdentifier {
                uri: path_to_uri(&main_c),
            },
            range: action_range,
            context: CodeActionContext {
                diagnostics: line3_diags.clone(),
                only: None,
                trigger_kind: None,
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        }),
        TIMEOUT,
        "clangd codeAction",
    )
    .expect("codeAction succeeds")
    .unwrap_or_default();
    assert!(
        actions.iter().any(|a| matches!(a, CodeActionOrCommand::CodeAction(_))),
        "expected at least one code action from clangd for {line3_diags:?}, got: {actions:?}"
    );

    // 10. Semantic tokens full + decode
    let legend = match caps.semantic_tokens_provider {
        Some(SemanticTokensServerCapabilities::SemanticTokensOptions(opts)) => opts.legend,
        Some(SemanticTokensServerCapabilities::SemanticTokensRegistrationOptions(opts)) => {
            opts.semantic_tokens_options.legend
        }
        None => panic!("expected clangd to advertise semanticTokensProvider"),
    };
    let sem = await_response(
        cx,
        client.request::<SemanticTokensFullRequest>(SemanticTokensParams {
            text_document: TextDocumentIdentifier {
                uri: path_to_uri(&main_c),
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        }),
        TIMEOUT,
        "clangd semanticTokens/full",
    )
    .expect("semanticTokens/full succeeds")
    .expect("semanticTokens/full returns tokens");
    let data = match sem {
        SemanticTokensResult::Tokens(t) => t.data,
        SemanticTokensResult::Partial(p) => p.data,
    };
    let raw: Vec<u32> = data
        .into_iter()
        .flat_map(|t| {
            [
                t.delta_line,
                t.delta_start,
                t.length,
                t.token_type,
                t.token_modifiers_bitset,
            ]
        })
        .collect();
    let decoded = decode_semantic_tokens(&raw, &legend);
    assert!(
        decoded.iter().any(|(_, _, _, ty, _)| ty == "function"),
        "expected a decoded function semantic token, got: {decoded:?}"
    );

    let fut = servers.update(cx, |s, _| s.shutdown());
    futures::executor::block_on(fut);
}

#[gpui::test]
#[ignore]
fn gopls_definition(cx: &mut TestAppContext) {
    if resolve_runnable("go", &["version"]).is_none() {
        eprintln!("skipping gopls_definition: gopls not available on PATH");
        return;
    }

    cx.background_executor.allow_parking();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("go.mod"), "module smoke\n\ngo 1.21\n").unwrap();
    let main_go = dir.path().join("main.go");
    let source = "package main\n\nfunc helper() int {\n\treturn 42\n}\n\nfunc main() {\n\t_ = helper()\n}\n";
    std::fs::write(&main_go, source).unwrap();

    let servers = cx.new(|_| {
        let mut s = LanguageServers::new(json!({}));
        s.set_folder(Some(dir.path().to_path_buf()));
        s
    });
    let doc = servers
        .update(cx, |s, cx| s.open(&main_go, "go", source.to_string(), cx))
        .expect("open Go file");

    wait_until(cx, TIMEOUT, "gopls ready", |cx| {
        servers.read_with(cx, |s, _| s.server_for(doc).is_some())
    });

    let (client, _, _) = servers.read_with(cx, |s, _| s.server_for(doc).unwrap());
    let def = await_response(
        cx,
        client.request::<GotoDefinition>(GotoDefinitionParams {
            text_document_position_params: td_pos(&main_go, 7, 6),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        }),
        TIMEOUT,
        "gopls definition",
    )
    .expect("gopls definition succeeds")
    .expect("gopls definition returns location");

    let line = match def {
        GotoDefinitionResponse::Scalar(loc) => loc.range.start.line,
        GotoDefinitionResponse::Array(locs) => locs[0].range.start.line,
        GotoDefinitionResponse::Link(links) => links[0].target_selection_range.start.line,
    };
    assert_eq!(line, 2, "expected helper() definition on line 2");

    let fut = servers.update(cx, |s, _| s.shutdown());
    futures::executor::block_on(fut);
}

#[gpui::test]
#[ignore]
fn basedpyright_completion(cx: &mut TestAppContext) {
    if resolve_runnable("python", &[]).is_none() {
        eprintln!("skipping basedpyright_completion: basedpyright-langserver not available on PATH");
        return;
    }

    cx.background_executor.allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let main_py = dir.path().join("main.py");
    let source = "def helper_func(x: int) -> int:\n    return x + 1\n\nhelper_\n";
    std::fs::write(&main_py, source).unwrap();

    let servers = cx.new(|_| {
        let mut s = LanguageServers::new(json!({}));
        s.set_folder(Some(dir.path().to_path_buf()));
        s
    });
    let doc = servers
        .update(cx, |s, cx| s.open(&main_py, "python", source.to_string(), cx))
        .expect("open Python file");

    wait_until(cx, TIMEOUT, "basedpyright ready", |cx| {
        servers.read_with(cx, |s, _| s.server_for(doc).is_some())
    });

    let (client, _, _) = servers.read_with(cx, |s, _| s.server_for(doc).unwrap());
    let comp = await_response(
        cx,
        client.request::<Completion>(CompletionParams {
            text_document_position: td_pos(&main_py, 3, 7),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            context: Some(CompletionContext {
                trigger_kind: CompletionTriggerKind::INVOKED,
                trigger_character: None,
            }),
        }),
        TIMEOUT,
        "basedpyright completion",
    )
    .expect("basedpyright completion succeeds")
    .expect("basedpyright completion returns items");

    let items = match comp {
        CompletionResponse::Array(items) => items,
        CompletionResponse::List(list) => list.items,
    };
    assert!(
        items.iter().any(|i| i.label == "helper_func"),
        "expected helper_func in completion, got: {:?}",
        items.iter().map(|i| &i.label).collect::<Vec<_>>()
    );

    let fut = servers.update(cx, |s, _| s.shutdown());
    futures::executor::block_on(fut);
}
