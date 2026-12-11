//! Settings search matching and ranking, verified against Code-OSS's `SettingMatches` golden.
use crate::settings_schema::{Control, SettingDef, schema};
use edoctsur_editor::filters::matches_words;
use serde_json::{Map, Value};

pub const MATCH_NONE: u32 = 0;
pub const MATCH_NON_CONTIGUOUS_QUERY_IN_ID: u32 = 4;
pub const MATCH_DESCRIPTION_OR_VALUE: u32 = 8;
pub const MATCH_NON_CONTIGUOUS_WORDS_IN_LABEL: u32 = 16;
pub const MATCH_CONTIGUOUS_WORDS_IN_LABEL: u32 = 32;
pub const MATCH_CONTIGUOUS_QUERY_IN_ID: u32 = 64;
pub const MATCH_ALL_WORDS_IN_LABEL: u32 = 128;
pub const MATCH_EXACT: u32 = 256;

const KEY_MATCH_TYPES: u32 = MATCH_ALL_WORDS_IN_LABEL
    | MATCH_CONTIGUOUS_QUERY_IN_ID
    | MATCH_CONTIGUOUS_WORDS_IN_LABEL
    | MATCH_NON_CONTIGUOUS_WORDS_IN_LABEL
    | MATCH_NON_CONTIGUOUS_QUERY_IN_ID;

const STRONG_KEY_MATCH_TYPES: u32 = MATCH_ALL_WORDS_IN_LABEL
    | MATCH_CONTIGUOUS_QUERY_IN_ID
    | MATCH_CONTIGUOUS_WORDS_IN_LABEL
    | MATCH_NON_CONTIGUOUS_WORDS_IN_LABEL;

/// Turns a setting key like `editor.fontSize` into lowercase space-separated words (`"editor font size"`).
pub(crate) fn key_to_label(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 8);
    let mut prev: Option<char> = None;
    for c in key.chars() {
        if matches!(c, '-' | '.' | '_') {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            prev = Some(' ');
            continue;
        }
        if let Some(p) = prev {
            let boundary = (p.is_lowercase() && c.is_uppercase())
                || (p.is_alphabetic() && c.is_ascii_digit())
                || (p.is_ascii_digit() && c.is_alphabetic());
            if boundary && !out.ends_with(' ') {
                out.push(' ');
            }
        }
        for lc in c.to_lowercase() {
            out.push(lc);
        }
        prev = Some(c);
    }
    out.trim().to_string()
}

/// Case-insensitive subsequence check (used for `NonContiguousQueryInSettingId`).
fn is_subsequence_ignore_case(needle: &str, haystack: &str) -> bool {
    let mut h_chars = haystack.chars().flat_map(char::to_lowercase);
    for nc in needle.chars().flat_map(char::to_lowercase) {
        if !h_chars.any(|hc| hc == nc) {
            return false;
        }
    }
    true
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn value_matches_word(val: &Value, word_lower: &str) -> bool {
    match val {
        Value::String(s) => s.to_lowercase().contains(word_lower),
        Value::Bool(b) => (if *b { "true" } else { "false" }).contains(word_lower),
        Value::Number(n) => n.to_string().contains(word_lower),
        _ => false,
    }
}

fn description_or_value_matches(words: &[&str], def: &SettingDef) -> bool {
    if words.is_empty() {
        return false;
    }
    let desc_lower = def.description.to_lowercase();
    let all_in_desc = words.iter().all(|w| desc_lower.contains(&w.to_lowercase()));
    if all_in_desc {
        return true;
    }
    if let Control::Enum { values, .. } = &def.control
        && words.iter().all(|w| {
            let wl = w.to_lowercase();
            values.iter().any(|v| value_matches_word(v, &wl))
        })
    {
        return true;
    }
    words.iter().all(|w| value_matches_word(&def.default, &w.to_lowercase()))
}

/// Computes Code-OSS `SettingMatches`'s `(matchType, keyMatchScore)` for a single setting.
pub(crate) fn setting_matches(query: &str, def: &SettingDef) -> (u32, u32) {
    let query = query.trim();
    if query.is_empty() {
        return (MATCH_NONE, 0);
    }
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return (MATCH_NONE, 0);
    }

    let label = key_to_label(&def.key);
    let label_words: Vec<&str> = label.split_whitespace().collect();
    let mut match_type = MATCH_NONE;
    let mut key_match_score = 0u32;

    // 1. Word-level matching in the setting label.
    let contiguous_hits = words
        .iter()
        .filter(|&&w| {
            let wl = w.to_lowercase();
            label_words.iter().any(|lw| lw.starts_with(&wl))
        })
        .count() as u32;

    let non_contiguous_hits = words
        .iter()
        .filter(|&&w| matches_words(w, &label, false).is_some())
        .count() as u32;

    if contiguous_hits as usize == words.len() {
        match_type |= MATCH_ALL_WORDS_IN_LABEL;
    } else if words.len() >= 2 && contiguous_hits >= 2 {
        match_type |= MATCH_CONTIGUOUS_WORDS_IN_LABEL;
        key_match_score = contiguous_hits;
    } else if words.len() >= 2 && non_contiguous_hits >= 2 {
        match_type |= MATCH_NON_CONTIGUOUS_WORDS_IN_LABEL;
        key_match_score = non_contiguous_hits;
    }

    // 2. Contiguous query match in setting id (or contiguous words in label).
    if contains_ignore_case(&def.key, query) || matches_words(query, &label, true).is_some() {
        match_type |= MATCH_CONTIGUOUS_QUERY_IN_ID;
    }

    // 3. Fallback: non-contiguous subsequence in setting id + description/value match.
    if (match_type & STRONG_KEY_MATCH_TYPES) == 0 {
        if !query.contains(char::is_whitespace) && is_subsequence_ignore_case(query, &def.key) {
            match_type |= MATCH_NON_CONTIGUOUS_QUERY_IN_ID;
        }
        if description_or_value_matches(&words, def) {
            match_type |= MATCH_DESCRIPTION_OR_VALUE;
        }
    }

    (match_type, key_match_score)
}

