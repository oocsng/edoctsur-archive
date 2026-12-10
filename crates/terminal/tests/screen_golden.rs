use edoctsur_terminal::{Cell, Color, Flags, Screen};
use serde_json::{Value, json};
use std::path::PathBuf;

fn fmt_color(c: Color) -> String {
    match c {
        Color::Default => "d".to_string(),
        Color::Indexed(n) => format!("i{n}"),
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
    }
}

fn fmt_flags(f: Flags) -> String {
    let mut s = String::new();
    let bits = [
        (Flags::BOLD, 'b'),
        (Flags::DIM, 'd'),
        (Flags::ITALIC, 'i'),
        (Flags::UNDERLINE, 'u'),
        (Flags::BLINK, 'k'),
        (Flags::INVERSE, 'v'),
        (Flags::INVISIBLE, 'h'),
        (Flags::STRIKETHROUGH, 's'),
        (Flags::OVERLINE, 'o'),
    ];
    for (flag, ch) in bits {
        if f.contains(flag) {
            s.push(ch);
        }
    }
    s
}

fn is_default_blank(c: &Cell) -> bool {
    c.ch == ' '
        && c.combining.is_none()
        && c.width == 1
        && c.fg == Color::Default
        && c.bg == Color::Default
        && c.flags == Flags::default()
}

fn snapshot(screen: &mut Screen) -> Value {
    let total = screen.scrollback_len() + usize::from(screen.rows());
    let mut lines = Vec::with_capacity(total);
    for idx in 0..total {
        let row = screen.line(idx);
        let mut end = row.len();
        while end > 0 && is_default_blank(&row[end - 1]) {
            end -= 1;
        }
        let cells: Vec<Value> = row[..end]
            .iter()
            .map(|c| {
                json!([
                    c.text(),
                    c.width,
                    fmt_color(c.fg),
                    fmt_color(c.bg),
                    fmt_flags(c.flags),
                ])
            })
            .collect();
        lines.push(json!({
            "wrapped": screen.is_wrapped(idx),
            "cells": cells,
        }));
    }
    let (cx, cy) = screen.cursor();
    let modes = screen.modes();
    let responses = String::from_utf8_lossy(&screen.take_responses()).into_owned();
    json!({
        "lines": lines,
        "cursor": [cx, cy],
        "cursorVisible": screen.cursor_visible(),
        "title": screen.title(),
        "modes": {
            "appCursor": modes.app_cursor,
            "bracketedPaste": modes.bracketed_paste,
            "altScreen": modes.alt_screen,
        },
        "responses": responses,
    })
}

#[test]
fn screen_golden() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/terminal.json");
    let raw = std::fs::read_to_string(&path).expect("read golden terminal.json");
    let cases: Vec<Value> = serde_json::from_str(&raw).expect("parse golden terminal.json");
    assert!(!cases.is_empty(), "golden file has no cases");

    let mut failures = Vec::new();
    for case in &cases {
        let name = case["name"].as_str().expect("case name");
        let cols = case["cols"].as_u64().expect("cols") as u16;
        let rows = case["rows"].as_u64().expect("rows") as u16;
        let scrollback = case["scrollback"].as_u64().expect("scrollback") as usize;
        let input = case["input"].as_str().expect("input");

        let mut screen = Screen::new(cols, rows, scrollback);
        screen.advance(input.as_bytes());
        let actual = snapshot(&mut screen);

        let mut diffs = Vec::new();
        for field in [
            "lines",
            "cursor",
            "cursorVisible",
            "title",
            "modes",
            "responses",
        ] {
            if actual[field] != case[field] {
                diffs.push(format!(
                    "  {field}:\n    expected: {}\n    actual:   {}",
                    case[field], actual[field]
                ));
            }
        }
        if !diffs.is_empty() {
            failures.push(format!("case `{name}`:\n{}", diffs.join("\n")));
        }
    }

    if !failures.is_empty() {
        panic!(
            "golden mismatches ({}/{}):\n{}",
            failures.len(),
            cases.len(),
            failures.join("\n")
        );
    }
}
