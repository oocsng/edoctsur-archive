use edoctsur_text::*;

fn pos(line: u32, column: u32) -> Position {
    Position { line, column }
}
fn rng(l1: u32, c1: u32, l2: u32, c2: u32) -> Range {
    Range { start: pos(l1, c1), end: pos(l2, c2) }
}
fn ed(range: Range, text: &str) -> Edit {
    Edit { range, text: text.into() }
}

#[test]
fn crlf_bom_roundtrip_changes_only_edited_line() {
    let src = b"\xEF\xBB\xBFa\r\nb\r\nc\r\n";
    let mut b = Buffer::from_bytes(src).unwrap();
    assert_eq!((b.eol(), b.has_bom(), b.line_count()), (Eol::CrLf, true, 4));
    b.apply(&[ed(rng(1, 0, 1, 1), "B")], false);
    assert_eq!(b.to_bytes(), b"\xEF\xBB\xBFa\r\nB\r\nc\r\n");
}

#[test]
fn unedited_file_roundtrips_byte_for_byte() {
    for src in [&b"a\nb\n"[..], b"\r\n", b"", b"no eol", b"\xEF\xBB\xBFx\r\ny"] {
        assert_eq!(Buffer::from_bytes(src).unwrap().to_bytes(), src);
    }
}

#[test]
fn mixed_eol_normalises_to_majority() {
    let b = Buffer::from_bytes(b"a\r\nb\r\nc\n").unwrap();
    assert_eq!(b.eol(), Eol::CrLf);
    assert_eq!(b.to_bytes(), b"a\r\nb\r\nc\r\n");
    let b = Buffer::from_bytes(b"a\nb\nc\r\n").unwrap();
    assert_eq!(b.eol(), Eol::Lf);
    assert_eq!(b.to_bytes(), b"a\nb\nc\n");
}

#[test]
fn lone_cr_is_a_line_break() {
    let b = Buffer::from_bytes(b"a\rb").unwrap();
    assert_eq!(b.line_count(), 2);
}

#[test]
fn invalid_utf8_is_rejected() {
    assert!(matches!(Buffer::from_bytes(&[0x66, 0xFF, 0x67]), Err(LoadError::NotUtf8)));
}

#[test]
fn utf16_and_nul_files_are_rejected() {
    assert!(matches!(Buffer::from_bytes(b"\xFF\xFEa\x00"), Err(LoadError::NotUtf8)));
    assert!(matches!(Buffer::from_bytes(b"a\x00b"), Err(LoadError::NotUtf8)));
}

#[test]
fn utf16_columns() {
    let b = Buffer::from_bytes("a🦀b".as_bytes()).unwrap();
    assert_eq!(b.line_len(0), 4);
    assert_eq!(b.text_in(rng(0, 1, 0, 3)), "🦀");
    assert_eq!(b.clamp(pos(0, 2)), pos(0, 1));
    assert_eq!(b.clamp(pos(0, 99)), pos(0, 4));
    assert_eq!(b.clamp(pos(9, 0)), pos(0, 4));
}

#[test]
fn line_accessors() {
    let b = Buffer::from_bytes(b"ab\n\ncd\n").unwrap();
    assert_eq!((b.line_count(), b.line(0), b.line(1), b.line(2), b.line(3)), (4, "ab".into(), "".into(), "cd".into(), "".into()));
    assert_eq!(b.line_len(2), 2);
    assert_eq!(b.text_in(rng(0, 1, 2, 1)), "b\n\nc");
}

#[test]
fn multi_edit_apply_returns_ranges_in_input_order() {
    let mut b = Buffer::from_bytes(b"one\ntwo\nthree").unwrap();
    // given bottom-first
    let r = b.apply(&[ed(rng(2, 0, 2, 0), "XX"), ed(rng(0, 3, 0, 3), "Y\nZ")], false);
    assert_eq!(b.to_bytes(), b"oneY\nZ\ntwo\nXXthree");
    assert_eq!(r, vec![rng(3, 0, 3, 2), rng(0, 3, 1, 1)]);
    assert_eq!(b.text_in(r[0]), "XX");
    assert_eq!(b.text_in(r[1]), "Y\nZ");
}

#[test]
fn same_position_inserts_keep_input_order() {
    let mut b = Buffer::from_bytes(b"").unwrap();
    b.apply(&[ed(rng(0, 0, 0, 0), "a"), ed(rng(0, 0, 0, 0), "b")], false);
    assert_eq!(b.to_bytes(), b"ab");
}

#[test]
fn edit_text_crlf_is_normalised() {
    let mut b = Buffer::from_bytes(b"").unwrap();
    b.apply(&[ed(rng(0, 0, 0, 0), "a\r\nb\rc")], false);
    assert_eq!(b.line_count(), 3);
}

