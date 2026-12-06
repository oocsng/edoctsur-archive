//! Replays the cases written by tools/golden/fuzzy.mjs (Code-OSS's own fuzzyScore) against `fuzzy_score`.
use edoctsur_editor::fuzzy::fuzzy_score;
use serde_json::Value;

#[test]
fn fuzzy_matches_code_oss_on_every_golden_case() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("golden/fuzzy.json")).unwrap();
    assert!(cases.len() >= 300);
    let mut matching = 0;
    for c in &cases {
        let (pattern, word, weak) = (c["pattern"].as_str().unwrap(), c["word"].as_str().unwrap(), c["weak"].as_bool().unwrap());
        let want_matches: Vec<u32> = c["matches"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u32).collect();
        let want = c["score"].as_i64().map(|s| (s as i32, want_matches));
        matching += usize::from(want.is_some());
        assert_eq!(fuzzy_score(pattern, word, weak), want, "pattern {pattern:?} in {word:?}, weak: {weak}");
    }
    assert!(matching > 100, "the golden file should hold mostly matching cases");
}
