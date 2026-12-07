//! Replays the cases written by tools/golden/quick-open.mjs (Code-OSS's fuzzyScorer)
//! against `edoctsur_editor::fuzzy_scorer`.
use edoctsur_editor::fuzzy_scorer::{ItemScore, compare_items, prepare_query, score_item};
use serde_json::Value;

struct Candidate {
    label: String,
    description: String,
    path: String,
}

fn parse_ranges(val: &Value) -> Vec<(u32, u32)> {
    val.as_array()
        .unwrap()
        .iter()
        .map(|pair| {
            let p = pair.as_array().unwrap();
            (p[0].as_u64().unwrap() as u32, p[1].as_u64().unwrap() as u32)
        })
        .collect()
}

#[test]
fn quick_open_golden() {
    let root: Value = serde_json::from_str(include_str!("golden/quick_open.json")).unwrap();
    let candidates: Vec<Candidate> = root["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| Candidate {
            label: c["label"].as_str().unwrap().to_string(),
            description: c["description"].as_str().unwrap().to_string(),
            path: c["path"].as_str().unwrap().to_string(),
        })
        .collect();
    let cases = root["cases"].as_array().unwrap();
    assert!(cases.len() >= 150);

    let mut matching_cases = 0usize;
    for case in cases {
        let query_str = case["query"].as_str().unwrap();
        let want_total = case["total"].as_u64().unwrap() as usize;
        let want_top = case["top"].as_array().unwrap();
        if !want_top.is_empty() {
            matching_cases += 1;
        }

        let q = prepare_query(query_str);
        let mut matched: Vec<(usize, ItemScore)> = candidates
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let s = score_item(&q, &c.label, &c.description, &c.path, true);
                (s.score > 0).then_some((i, s))
            })
            .collect();

        matched.sort_by(|(ia, sa), (ib, sb)| {
            let ca = &candidates[*ia];
            let cb = &candidates[*ib];
            compare_items(
                (sa, &ca.label, &ca.description, &ca.path),
                (sb, &cb.label, &cb.description, &cb.path),
                &q,
            )
        });

        assert_eq!(matched.len(), want_total, "query {query_str:?}: matched count mismatch");

        let got_top = &matched[..matched.len().min(20)];
        assert_eq!(got_top.len(), want_top.len(), "query {query_str:?}: top len mismatch");
        for (rank, ((idx, score), want)) in got_top.iter().zip(want_top.iter()).enumerate() {
            let want_idx = want["index"].as_u64().unwrap() as usize;
            let want_score = want["score"].as_i64().unwrap() as i32;
            let want_lm = parse_ranges(&want["labelMatch"]);
            let want_dm = parse_ranges(&want["descriptionMatch"]);
            assert_eq!(
                *idx, want_idx,
                "query {query_str:?} rank {rank}: got {} (score {}) vs want {} (score {want_score})",
                candidates[*idx].path, score.score, candidates[want_idx].path
            );
            assert_eq!(
                score.score, want_score,
                "query {query_str:?} rank {rank} ({}): score mismatch",
                candidates[*idx].path
            );
            assert_eq!(
                score.label_match, want_lm,
                "query {query_str:?} rank {rank} ({}): label_match mismatch",
                candidates[*idx].path
            );
            assert_eq!(
                score.description_match, want_dm,
                "query {query_str:?} rank {rank} ({}): description_match mismatch",
                candidates[*idx].path
            );
        }
    }
    assert!(matching_cases > 100);
}