/// Formats the header result count string (Code-OSS exact text).
pub(crate) fn count_text(count: usize) -> String {
    match count {
        0 => "No Settings Found".to_string(),
        1 => "1 Setting Found".to_string(),
        n => format!("{n} Settings Found"),
    }
}

/// Searches all supported settings (built-in plus `extra` extension settings) for `query`.
pub(crate) fn search_settings_with_extras(
    query: &str,
    user: &Map<String, Value>,
    extra: &[SettingDef],
) -> Vec<String> {
    let mut only_modified = false;
    let mut id_filter: Option<String> = None;
    let mut rest = Vec::new();

    for token in query.split_whitespace() {
        if token.eq_ignore_ascii_case("@modified") {
            only_modified = true;
        } else if let Some(id) = token.strip_prefix("@id:").or_else(|| token.strip_prefix("@ID:")) {
            if !id.is_empty() {
                id_filter = Some(id.to_string());
            }
        } else {
            rest.push(token);
        }
    }

    let remaining_query = rest.join(" ");
    let all = || schema().settings.iter().chain(extra.iter());

    if let Some(target_id) = id_filter {
        let mut out: Vec<&SettingDef> = all()
            .filter(|def| {
                def.key.eq_ignore_ascii_case(&target_id)
                    && (!only_modified || user.contains_key(&def.key))
            })
            .collect();
        out.sort_by_key(|d| d.order);
        return out.into_iter().map(|d| d.key.clone()).collect();
    }

    if remaining_query.is_empty() {
        if !only_modified {
            let mut out: Vec<&SettingDef> = all().collect();
            out.sort_by_key(|d| d.order);
            return out.into_iter().map(|d| d.key.clone()).collect();
        }
        let mut out: Vec<&SettingDef> = all().filter(|d| user.contains_key(&d.key)).collect();
        out.sort_by_key(|d| d.order);
        return out.into_iter().map(|d| d.key.clone()).collect();
    }

    let mut raw: Vec<(&SettingDef, u32, u32)> = Vec::new();
    let mut top_key_match_type = 0u32;

    for def in all() {
        if only_modified && !user.contains_key(&def.key) {
            continue;
        }
        let (mut mt, score) = setting_matches(&remaining_query, def);
        if remaining_query.eq_ignore_ascii_case(&def.key) {
            mt |= MATCH_EXACT;
        }
        if mt != MATCH_NONE {
            let key_bits = mt & KEY_MATCH_TYPES;
            if key_bits > top_key_match_type {
                top_key_match_type = key_bits;
            }
            raw.push((def, mt, score));
        }
    }

    // Keep a match when `matchType & topKeyMatchType != 0`, or it has DescriptionOrValueMatch, or ExactMatch.
    raw.retain(|&(_, mt, _)| {
        (mt & MATCH_EXACT) != 0
            || (mt & MATCH_DESCRIPTION_OR_VALUE) != 0
            || (top_key_match_type != 0 && (mt & top_key_match_type) != 0)
    });

    raw.sort_by(|&(da, mta, sa), &(db, mtb, sb)| {
        mtb.cmp(&mta)
            .then_with(|| {
                let word_label_mask = MATCH_CONTIGUOUS_WORDS_IN_LABEL | MATCH_NON_CONTIGUOUS_WORDS_IN_LABEL;
                if (mta & word_label_mask) != 0 && (mtb & word_label_mask) != 0 {
                    sb.cmp(&sa)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| da.order.cmp(&db.order))
    });

    raw.into_iter().map(|(d, _, _)| d.key.clone()).collect()
}

/// Searches all supported settings for `query` (without `@modified` user context).
#[cfg(test)]
pub(crate) fn search_settings(query: &str) -> Vec<&'static str> {
    search_settings_with_user(query, &Map::new())
}

/// Searches all supported settings for `query`, handling `@modified` and `@id:<key>` filters.
#[cfg(test)]
pub(crate) fn search_settings_with_user(query: &str, user: &Map<String, Value>) -> Vec<&'static str> {
    let mut only_modified = false;
    let mut id_filter: Option<String> = None;
    let mut rest = Vec::new();

    for token in query.split_whitespace() {
        if token.eq_ignore_ascii_case("@modified") {
            only_modified = true;
        } else if let Some(id) = token.strip_prefix("@id:").or_else(|| token.strip_prefix("@ID:")) {
            if !id.is_empty() {
                id_filter = Some(id.to_string());
            }
        } else {
            rest.push(token);
        }
    }

    let remaining_query = rest.join(" ");
    let all = &schema().settings;

    if let Some(target_id) = id_filter {
        let mut out: Vec<&'static SettingDef> = all
            .iter()
            .filter(|def| {
                def.key.eq_ignore_ascii_case(&target_id)
                    && (!only_modified || user.contains_key(&def.key))
            })
            .collect();
        out.sort_by_key(|d| d.order);
        return out.into_iter().map(|d| d.key.as_str()).collect();
    }

    if remaining_query.is_empty() {
        if !only_modified {
            let mut out: Vec<&'static SettingDef> = all.iter().collect();
            out.sort_by_key(|d| d.order);
            return out.into_iter().map(|d| d.key.as_str()).collect();
        }
        let mut out: Vec<&'static SettingDef> = all.iter().filter(|d| user.contains_key(&d.key)).collect();
        out.sort_by_key(|d| d.order);
        return out.into_iter().map(|d| d.key.as_str()).collect();
    }

    let mut raw: Vec<(&'static SettingDef, u32, u32)> = Vec::new();
    let mut top_key_match_type = 0u32;

    for def in all {
        if only_modified && !user.contains_key(&def.key) {
            continue;
        }
        let (mut mt, score) = setting_matches(&remaining_query, def);
        if remaining_query.eq_ignore_ascii_case(&def.key) {
            mt |= MATCH_EXACT;
        }
        if mt != MATCH_NONE {
            let key_bits = mt & KEY_MATCH_TYPES;
            if key_bits > top_key_match_type {
                top_key_match_type = key_bits;
            }
            raw.push((def, mt, score));
        }
    }

    // Keep a match when `matchType & topKeyMatchType != 0`, or it has DescriptionOrValueMatch, or ExactMatch.
    raw.retain(|&(_, mt, _)| {
        (mt & MATCH_EXACT) != 0
            || (mt & MATCH_DESCRIPTION_OR_VALUE) != 0
            || (top_key_match_type != 0 && (mt & top_key_match_type) != 0)
    });

    raw.sort_by(|&(da, mta, sa), &(db, mtb, sb)| {
        mtb.cmp(&mta)
            .then_with(|| {
                let word_label_mask = MATCH_CONTIGUOUS_WORDS_IN_LABEL | MATCH_NON_CONTIGUOUS_WORDS_IN_LABEL;
                if (mta & word_label_mask) != 0 && (mtb & word_label_mask) != 0 {
                    sb.cmp(&sa)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| da.order.cmp(&db.order))
    });

    raw.into_iter().map(|(d, _, _)| d.key.as_str()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_schema::def;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct GoldenFile {
        cases: Vec<GoldenCase>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct GoldenCase {
        query: String,
        key: String,
        match_type: u32,
        key_match_score: u32,
    }

    #[test]
    fn setting_matches_golden() {
        let raw = include_str!("../../tests/golden/settings_search.json");
        let golden: GoldenFile = serde_json::from_str(raw).expect("valid settings_search.json");
        let mut mismatches = Vec::new();
        for case in &golden.cases {
            let d = def(&case.key).unwrap_or_else(|| panic!("missing setting {}", case.key));
            let got = setting_matches(&case.query, d);
            let want = (case.match_type, case.key_match_score);
            if got != want {
                mismatches.push(format!(
                    "query={:?} key={:?}: got {:?}, expected {:?}",
                    case.query, case.key, got, want
                ));
            }
        }
        assert!(
            mismatches.is_empty(),
            "{} mismatches out of {}:\n{}",
            mismatches.len(),
            golden.cases.len(),
            mismatches.iter().take(20).cloned().collect::<Vec<_>>().join("\n")
        );
    }

    #[test]
    fn search_filters_and_orders() {
        let font_size = search_settings("font size");
        assert_eq!(font_size.first().copied(), Some("editor.fontSize"));

        assert!(search_settings("xyz").is_empty());

        let mut user = Map::new();
        user.insert("editor.fontSize".into(), serde_json::json!(16));
        user.insert("search.smartCase".into(), serde_json::json!(true));
        let modified = search_settings_with_user("@modified", &user);
        assert_eq!(modified, vec!["editor.fontSize", "search.smartCase"]);

        assert_eq!(search_settings("@id:editor.find.loop"), vec!["editor.find.loop"]);
    }

    #[test]
    fn count_text_formats_exact_strings() {
        let font_count = search_settings("font").len();
        assert!(font_count > 1);
        assert_eq!(count_text(font_count), format!("{font_count} Settings Found"));
        assert_eq!(count_text(1), "1 Setting Found");
        assert_eq!(count_text(0), "No Settings Found");
    }
}
