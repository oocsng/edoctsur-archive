use super::*;
use crate::app::Workbench;
use crate::lsp::test_support::{count_method, wait_until_vcx, with_syntax, write_script};
use crate::lsp::{LanguageServers, LanguageServersGlobal};
use edoctsur_lsp::uri::path_to_uri;
use gpui::{AppContext, Modifiers, TestAppContext, VisualTestContext};
use lsp_types::{DiagnosticSeverity, Position as LspPos, Range as LspRange};
use serde_json::json;

const ERROR: DiagnosticSeverity = DiagnosticSeverity::ERROR;
const WARNING: DiagnosticSeverity = DiagnosticSeverity::WARNING;
const HINT: DiagnosticSeverity = DiagnosticSeverity::HINT;

fn diag(line: u32, start: u32, end: u32, severity: DiagnosticSeverity, message: &str) -> Diagnostic {
    Diagnostic {
        range: LspRange::new(LspPos::new(line, start), LspPos::new(line, end)),
        severity: Some(severity),
        message: message.into(),
        ..Default::default()
    }
}

fn file(name: &str) -> PathBuf {
    std::env::temp_dir().join("edoctsur-markers").join(name)
}

fn list(files: &[(&str, Vec<Diagnostic>)]) -> Vec<Marker> {
    let mut store = Diagnostics::default();
    for (name, diags) in files {
        store.set(path_to_uri(&file(name)), None, diags.clone());
    }
    marker_list(&store)
}

fn messages(markers: &[Marker]) -> Vec<&str> {
    markers.iter().map(|m| m.diag.message.as_str()).collect()
}

fn step(markers: &[Marker], selected: Option<usize>, name: &str, line: u32, column: u32, forward: bool) -> Option<usize> {
    move_index(markers, selected, &uri_of(Some(&file(name))), Position { line, column }, |_| None, forward)
}

#[test]
fn markers_sort_by_file_then_severity_then_position_and_leave_hints_out() {
    let markers = list(&[
        ("b.rs", vec![diag(0, 0, 1, ERROR, "b0")]),
        ("a.rs", vec![diag(2, 0, 1, WARNING, "a2w"), diag(5, 0, 1, ERROR, "a5e"), diag(1, 0, 1, HINT, "hint"), diag(3, 0, 1, ERROR, "a3e")]),
    ]);
    assert_eq!(messages(&markers), ["a3e", "a5e", "a2w", "b0"]);
}

#[test]
fn first_move_takes_the_marker_at_or_after_the_cursor_then_walks_and_wraps() {
    let markers = list(&[("a.rs", vec![diag(2, 0, 3, ERROR, "x"), diag(6, 0, 3, ERROR, "y")])]);
    assert_eq!(step(&markers, None, "a.rs", 0, 0, true), Some(0));
    assert_eq!(step(&markers, None, "a.rs", 2, 2, true), Some(0), "cursor inside a marker takes it");
    assert_eq!(step(&markers, None, "a.rs", 4, 0, true), Some(1));
    assert_eq!(step(&markers, Some(0), "a.rs", 2, 0, true), Some(1));
    assert_eq!(step(&markers, Some(1), "a.rs", 6, 0, true), Some(0), "wraps forward");
    assert_eq!(step(&markers, Some(0), "a.rs", 2, 0, false), Some(1), "wraps backward");
}

#[test]
fn first_backward_move_steps_back_from_a_marker_it_went_past() {
    let markers = list(&[("a.rs", vec![diag(2, 0, 3, ERROR, "x"), diag(6, 0, 3, ERROR, "y")])]);
    assert_eq!(step(&markers, None, "a.rs", 4, 0, false), Some(0));
    assert_eq!(step(&markers, None, "a.rs", 6, 1, false), Some(1), "cursor inside a marker takes it");
    assert_eq!(step(&markers, None, "a.rs", 0, 0, false), Some(1), "before the first goes to the last");
    assert_eq!(step(&markers, None, "a.rs", 9, 0, true), Some(0), "past the last goes to the first");
}

#[test]
fn file_without_markers_takes_the_neighbouring_file() {
    let markers = list(&[("a.rs", vec![diag(0, 0, 1, ERROR, "a")]), ("c.rs", vec![diag(0, 0, 1, ERROR, "c")])]);
    assert_eq!(step(&markers, None, "b.rs", 0, 0, true), Some(1));
    assert_eq!(step(&markers, None, "b.rs", 0, 0, false), Some(0));
    assert_eq!(step(&markers, None, "d.rs", 0, 0, true), Some(0));
    assert_eq!(step(&[], None, "a.rs", 0, 0, true), None);
}

