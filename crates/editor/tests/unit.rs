use edoctsur_editor::{Command, EditorState, Effect, Selection};
use edoctsur_text::{Buffer, Position, Range};

fn p(line: u32, column: u32) -> Position {
    Position { line, column }
}
fn caret(line: u32, column: u32) -> Selection {
    Selection::caret(p(line, column))
}
fn state(text: &str, cursors: &[Selection]) -> EditorState {
    let mut st = EditorState::new(Buffer::from_bytes(text.as_bytes()).unwrap());
    st.exec(Command::SetCursors(cursors.to_vec()));
    st
}
fn text(st: &EditorState) -> String {
    String::from_utf8(st.buffer.to_bytes()).unwrap()
}

#[test]
fn typing_merges_into_one_undo_step() {
    let mut st = state("start", &[caret(0, 5)]);
    for c in ["a", "b", "c"] {
        st.exec(Command::Type(c.into()));
    }
    assert_eq!(text(&st), "startabc");
    st.exec(Command::Undo);
    assert_eq!(text(&st), "start");
    assert_eq!(st.selections(), &[caret(0, 5)]);
    st.exec(Command::Redo);
    assert_eq!(text(&st), "startabc");
    assert_eq!(st.selections(), &[caret(0, 8)]);
}

#[test]
fn cursor_move_breaks_typing_merge() {
    let mut st = state("", &[caret(0, 0)]);
    st.exec(Command::Type("a".into()));
    st.exec(Command::CursorLeft { select: false });
    st.exec(Command::Type("b".into()));
    st.exec(Command::Undo);
    assert_eq!(text(&st), "a");
}

#[test]
fn copy_with_empty_selection_copies_whole_line() {
    let mut st = state("abc\nd", &[caret(0, 2)]);
    match st.exec(Command::Copy) {
        Effect::Clipboard { text, whole_line, .. } => assert_eq!((text.as_str(), whole_line), ("abc\n", true)),
        e => panic!("{e:?}"),
    }
    assert_eq!(text(&st), "abc\nd");
}

#[test]
fn paste_per_cursor_distributes() {
    let mut st = state("\n", &[caret(0, 0), caret(1, 0)]);
    st.exec(Command::Paste { text: "x\ny".into(), per_cursor: Some(vec!["x".into(), "y".into()]), whole_line: false });
    assert_eq!(text(&st), "x\ny");
    assert_eq!(st.selections(), &[caret(0, 1), caret(1, 1)]);
}

#[test]
fn paste_without_per_cursor_repeats_text() {
    let mut st = state("\n", &[caret(0, 0), caret(1, 0)]);
    st.exec(Command::Paste { text: "z".into(), per_cursor: None, whole_line: false });
    assert_eq!(text(&st), "z\nz");
}

#[test]
fn overlapping_selections_merge() {
    let mut st = state("abcdef", &[]);
    let a = Selection { anchor: p(0, 0), head: p(0, 3) };
    let b = Selection { anchor: p(0, 2), head: p(0, 5) };
    st.exec(Command::SetCursors(vec![a, b]));
    assert_eq!(st.selections(), &[Selection { anchor: p(0, 0), head: p(0, 5) }]);
    st.exec(Command::SetCursors(vec![caret(0, 1), caret(0, 1)]));
    assert_eq!(st.selections().len(), 1);
}

#[test]
fn first_cursor_given_is_primary() {
    let st = state("abc\ndef", &[caret(1, 1), caret(0, 1)]);
    assert_eq!(st.primary(), caret(1, 1));
    assert_eq!(st.selections(), &[caret(0, 1), caret(1, 1)]);
}

#[test]
fn up_down_keep_a_sticky_visual_column() {
    let mut st = state("abcdef\nab\nabcdef", &[caret(0, 5)]);
    st.exec(Command::CursorDown { select: false });
    assert_eq!(st.selections(), &[caret(1, 2)]);
    st.exec(Command::CursorDown { select: false });
    assert_eq!(st.selections(), &[caret(2, 5)]);
    st.exec(Command::CursorLeft { select: false });
    st.exec(Command::CursorUp { select: false });
    assert_eq!(st.selections(), &[caret(1, 2)]);
}

#[test]
fn sticky_column_counts_tabs_as_tab_stops() {
    // "\tx" has x at visual column 4; from "abcd|" (visual 4) down lands before the x
    let mut st = state("abcd\n\tx", &[caret(0, 4)]);
    st.exec(Command::CursorDown { select: false });
    assert_eq!(st.selections(), &[caret(1, 1)]);
}

#[test]
fn enter_copies_leading_whitespace() {
    let mut st = state("  ab", &[caret(0, 4)]);
    st.exec(Command::Enter);
    assert_eq!(text(&st), "  ab\n  ");
    assert_eq!(st.selections(), &[caret(1, 2)]);
}

#[test]
fn tab_inserts_to_next_tab_stop() {
    let mut st = state("ab", &[caret(0, 2)]);
    st.exec(Command::Tab);
    assert_eq!(text(&st), "ab  ");
}

#[test]
fn cut_removes_selection_and_reports_it() {
    let mut st = state("hello", &[Selection { anchor: p(0, 1), head: p(0, 3) }]);
    match st.exec(Command::Cut) {
        Effect::Clipboard { text, whole_line, .. } => assert_eq!((text.as_str(), whole_line), ("el", false)),
        e => panic!("{e:?}"),
    }
    assert_eq!(text(&st), "hlo");
}

#[test]
fn undo_and_redo_with_nothing_to_do_are_harmless() {
    let mut st = state("x", &[caret(0, 0)]);
    st.exec(Command::Undo);
    st.exec(Command::Redo);
    assert_eq!(text(&st), "x");
}

#[test]
fn replace_edits_the_range_and_merges_undo() {
    let mut st = state("hello", &[caret(0, 5)]);
    let r = |a, b| Range { start: p(0, a), end: p(0, b) };
    st.replace(r(5, 5), "x", false);
    st.replace(r(5, 6), "yz", true);
    assert_eq!(text(&st), "helloyz");
    assert_eq!(st.selections(), &[caret(0, 7)]);
    st.exec(Command::Undo);
    assert_eq!(text(&st), "hello");
}

#[test]
fn server_edits_move_cursors_with_the_text() {
    use edoctsur_text::Edit;
    // Format-like edits: indent line 1, add a line above line 2, and replace the word the third cursor is in.
    let mut st = state("fn f() {\nlet x = 1;\nfoo(x)\n}", &[caret(1, 4), caret(2, 6), caret(2, 1)]);
    let e = |a: Position, b: Position, t: &str| Edit { range: Range { start: a, end: b }, text: t.into() };
    st.apply_edits(&[e(p(1, 0), p(1, 0), "    "), e(p(2, 0), p(2, 0), "\n"), e(p(2, 0), p(2, 3), "bar_baz")], false);
    assert_eq!(text(&st), "fn f() {\n    let x = 1;\n\nbar_baz(x)\n}");
    assert_eq!(st.selections(), &[caret(1, 8), caret(3, 7), caret(3, 10)]);
}
