use super::HighlightKind::{Read, Text, Write};
use crate::editor_view::EditorView;
use crate::lsp::test_support::{count_method, wait_until_vcx, with_syntax, write_script};
use crate::lsp::{LanguageServers, LanguageServersGlobal};
use crate::settings::highlight_settings_from_json;
use edoctsur_editor::{Command, EditorState, Selection};
use edoctsur_text::Position;
use gpui::{AppContext, Entity, Focusable, TestAppContext, VisualTestContext};
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;

const CODE: &str = "let foo = 1;\nfoo + foo_bar;\nFoo(foo)\n";

fn open(cx: &mut TestAppContext, path: PathBuf) -> (Entity<EditorView>, &mut VisualTestContext) {
    let buffer = edoctsur_text::load(&path).unwrap();
    let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(path), cx));
    vcx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
    vcx.run_until_parked();
    (view, vcx)
}

fn file(dir: &tempfile::TempDir) -> PathBuf {
    let path = dir.path().join("a.rs");
    std::fs::write(&path, CODE).unwrap();
    path
}

fn settle(vcx: &mut VisualTestContext, ms: u64) {
    vcx.run_until_parked();
    vcx.background_executor.advance_clock(Duration::from_millis(ms));
    vcx.run_until_parked();
}

fn caret(view: &Entity<EditorView>, vcx: &mut VisualTestContext, line: u32, column: u32) {
    view.update(vcx, |v, cx| v.set_selections(vec![Selection::caret(Position { line, column })], cx));
    settle(vcx, 50);
}

fn run(view: &Entity<EditorView>, vcx: &mut VisualTestContext, id: &str) {
    vcx.update(|window, cx| view.update(cx, |v, cx| v.run_command(id, window, cx)));
    vcx.run_until_parked();
}

fn head(view: &Entity<EditorView>, vcx: &mut VisualTestContext) -> (u32, u32) {
    view.read_with(vcx, |v, _| (v.state.primary().head.line, v.state.primary().head.column))
}

fn marks(view: &Entity<EditorView>, vcx: &mut VisualTestContext) -> Vec<(u32, u32, u32, super::HighlightKind)> {
    view.read_with(vcx, |v, _| v.word_highlights())
}

#[gpui::test]
fn the_word_at_the_cursor_is_highlighted_whole_word_and_case_sensitive(cx: &mut TestAppContext) {
    with_syntax(cx);
    let dir = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, file(&dir));
    caret(&view, vcx, 0, 5);
    assert_eq!(marks(&view, vcx), [(0, 4, 7, Text), (1, 0, 3, Text), (2, 4, 7, Text)]);

    // Off a word, and with a selection over lines: nothing.
    caret(&view, vcx, 0, 8);
    assert_eq!(marks(&view, vcx), []);
    caret(&view, vcx, 0, 5);
    vcx.update(|window, cx| window.blur(cx));
    vcx.run_until_parked();
    assert_eq!(marks(&view, vcx), [], "another widget took the focus");
    vcx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
    settle(vcx, 50);
    assert_eq!(marks(&view, vcx).len(), 3);
    view.update(vcx, |v, cx| v.select_to(Position { line: 0, column: 5 }, Position { line: 1, column: 1 }, cx));
    settle(vcx, 50);
    assert_eq!(marks(&view, vcx), []);

    // Typing clears them and they stay away until the cursor is moved again.
    caret(&view, vcx, 0, 7);
    view.update(vcx, |v, cx| v.run(Command::Type("x".into()), cx));
    settle(vcx, 300);
    assert_eq!(marks(&view, vcx), []);
    vcx.simulate_keystrokes("left");
    settle(vcx, 50);
    assert_eq!(marks(&view, vcx), [(0, 4, 8, Text)]);
}

#[gpui::test]
fn f7_walks_the_highlights_and_wraps(cx: &mut TestAppContext) {
    with_syntax(cx);
    let dir = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, file(&dir));
    caret(&view, vcx, 0, 5);
    run(&view, vcx, "editor.action.wordHighlight.next");
    assert_eq!(head(&view, vcx), (1, 0));
    run(&view, vcx, "editor.action.wordHighlight.next");
    run(&view, vcx, "editor.action.wordHighlight.next");
    assert_eq!(head(&view, vcx), (0, 4));
    run(&view, vcx, "editor.action.wordHighlight.prev");
    assert_eq!(head(&view, vcx), (2, 4));
    assert_eq!(marks(&view, vcx).len(), 3, "walking keeps the highlights");
}