#[test]
fn an_empty_marker_covers_its_word() {
    let markers = list(&[("a.rs", vec![diag(1, 4, 4, ERROR, "x"), diag(3, 0, 1, ERROR, "y")])]);
    let at = |column, word: Option<(u32, u32)>| {
        move_index(&markers, None, &uri_of(Some(&file("a.rs"))), Position { line: 1, column }, |_| word, true)
    };
    assert_eq!(at(6, Some((4, 8))), Some(0));
    assert_eq!(at(6, None), Some(1));
}

fn title(wb: &gpui::Entity<Workbench>, vcx: &mut VisualTestContext) -> Option<(String, String)> {
    wb.read_with(vcx, |w, cx| w.area.active_view().and_then(|v| v.read(cx).marker_zone_title()))
}

fn at(wb: &gpui::Entity<Workbench>, vcx: &mut VisualTestContext) -> (String, u32) {
    wb.read_with(vcx, |w, cx| {
        let v = w.area.active_view().unwrap().read(cx);
        let name = v.path.as_ref().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        (name, v.state.primary().head.line)
    })
}

fn want(name: &str, detail: &str) -> Option<(String, String)> {
    Some((name.into(), detail.into()))
}

#[gpui::test]
fn f8_keys_walk_the_problems_in_a_zone_under_the_line(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    with_syntax(cx);
    cx.update(|cx| cx.set_global(crate::scale::UiScale(1.0)));
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.rs");
    let b = dir.path().join("b.rs");
    std::fs::write(&a, "fn main() {\n    let x = 1;\n    let y = 2;\n    let z = 3;\n}\n").unwrap();
    std::fs::write(&b, "fn other() {}\n").unwrap();
    let publish = |path: &Path, diags: serde_json::Value| {
        json!({"send": {"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
            "params": {"uri": path_to_uri(path).as_str(), "diagnostics": diags}}})
    };
    let d = |line: u32, severity: u32, message: &str| {
        json!({"range": {"start": {"line": line, "character": 8}, "end": {"line": line, "character": 9}},
            "severity": severity, "message": message})
    };
    let mut related = d(3, 2, "unused z");
    related["relatedInformation"] =
        json!([{"location": {"uri": path_to_uri(&b).as_str(), "range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 8}}}, "message": "see other"}]);
    let (cmd, log) = write_script(
        dir.path(),
        "markers.json",
        json!([
            {"expect": "initialize"},
            {"reply": {"capabilities": {}}},
            {"expect": "initialized"},
            {"expect": "textDocument/didOpen"},
            publish(&a, json!([related, d(1, 1, "bad x"), d(2, 4, "hint y")])),
            publish(&b, json!([{"range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 8}}, "severity": 1, "message": "bad other"}])),
            {"expect": "shutdown"},
            {"reply": null},
            {"expect": "exit"},
            {"exit": 0}
        ]),
    );
    let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
    cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));
    let (wb, vcx) = cx.add_window_view(|window, cx| {
        let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
        wb.open_path(a.clone(), false, window, cx);
        wb
    });
    wait_until_vcx(vcx, |vcx| {
        count_method(&log, "textDocument/didOpen") >= 1 && servers.read_with(vcx, |s, _| s.diagnostics().counts() == (2, 1))
    });
    wb.update_in(vcx, |w, window, cx| {
        let view = w.area.active_view().unwrap().clone();
        window.focus(&gpui::Focusable::focus_handle(view.read(cx), cx), cx);
    });
    vcx.run_until_parked();
    assert!(crate::title_bar::menu_command_ids().contains(&"editor.action.marker.nextInFiles"));
    assert!(crate::title_bar::menu_command_ids().contains(&"editor.action.marker.prevInFiles"));

    let press = |vcx: &mut VisualTestContext, keys: &str| {
        vcx.simulate_keystrokes(keys);
        vcx.run_until_parked();
    };
    // The keys belong to the editor (`EditorContextKeys.focus`); menus and the palette reach it without focus.
    wb.update_in(vcx, |w, window, cx| window.focus(&w.focus, cx));
    press(vcx, "f8");
    press(vcx, "alt-f8");
    assert_eq!(title(&wb, vcx), None);
    wb.update_in(vcx, |w, window, cx| assert!(w.dispatch_command("editor.action.marker.nextInFiles", window, cx)));
    vcx.run_until_parked();
    assert_eq!(title(&wb, vcx), want("a.rs", "1 of 3 problems"));

    // Switching to another tab drops the zone.
    let b_path = b.clone();
    wb.update_in(vcx, |w, window, cx| w.open_path(b_path, false, window, cx));
    wb.update_in(vcx, |w, window, cx| w.open_path(a.clone(), false, window, cx));
    vcx.run_until_parked();
    assert_eq!(title(&wb, vcx), None);
    let first = wb.read_with(vcx, |w, _| w.area.active_view().unwrap().clone());
    first.update(vcx, |v, cx| v.reveal_position(Position { line: 0, column: 0 }, cx));

    press(vcx, "alt-f8");
    assert_eq!(title(&wb, vcx), want("a.rs", "1 of 2 problems"));
    assert_eq!(at(&wb, vcx), ("a.rs".into(), 1), "the zone moves the cursor to the marker");
    let zone = vcx.debug_bounds("marker-zone").expect("zone widget");
    let view = wb.read_with(vcx, |w, _| w.area.active_view().unwrap().clone());
    view.read_with(vcx, |v, _| {
        let lh = v.font_line_height();
        assert_eq!(v.line_top(1), lh, "lines above the zone stay");
        assert!(v.line_top(2) >= v.line_top(1) + lh + f32::from(zone.size.height) - 0.5, "lines below move down");
        assert_eq!(f32::from(zone.size.height), 4.0 * lh, "3 + one message line");
    });
    press(vcx, "alt-f8");
    assert_eq!((title(&wb, vcx), at(&wb, vcx).1), (want("a.rs", "2 of 2 problems"), 3));
    press(vcx, "alt-f8");
    assert_eq!(title(&wb, vcx), want("a.rs", "1 of 2 problems"));
    press(vcx, "alt-shift-f8");
    assert_eq!(title(&wb, vcx), want("a.rs", "2 of 2 problems"));
    press(vcx, "escape");
    assert_eq!(title(&wb, vcx), None);
    assert!(vcx.debug_bounds("marker-zone").is_none());

    // Header buttons.
    press(vcx, "alt-f8");
    let next = vcx.debug_bounds("marker-zone-next").expect("next button");
    vcx.simulate_click(next.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(at(&wb, vcx).1, 1, "cursor was on the last marker, so next wraps to the first");
    let close = vcx.debug_bounds("marker-zone-close").expect("close button");
    vcx.simulate_click(close.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(title(&wb, vcx), None);

    // Across files.
    view.update(vcx, |v, cx| v.reveal_position(Position { line: 0, column: 0 }, cx));
    press(vcx, "f8");
    assert_eq!(title(&wb, vcx), want("a.rs", "1 of 3 problems"));
    press(vcx, "f8");
    assert_eq!(title(&wb, vcx), want("a.rs", "2 of 3 problems"));
    press(vcx, "f8");
    assert_eq!((title(&wb, vcx), at(&wb, vcx)), (want("b.rs", "3 of 3 problems"), ("b.rs".into(), 0)));
    press(vcx, "f8");
    assert_eq!((title(&wb, vcx), at(&wb, vcx)), (want("a.rs", "1 of 3 problems"), ("a.rs".into(), 1)));
    press(vcx, "shift-f8");
    assert_eq!((title(&wb, vcx), at(&wb, vcx).0), (want("b.rs", "3 of 3 problems"), "b.rs".into()));
    press(vcx, "shift-f8");
    assert_eq!(title(&wb, vcx), want("a.rs", "2 of 3 problems"));

    // The zone stays under its line when text is added above the marker.
    let view = wb.read_with(vcx, |w, _| w.area.active_view().unwrap().clone());
    assert_eq!(view.read_with(vcx, |v, _| v.zone().unwrap().0), 3);
    press(vcx, "home enter");
    assert_eq!(view.read_with(vcx, |v, _| v.zone().unwrap().0), 4);

    // A related location: heading line and link make the zone taller; clicking goes there and closes it.
    view.read_with(vcx, |v, _| assert_eq!(v.zone().unwrap().1, 6.0 * v.font_line_height()));
    let link = vcx.debug_bounds("marker-zone-related:0").expect("related link");
    vcx.simulate_click(link.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(at(&wb, vcx), ("b.rs".into(), 0));
    assert!(view.read_with(vcx, |v, _| v.zone().is_none()));

    let fut = servers.update(vcx, |s, _| s.shutdown());
    futures::executor::block_on(fut);
}
