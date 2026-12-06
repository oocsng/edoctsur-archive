//! Replays the fixtures written by tools/golden/cursor.mjs (Code-OSS's own cursor code) against EditorState.
use edoctsur_editor::{Command, EditorState, Effect, Selection};
use edoctsur_text::{Buffer, Position};
use serde_json::Value;
use std::collections::BTreeMap;

const FIXTURES: &[(&str, &str)] = &[
    ("code.json", include_str!("golden/code.json")),
    ("unicode.json", include_str!("golden/unicode.json")),
    ("blank.json", include_str!("golden/blank.json")),
    ("long.json", include_str!("golden/long.json")),
    ("lines.json", include_str!("golden/lines.json")),
];

fn sel(a: &Value) -> Selection {
    let n: Vec<u32> = a.as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as u32).collect();
    Selection { anchor: Position { line: n[0], column: n[1] }, head: Position { line: n[2], column: n[3] } }
}

fn command(c: &Value) -> Command {
    let select = c["select"].as_bool().unwrap_or(false);
    let page = c["page"].as_u64().unwrap_or(1) as u32;
    let arg = || c["arg"].as_str().unwrap().to_string();
    match c["cmd"].as_str().unwrap() {
        "CursorLeft" => Command::CursorLeft { select },
        "CursorRight" => Command::CursorRight { select },
        "CursorUp" => Command::CursorUp { select },
        "CursorDown" => Command::CursorDown { select },
        "CursorWordStartLeft" => Command::CursorWordStartLeft { select },
        "CursorWordEndRight" => Command::CursorWordEndRight { select },
        "CursorHome" => Command::CursorHome { select },
        "CursorEnd" => Command::CursorEnd { select },
        "CursorTop" => Command::CursorTop { select },
        "CursorBottom" => Command::CursorBottom { select },
        "CursorPageUp" => Command::CursorPageUp { select, page },
        "CursorPageDown" => Command::CursorPageDown { select, page },
        "SelectAll" => Command::SelectAll,
        "Type" => Command::Type(arg()),
        "Paste" => Command::Paste {
            text: arg(),
            per_cursor: c.get("per_cursor").map(|v| v.as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect()),
            whole_line: c["whole_line"].as_bool().unwrap_or(false),
        },
        "DeleteLeft" => Command::DeleteLeft,
        "DeleteRight" => Command::DeleteRight,
        "DeleteWordLeft" => Command::DeleteWordLeft,
        "DeleteWordRight" => Command::DeleteWordRight,
        "Enter" => Command::Enter,
        "Tab" => Command::Tab,
        "Outdent" => Command::Outdent,
        "InsertCursorAbove" => Command::InsertCursorAbove,
        "InsertCursorBelow" => Command::InsertCursorBelow,
        "AddSelectionToNextFindMatch" => Command::AddSelectionToNextFindMatch,
        "RemoveSecondaryCursors" => Command::RemoveSecondaryCursors,
        "Cut" => Command::Cut,
        "Copy" => Command::Copy,
        other => panic!("unknown command {other}"),
    }
}

/// Runs one case; returns a description of the mismatch, if any.
fn check(text: &str, c: &Value) -> Option<String> {
    let mut st = EditorState::new(Buffer::from_bytes(text.as_bytes()).unwrap());
    let from: Vec<Selection> = c["from"].as_array().unwrap().iter().map(sel).collect();
    st.exec(Command::SetCursors(from));
    let mut effect = Effect::None;
    for _ in 0..c["repeat"].as_u64().unwrap_or(1) {
        effect = st.exec(command(c));
    }
    let mut got: Vec<Selection> = st.selections().to_vec();
    got.sort_by_key(|s| (s.start(), s.end()));
    let want: Vec<Selection> = c["to"].as_array().unwrap().iter().map(sel).collect();
    let primary = st.primary();
    let want_primary = want[c["primary"].as_u64().unwrap() as usize];
    let after = String::from_utf8(st.buffer.to_bytes()).unwrap();
    let want_text = c["text_after"].as_str().unwrap_or(text);
    let mut problems = vec![];
    if got != want {
        problems.push(format!("selections {got:?} != {want:?}"));
    } else if primary != want_primary {
        problems.push(format!("primary {primary:?} != {want_primary:?}"));
    }
    if after != want_text {
        problems.push(format!("text {after:?} != {want_text:?}"));
    }
    if let Some(cb) = c.get("clipboard") {
        // With several cursors Code-OSS reports the text as a list; only per_cursor is compared then.
        let want_text = cb["text"].as_str().map(str::to_string);
        let want_cb = (want_text.clone().unwrap_or_default(), cb["per_cursor"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect::<Vec<_>>(), cb["whole_line"].as_bool().unwrap());
        let got_cb = match effect {
            Effect::Clipboard { text, per_cursor, whole_line } => Some((text, per_cursor, whole_line)),
            Effect::None => None,
        };
        let same = got_cb.as_ref().is_some_and(|g| (want_text.is_none() || g.0 == want_cb.0) && g.1 == want_cb.1 && g.2 == want_cb.2);
        if !same {
            problems.push(format!("clipboard {got_cb:?} != {want_cb:?}"));
        }
    }
    (!problems.is_empty()).then(|| problems.join("; "))
}

#[test]
fn matches_code_oss() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let only = std::env::var("GOLDEN_CMD").ok();
    let mut by_cmd: BTreeMap<String, (usize, usize, Vec<String>)> = BTreeMap::new();
    let mut total = 0;
    for (file, json) in FIXTURES {
        let f: Value = serde_json::from_str(json).unwrap();
        let text = f["text"].as_str().unwrap();
        let cases = f["cases"].as_array().unwrap();
        assert!(cases.len() >= 40, "{file} has {} cases", cases.len());
        for (i, c) in cases.iter().enumerate() {
            let cmd = c["cmd"].as_str().unwrap();
            if only.as_deref().is_some_and(|o| o != cmd) {
                continue;
            }
            total += 1;
            let e = by_cmd.entry(cmd.to_string()).or_default();
            e.0 += 1;
            let result = std::panic::catch_unwind(|| check(text, c)).unwrap_or_else(|_| Some("panic".into()));
            if let Some(why) = result {
                e.1 += 1;
                if e.2.len() < 3 {
                    e.2.push(format!("  {file}#{i} {} select={} from={} arg={:?} repeat={}: {why}", cmd, c["select"], c["from"], c.get("arg"), c.get("repeat").unwrap_or(&Value::Null)));
                }
            }
        }
    }
    std::panic::set_hook(default_hook);
    let failed: usize = by_cmd.values().map(|e| e.1).sum();
    let mut report = String::new();
    for (cmd, (n, bad, ex)) in &by_cmd {
        if *bad > 0 {
            report += &format!("{cmd}: {bad}/{n} failed\n{}\n", ex.join("\n"));
        }
    }
    assert!(failed == 0, "{failed}/{total} golden cases failed\n{report}");
}
