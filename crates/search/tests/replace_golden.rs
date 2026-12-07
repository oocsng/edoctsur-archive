//! Replays the cases written by tools/golden/replace-pattern.mjs (Code-OSS's parseReplaceString)
//! against `ReplacePattern::parse` + `expand`.
use edoctsur_search::{ReplacePattern, TextQuery};
use serde_json::Value;

#[test]
fn replace_golden() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("golden/replace.json")).unwrap();
    assert!(cases.len() >= 200);
    for c in &cases {
        let regex = c["regex"].as_str().unwrap();
        let input = c["input"].as_str().unwrap();
        let replace = c["replace"].as_str().unwrap();
        let want = c["expected"].as_str().unwrap();

        let query = TextQuery { pattern: regex.into(), is_regex: true, match_case: true, whole_word: false };
        let matcher = query.compile("").unwrap_or_else(|e| panic!("regex {regex:?} failed to compile: {e}"));
        let pat = ReplacePattern::parse(replace, true);
        let got = pat.expand(&matcher, input);
        assert_eq!(got, want, "regex={regex:?} input={input:?} replace={replace:?}");
    }
}
