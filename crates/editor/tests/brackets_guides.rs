//! Golden and unit tests for bracket pair colorization, bracket matching, and indent guides.
use edoctsur_editor::{
    BracketInfo, GuideLine, LanguageConfig, NoKinds, TokenKinds, brackets_in, indent_guides,
    matching_bracket,
};
use edoctsur_text::{Buffer, Position, Range, StandardTokenType};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Instant;

const FIXTURES: &[(&str, &str)] = &[
    ("rust.json", include_str!("golden/brackets-guides/rust.json")),
    ("cpp.json", include_str!("golden/brackets-guides/cpp.json")),
    ("cpp_comment.json", include_str!("golden/brackets-guides/cpp_comment.json")),
    ("python.json", include_str!("golden/brackets-guides/python.json")),
    ("json.json", include_str!("golden/brackets-guides/json.json")),
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf()
}

fn parse_range(v: &Value) -> Range {
    let a = v.as_array().unwrap();
    Range {
        start: Position { line: a[0].as_u64().unwrap() as u32, column: a[1].as_u64().unwrap() as u32 },
        end: Position { line: a[2].as_u64().unwrap() as u32, column: a[3].as_u64().unwrap() as u32 },
    }
}

fn rust_config() -> LanguageConfig {
    let path = repo_root().join("assets/extensions/rust/language-configuration.json");
    LanguageConfig::parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

struct StubKinds {
    spans: Vec<(u32, u32, u32, StandardTokenType)>,
}

impl TokenKinds for StubKinds {
    fn kind_at(&self, p: Position) -> StandardTokenType {
        for &(line, start, end, kind) in &self.spans {
            if p.line == line && p.column >= start && p.column < end {
                return kind;
            }
        }
        StandardTokenType::Other
    }
}

#[test]
fn brackets_and_guides_goldens_match_code_oss() {
    let ext_root = repo_root().join("assets/extensions");
    let fixture_root = repo_root().join("crates/syntax/tests/golden/colorize/fixtures");
    let mut failures = Vec::new();
    let mut checked_brackets = 0usize;
    let mut checked_matches = 0usize;
    let mut checked_guides = 0usize;

    for (name, json) in FIXTURES {
        let f: Value = serde_json::from_str(json).unwrap();
        let cfg_text = std::fs::read_to_string(ext_root.join(f["config"].as_str().unwrap())).unwrap();
        let cfg = LanguageConfig::parse(&cfg_text).unwrap();
        let fixture_bytes = std::fs::read(fixture_root.join(f["fixture"].as_str().unwrap())).unwrap();
        let buf = Buffer::from_bytes(&fixture_bytes).unwrap();
        let tab_size = f["tab_size"].as_u64().unwrap() as u32;
        let line_count = buf.line_count();

        // 1. Brackets over whole document
        let want_brackets: Vec<BracketInfo> = f["brackets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| BracketInfo {
                range: parse_range(&b["range"]),
                depth: b["nestingLevel"].as_i64().unwrap().max(0) as u32,
                unmatched: b["isInvalid"].as_bool().unwrap(),
            })
            .collect();
        let got_brackets = brackets_in(&buf, &cfg, &NoKinds, 0..line_count);
        checked_brackets += want_brackets.len();
        if got_brackets != want_brackets {
            failures.push(format!(
                "{name} brackets mismatch (got {} vs want {}): first diff {:?} vs {:?}",
                got_brackets.len(),
                want_brackets.len(),
                got_brackets.iter().zip(want_brackets.iter()).find(|(a, b)| a != b),
                if got_brackets.len() != want_brackets.len() {
                    Some((got_brackets.last(), want_brackets.last()))
                } else {
                    None
                }
            ));
        }

        // Also check a sub-range slice produces the exact subset of brackets on those lines.
        if line_count > 4 {
            let sub = 2..(line_count - 1);
            let got_sub = brackets_in(&buf, &cfg, &NoKinds, sub.clone());
            let want_sub: Vec<BracketInfo> = want_brackets
                .iter()
                .copied()
                .filter(|b| b.range.start.line >= sub.start && b.range.start.line < sub.end)
                .collect();
            if got_sub != want_sub {
                failures.push(format!("{name} brackets_in sub-range {sub:?} mismatch"));
            }
        }

        // 2. matchBracket at every recorded position
        for m in f["matches"].as_array().unwrap() {
            checked_matches += 1;
            let at_arr = m["at"].as_array().unwrap();
            let at = Position {
                line: at_arr[0].as_u64().unwrap() as u32,
                column: at_arr[1].as_u64().unwrap() as u32,
            };
            let want = m["pair"].as_array().map(|p| (parse_range(&p[0]), parse_range(&p[1])));
            let got = matching_bracket(&buf, &cfg, &NoKinds, at);
            if got != want {
                failures.push(format!("{name} matching_bracket({at:?}): got {got:?} != want {want:?}"));
            }
        }

        // 3. Indent guides + active indent guide for every cursor line
        let want_levels: Vec<u32> =
            f["guides"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u32).collect();
        for ag in f["active_guides"].as_array().unwrap() {
            checked_guides += 1;
            let cursor_line = ag["cursor_line"].as_u64().unwrap() as u32;
            let start_line = ag["start_line"].as_u64().unwrap() as u32;
            let end_line = ag["end_line"].as_u64().unwrap() as u32;
            let indent = ag["indent"].as_u64().unwrap() as u32;

            let want_lines: Vec<GuideLine> = (0..line_count)
                .map(|l| GuideLine {
                    levels: want_levels[l as usize],
                    active: (indent > 0 && l >= start_line && l <= end_line).then(|| indent - 1),
                })
                .collect();
            let got_lines = indent_guides(&buf, tab_size, cfg.off_side, 0..line_count, cursor_line);
            if got_lines != want_lines {
                failures.push(format!(
                    "{name} indent_guides(cursor={cursor_line}) mismatch: first diff {:?}",
                    got_lines
                        .iter()
                        .enumerate()
                        .zip(want_lines.iter())
                        .find(|((_, g), w)| g != w)
                ));
                break;
            }
        }

        // Also verify sub-range indent_guides equals the sliced full-range result.
        if line_count > 4 {
            let sub = 2..(line_count - 1);
            let cursor_line = line_count / 2;
            let full = indent_guides(&buf, tab_size, cfg.off_side, 0..line_count, cursor_line);
            let got_sub = indent_guides(&buf, tab_size, cfg.off_side, sub.clone(), cursor_line);
            if got_sub != full[sub.start as usize..sub.end as usize] {
                failures.push(format!("{name} indent_guides sub-range {sub:?} mismatch"));
            }
        }
    }

    assert!(checked_brackets >= 100 && checked_matches >= 300 && checked_guides >= 150);
    assert!(
        failures.is_empty(),
        "{} golden failures:\n{}",
        failures.len(),
        failures.iter().take(30).cloned().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn brackets_in_strings_are_ignored() {
    let cfg = rust_config();
    let text = "fn main() {\n    let s = \"(\";\n    let c = 1; // ]\n}\n";
    let buf = Buffer::from_bytes(text.as_bytes()).unwrap();
    // Line 1: `"` at 12, `(` at 13, `"` at 14 -> string span 12..15.
    // Line 2: `// ]` at 15..19 -> comment span 15..19.
    let kinds = StubKinds {
        spans: vec![
            (1, 12, 15, StandardTokenType::String),
            (2, 15, 19, StandardTokenType::Comment),
        ],
    };

    let got = brackets_in(&buf, &cfg, &kinds, 0..buf.line_count());
    let mk = |l, c, d, unmatched| BracketInfo {
        range: Range { start: Position { line: l, column: c }, end: Position { line: l, column: c + 1 } },
        depth: d,
        unmatched,
    };
    assert_eq!(got, vec![mk(0, 7, 0, false), mk(0, 8, 0, false), mk(0, 10, 0, false), mk(3, 0, 0, false)]);

    // Cursor at `(` inside the string must not match anything.
    assert_eq!(matching_bracket(&buf, &cfg, &kinds, Position { line: 1, column: 13 }), None);
    assert_eq!(matching_bracket(&buf, &cfg, &kinds, Position { line: 1, column: 14 }), None);
    // Cursor at `{` on line 0 matches `}` on line 3.
    assert_eq!(
        matching_bracket(&buf, &cfg, &kinds, Position { line: 0, column: 10 }),
        Some((
            Range { start: Position { line: 0, column: 10 }, end: Position { line: 0, column: 11 } },
            Range { start: Position { line: 3, column: 0 }, end: Position { line: 3, column: 1 } },
        ))
    );
}

#[test]
fn utf16_columns_before_brackets() {
    let cfg = rust_config();
    // "let 🦀 = (1);" -> "let " (4) + "🦀" (2 UTF-16 units) + " = " (3) = col 9 for '(' and col 11 for ')'.
    let buf = Buffer::from_bytes("let 🦀 = (1);".as_bytes()).unwrap();
    let got = brackets_in(&buf, &cfg, &NoKinds, 0..1);
    assert_eq!(
        got,
        vec![
            BracketInfo {
                range: Range { start: Position { line: 0, column: 9 }, end: Position { line: 0, column: 10 } },
                depth: 0,
                unmatched: false,
            },
            BracketInfo {
                range: Range { start: Position { line: 0, column: 11 }, end: Position { line: 0, column: 12 } },
                depth: 0,
                unmatched: false,
            },
        ]
    );
    assert_eq!(
        matching_bracket(&buf, &cfg, &NoKinds, Position { line: 0, column: 9 }),
        Some((got[0].range, got[1].range))
    );
}

#[test]
fn crossing_and_unmatched_brackets() {
    let cfg = rust_config();
    let buf = Buffer::from_bytes(b"{[(])}").unwrap();
    let got = brackets_in(&buf, &cfg, &NoKinds, 0..1);
    let depths: Vec<(u32, u32, bool)> = got.iter().map(|b| (b.range.start.column, b.depth, b.unmatched)).collect();
    assert_eq!(depths, vec![(0, 0, false), (1, 1, false), (2, 2, true), (3, 1, false), (4, 0, true), (5, 0, false)]);

    // At col 2 (`[|(`): after cursor is unmatched `(`, so falls back to matched `[` before cursor.
    assert_eq!(
        matching_bracket(&buf, &cfg, &NoKinds, Position { line: 0, column: 2 }),
        Some((got[1].range, got[3].range))
    );
    // At col 4 (`]|)`): after cursor is unmatched `)`, so falls back to matched `]` before cursor.
    assert_eq!(
        matching_bracket(&buf, &cfg, &NoKinds, Position { line: 0, column: 4 }),
        Some((got[1].range, got[3].range))
    );
}

#[test]
fn checkpoint_cache_matches_across_edits_and_token_kinds() {
    let cfg = rust_config();
    let mut text = String::from("fn outer() {\n");
    for i in 0..700u32 {
        text.push_str(&format!("    let x_{i} = (1 + 2);\n"));
    }
    text.push_str("    let s = \"{\";\n");
    text.push_str("    let y = (3);\n");
    text.push_str("}\n");
    let mut buf = Buffer::from_bytes(text.as_bytes()).unwrap();

    // Line 701 has `let s = "{";` (depth 1 under `outer`), line 702 has `(3)` (depth 2 if `{` wasn't ignored!).
    let got_no_kinds = brackets_in(&buf, &cfg, &NoKinds, 701..704);
    // With NoKinds, `{` on line 701 is treated as an open brace at depth 1, so `(` on 702 is depth 2,
    // and `}` on 703 closes `{` on 701 (leaving outer `{` unclosed).
    assert_eq!(got_no_kinds[0].depth, 1);
    assert_eq!(got_no_kinds[1].depth, 2);

    // With StubKinds marking `"{` on line 701 as String, `(` on 702 must be depth 1 (not stale cache!).
    let kinds = StubKinds { spans: vec![(701, 12, 15, StandardTokenType::String)] };
    let got_with_kinds = brackets_in(&buf, &cfg, &kinds, 701..704);
    assert_eq!(got_with_kinds.len(), 3); // `(`, `)`, `}`
    assert_eq!(got_with_kinds[0].depth, 1);
    assert_eq!(got_with_kinds[2].depth, 0);
    assert!(!got_with_kinds[2].unmatched);

    // matching_bracket on closing `}` at line 703 must match `outer`'s `{` on line 0 across checkpoints.
    let m = matching_bracket(&buf, &cfg, &kinds, Position { line: 703, column: 0 });
    assert_eq!(
        m,
        Some((
            Range { start: Position { line: 0, column: 11 }, end: Position { line: 0, column: 12 } },
            Range { start: Position { line: 703, column: 0 }, end: Position { line: 703, column: 1 } },
        ))
    );

    // Editing line 0 to add another `{` must invalidate the checkpoint cache.
    buf.apply(
        &[edoctsur_text::Edit {
            range: Range { start: Position { line: 0, column: 12 }, end: Position { line: 0, column: 12 } },
            text: "{".to_string(),
        }],
        false,
    );
    let after_edit = brackets_in(&buf, &cfg, &NoKinds, 600..601);
    assert_eq!(after_edit[0].depth, 2);
}

#[test]
fn multi_char_brackets_and_empty_inputs() {
    let cfg = LanguageConfig::parse(r#"{ "brackets": [["<!--", "-->"], ["(", ")"]] }"#).unwrap();
    let buf = Buffer::from_bytes(b"<!-- (x) -->").unwrap();
    let got = brackets_in(&buf, &cfg, &NoKinds, 0..1);
    assert_eq!(got.len(), 4);
    assert_eq!(got[0].range, Range { start: Position { line: 0, column: 0 }, end: Position { line: 0, column: 4 } });
    assert_eq!(got[0].depth, 0);
    assert_eq!(got[1].depth, 1);
    assert_eq!(got[3].range, Range { start: Position { line: 0, column: 9 }, end: Position { line: 0, column: 12 } });
    assert_eq!(
        matching_bracket(&buf, &cfg, &NoKinds, Position { line: 0, column: 2 }),
        Some((got[0].range, got[3].range))
    );

    // Empty buffer & empty config never panic.
    let empty_buf = Buffer::new();
    let empty_cfg = LanguageConfig::default();
    assert!(brackets_in(&empty_buf, &empty_cfg, &NoKinds, 0..5).is_empty());
    assert_eq!(matching_bracket(&empty_buf, &empty_cfg, &NoKinds, Position { line: 0, column: 0 }), None);
    assert_eq!(indent_guides(&empty_buf, 0, false, 0..1, 0), vec![GuideLine { levels: 0, active: None }]);
}

#[test]
#[ignore]
fn bench_brackets_100k_rust_lines() {
    let cfg = rust_config();
    let mut text = String::with_capacity(4 * 1024 * 1024);
    for i in 0..20_000u32 {
        text.push_str(&format!("fn func_{i}(a: Vec<(u32, u32)>) {{\n"));
        text.push_str("    if let Some(x) = a.get(0) {\n");
        text.push_str("        let y = [x.0 + (x.1 * 2)];\n");
        text.push_str("    }\n");
        text.push_str("}\n");
    }
    let buf = Buffer::from_bytes(text.as_bytes()).unwrap();
    assert_eq!(buf.line_count(), 100_001);

    let vis = 99_900..99_960;
    let cold_start = Instant::now();
    let cold_count = brackets_in(&buf, &cfg, &NoKinds, vis.clone()).len();
    let cold_ms = cold_start.elapsed().as_secs_f64() * 1000.0;

    let iters = 100u32;
    let warm_start = Instant::now();
    let mut count = 0usize;
    for _ in 0..iters {
        count = brackets_in(&buf, &cfg, &NoKinds, vis.clone()).len();
    }
    let warm_ms = warm_start.elapsed().as_secs_f64() * 1000.0 / iters as f64;
    eprintln!(
        "bench_brackets_100k_rust_lines: {count} brackets in visible window, cold {cold_ms:.3} ms, warm avg {warm_ms:.4} ms over {iters} runs"
    );
    assert_eq!(count, cold_count);
    assert!(count > 0);
}
