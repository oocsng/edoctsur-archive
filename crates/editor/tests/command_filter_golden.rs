//! Replays the cases written by tools/golden/command-filter.mjs (Code-OSS's command palette WORD_FILTER)
//! against `matches_words_or_substring`.
use edoctsur_editor::filters::matches_words_or_substring;
use serde_json::Value;

#[test]
fn command_filter_golden() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("golden/command_filter.json")).unwrap();
    assert!(cases.len() >= 300);
    let mut matching = 0;
    for c in &cases {
        let (word, target) = (c["word"].as_str().unwrap(), c["target"].as_str().unwrap());
        let want: Option<Vec<(u32, u32)>> = c["matches"].as_array().map(|arr| {
            arr.iter()
                .map(|pair| {
                    let p = pair.as_array().unwrap();
                    (p[0].as_u64().unwrap() as u32, p[1].as_u64().unwrap() as u32)
                })
                .collect()
        });
        matching += usize::from(want.is_some());
        assert_eq!(matches_words_or_substring(word, target), want, "word {word:?} in {target:?}");
    }
    assert!(matching > 100, "the golden file should hold mostly matching cases");
}