#[gpui::test]
fn the_setting_turns_it_off_and_delays_it_and_trigger_waits_250ms(cx: &mut TestAppContext) {
    with_syntax(cx);
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| cx.set_global(highlight_settings_from_json(&json!({"editor.occurrencesHighlight": "off"}))));
    let (view, vcx) = open(cx, file(&dir));
    caret(&view, vcx, 0, 5);
    assert_eq!(marks(&view, vcx), []);
    // The setting was a boolean once (`migrateOptions.ts`).
    assert!(!highlight_settings_from_json(&json!({"editor.occurrencesHighlight": false})).enabled);

    vcx.update(|_, cx| cx.set_global(highlight_settings_from_json(&json!({"editor.occurrencesHighlightDelay": 400}))));
    caret(&view, vcx, 1, 1);
    assert_eq!(marks(&view, vcx), [], "the delay counts after the 50ms debounce");
    settle(vcx, 400);
    assert_eq!(marks(&view, vcx).len(), 3);

    caret(&view, vcx, 0, 8);
    view.update(vcx, |v, cx| v.set_selections(vec![Selection::caret(Position { line: 1, column: 6 })], cx));
    run(&view, vcx, "editor.action.wordHighlight.trigger");
    // `restore` (wordHighlighter.ts:399) puts `_run(false, 250)` behind the 50ms `runDelayer`.
    settle(vcx, 50);
    settle(vcx, 249);
    assert_eq!(marks(&view, vcx), []);
    settle(vcx, 1);
    assert_eq!(marks(&view, vcx), [(1, 6, 13, Text)]);
}

#[gpui::test]
fn the_language_server_gives_read_and_write_kinds_and_null_falls_back_to_text(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    with_syntax(cx);
    let dir = tempfile::tempdir().unwrap();
    let path = file(&dir);
    let range = |line: u32, a: u32, b: u32| json!({"start": {"line": line, "character": a}, "end": {"line": line, "character": b}});
    let (cmd, log) = write_script(
        dir.path(),
        "highlight.json",
        json!([
            {"expect": "initialize"},
            {"reply": {"capabilities": {"documentHighlightProvider": true}}},
            {"expect": "initialized"},
            {"expect": "textDocument/didOpen"},
            {"expect": "textDocument/documentHighlight"},
            {"reply": [{"range": range(0, 4, 7), "kind": 3}, {"range": range(1, 0, 3), "kind": 2}]},
            {"expect": "textDocument/documentHighlight"},
            {"reply": null},
            {"expect": "textDocument/documentHighlight"},
            {"reply": []},
            {"expect": "shutdown"},
            {"reply": null},
            {"expect": "exit"},
            {"exit": 0}
        ]),
    );
    let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
    cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));
    let (view, vcx) = open(cx, path);
    wait_until_vcx(vcx, |vcx| {
        let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
        servers.read_with(vcx, |s, _| s.server_for(doc).is_some()) && count_method(&log, "textDocument/didOpen") == 1
    });

    let asked = |vcx: &mut VisualTestContext, n: usize| {
        wait_until_vcx(vcx, |vcx| {
            vcx.background_executor.advance_clock(Duration::from_millis(50));
            count_method(&log, "textDocument/documentHighlight") == n
        });
    };
    view.update(vcx, |v, cx| v.set_selections(vec![Selection::caret(Position { line: 0, column: 5 })], cx));
    asked(vcx, 1);
    wait_until_vcx(vcx, |vcx| view.read_with(vcx, |v, _| !v.word_highlights().is_empty()));
    assert_eq!(marks(&view, vcx), [(0, 4, 7, Write), (1, 0, 3, Read)]);

    view.update(vcx, |v, cx| v.set_selections(vec![Selection::caret(Position { line: 1, column: 7 })], cx));
    asked(vcx, 2);
    wait_until_vcx(vcx, |vcx| view.read_with(vcx, |v, _| !v.word_highlights().is_empty()));
    assert_eq!(marks(&view, vcx), [(1, 6, 13, Text)]);

    view.update(vcx, |v, cx| v.set_selections(vec![Selection::caret(Position { line: 2, column: 1 })], cx));
    asked(vcx, 3);
    for _ in 0..20 {
        settle(vcx, 50);
    }
    assert_eq!(marks(&view, vcx), [], "an empty answer is an answer");

    let fut = servers.update(vcx, |s, _| s.shutdown());
    futures::executor::block_on(fut);
}