#[test]
fn undo_redo_and_dirty() {
    let mut b = Buffer::from_bytes(b"x").unwrap();
    assert!(!b.is_dirty());
    b.apply(&[ed(rng(0, 1, 0, 1), "y")], false);
    assert!(b.is_dirty());
    assert!(b.undo().is_some());
    assert!(!b.is_dirty());
    assert_eq!(b.to_bytes(), b"x");
    assert!(b.redo().is_some());
    assert!(b.is_dirty());
    assert_eq!(b.to_bytes(), b"xy");
    b.mark_saved();
    assert!(!b.is_dirty());
    assert!(b.undo().is_some());
    assert!(b.is_dirty());
    assert!(b.undo().is_none());
}

#[test]
fn undo_returns_restored_ranges() {
    let mut b = Buffer::from_bytes(b"abc").unwrap();
    b.apply(&[ed(rng(0, 1, 0, 2), "")], false);
    assert_eq!(b.undo().unwrap(), vec![rng(0, 1, 0, 2)]);
}

#[test]
fn new_edit_clears_redo() {
    let mut b = Buffer::new();
    b.apply(&[ed(rng(0, 0, 0, 0), "a")], false);
    b.undo();
    b.apply(&[ed(rng(0, 0, 0, 0), "b")], false);
    assert!(b.redo().is_none());
}

#[test]
fn merged_typing_undoes_in_one_step() {
    let mut b = Buffer::new();
    b.apply(&[ed(rng(0, 0, 0, 0), "a")], false);
    b.apply(&[ed(rng(0, 1, 0, 1), "b")], true);
    b.undo();
    assert_eq!(b.to_bytes(), b"");
    b.redo();
    assert_eq!(b.to_bytes(), b"ab");
    b.undo();
    assert_eq!(b.to_bytes(), b"");
}

#[test]
fn merge_after_save_or_undo_starts_a_new_step() {
    let mut b = Buffer::new();
    b.apply(&[ed(rng(0, 0, 0, 0), "a")], false);
    b.mark_saved();
    b.apply(&[ed(rng(0, 1, 0, 1), "b")], true);
    b.undo();
    assert_eq!(b.to_bytes(), b"a");
    assert!(!b.is_dirty());
}

#[test]
fn save_atomic_writes_and_replaces() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("f.txt");
    save_atomic(&f, b"one").unwrap();
    save_atomic(&f, b"two").unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"two");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn save_atomic_failure_leaves_original() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("f.txt");
    std::fs::write(&f, b"old").unwrap();
    let mut perms = std::fs::metadata(&f).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&f, perms.clone()).unwrap();
    // Windows refuses to rename over a read-only file; elsewhere the rename would succeed, so only assert there.
    let r = save_atomic(&f, b"new");
    #[cfg(windows)]
    assert!(r.is_err());
    #[cfg(not(windows))]
    let _ = r;
    #[cfg(windows)]
    {
        assert_eq!(std::fs::read(&f).unwrap(), b"old");
        assert!(std::fs::read_dir(dir.path()).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".edoctsur-tmp")));
    }
    #[allow(clippy::permissions_set_readonly_false)]
    {
        perms.set_readonly(false);
        std::fs::set_permissions(&f, perms).unwrap();
    }
}

#[test]
fn save_atomic_onto_a_directory_fails_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("d");
    std::fs::create_dir(&target).unwrap();
    assert!(save_atomic(&target, b"x").is_err());
    assert!(target.is_dir());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn save_atomic_into_missing_folder_fails() {
    let dir = tempfile::tempdir().unwrap();
    assert!(save_atomic(&dir.path().join("gone").join("f.txt"), b"x").is_err());
}

#[test]
fn load_reads_file_and_rejects_too_large_without_reading() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("a.txt");
    std::fs::write(&f, "hi\r\n").unwrap();
    assert_eq!(load(&f).unwrap().eol(), Eol::CrLf);

    let big = dir.path().join("big.bin");
    std::fs::File::create(&big).unwrap().set_len(MAX_OPEN_BYTES + 1).unwrap();
    assert!(matches!(load(&big), Err(LoadError::TooLarge { bytes }) if bytes == MAX_OPEN_BYTES + 1));
    assert!(matches!(load(&dir.path().join("missing")), Err(LoadError::Io(_))));
}

#[test]
fn line_edits_report_each_change_in_order_and_drain() {
    let mut b = Buffer::from_bytes(b"one\ntwo\nthree").unwrap();
    b.apply(&[ed(rng(1, 1, 1, 1), "x")], false); // in place
    b.apply(&[ed(rng(0, 3, 0, 3), "\na\nb")], false); // split: 2 new lines
    b.apply(&[ed(rng(0, 1, 2, 1), "")], false); // join: 2 line breaks removed
    assert_eq!(b.take_line_edits(), [(1, 0, 0), (0, 0, 2), (0, 2, 0)]);
    assert!(b.take_line_edits().is_empty());
    b.undo();
    assert_eq!(b.take_line_edits(), [(0, 0, 2)]);
}
