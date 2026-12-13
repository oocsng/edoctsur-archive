use super::BulbPlace::{At, Gutter, Hidden};
use super::{BulbLines, BulbPlace, bulb_place};

fn place_with(src: &str, line: u32, column: u32, glyph: bool, folded: &dyn Fn(u32) -> bool) -> BulbPlace {
    let rows: Vec<String> = src.split('\n').map(str::to_string).collect();
    let text = |l: u32| rows[l as usize].clone();
    // 7.7px per space: three columns of indent are wider than the 22px bulb.
    bulb_place(&BulbLines { count: rows.len() as u32, text: &text, folded }, line, column, 4, 7.7, glyph)
}

fn place(src: &str, line: u32) -> BulbPlace {
    place_with(src, line, 0, false, &|_| false)
}

#[test]
fn a_wide_indent_holds_the_bulb_on_its_own_line() {
    assert_eq!(place("a\n    x = 1\nb", 1), At { line: 1, column: 0 });
    assert_eq!(place("a\n\tx = 1\nb", 1), At { line: 1, column: 0 });
    // A line of nothing but spaces has no indent level, so the neighbours decide.
    assert_eq!(place("aaaa\n        \nbbbb", 1), Gutter);
}

#[test]
fn an_empty_or_indented_neighbour_takes_the_bulb_above_first() {
    assert_eq!(place("\nfoo\nbar", 1), At { line: 0, column: 0 });
    assert_eq!(place("  p\nfoo\n", 1), At { line: 0, column: 0 });
    assert_eq!(place("top\nfoo\n", 1), At { line: 2, column: 0 });
    assert_eq!(place("top\nfoo\n  p", 1), At { line: 2, column: 0 });
    // The last line goes above.
    assert_eq!(place_with("top\nfoo", 1, 0, true, &|_| false), At { line: 0, column: 0 });
}

#[test]
fn both_neighbours_blocked_goes_to_the_gutter_unless_a_glyph_is_there() {
    assert_eq!(place("aaaa\nfoo\nbbbb", 1), Gutter);
    assert_eq!(place("foo\nbbbb", 0), Gutter);
    assert_eq!(place("foo", 0), Gutter);
    assert_eq!(place_with("aaaa\nfoo\nbbbb", 1, 0, true, &|_| false), At { line: 1, column: 0 });
    assert_eq!(place_with("foo\nbbbb", 0, 0, true, &|_| false), At { line: 0, column: 0 });
}

#[test]
fn line_one_uses_the_line_below_and_short_lines_shift_one_column() {
    assert_eq!(place("foo\n  bar", 0), At { line: 1, column: 0 });
    assert_eq!(place("foo\n}", 0), At { line: 1, column: 1 });
}

#[test]
fn hidden_when_neither_neighbour_can_be_used_and_it_would_cover_the_cursor() {
    let folded = |l: u32| l == 0 || l == 2;
    assert_eq!(place_with("aaaa\nfoo\nbbbb", 1, 0, false, &folded), Hidden);
    assert_eq!(place_with("aaaa\nfoooooo\nbbbb", 1, 3, false, &folded), At { line: 1, column: 0 });
}
