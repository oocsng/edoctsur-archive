use edoctsur_workbench::json_edit::{JsonFormat, Seg, set_property};
use serde_json::Value;

#[test]
fn json_edit_golden() {
    let raw = include_str!("golden/json_edit.json");
    let cases: Vec<Value> = serde_json::from_str(raw).expect("valid golden json");
    for case in &cases {
        let name = case["name"].as_str().expect("case name");
        let text = case["text"].as_str().expect("case text");
        let remove = case["remove"].as_bool().expect("case remove");
        let tab_size = case["tabSize"].as_u64().expect("case tabSize") as u32;
        let insert_spaces = case["insertSpaces"].as_bool().expect("case insertSpaces");
        let eol = match case["eol"].as_str().expect("case eol") {
            "\r\n" => "\r\n",
            "\n" => "\n",
            other => panic!("unexpected eol in case {name}: {other:?}"),
        };
        let expected = case["expected"].as_str().expect("case expected");

        let path_vals = case["path"].as_array().expect("case path");
        let path: Vec<Seg<'_>> = path_vals
            .iter()
            .map(|seg| {
                if let Some(key) = seg.as_str() {
                    Seg::Key(key)
                } else if let Some(idx) = seg.as_i64() {
                    Seg::Index(idx)
                } else {
                    panic!("unexpected path segment in case {name}: {seg:?}");
                }
            })
            .collect();

        let value = if remove { None } else { Some(&case["value"]) };
        let fmt = JsonFormat {
            tab_size,
            insert_spaces,
            eol,
        };

        let actual = set_property(text, &path, value, fmt);
        assert_eq!(
            actual.as_deref(),
            Ok(expected),
            "golden case `{name}` failed:\n--- actual ---\n{actual:?}\n--- expected ---\n{expected:?}"
        );
    }
}
