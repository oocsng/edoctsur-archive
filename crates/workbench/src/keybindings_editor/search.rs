//! Filtering and match highlighting for the Keyboard Shortcuts editor.
use crate::keybinding_rows::{KeybindingRow, Source, user_settings_label};
use crate::keymap::key_label;
use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RowMatch {
    pub index: usize,
    pub label_matches: Vec<Range<usize>>,
    pub command_matches: Vec<Range<usize>>,
    pub when_matches: Vec<Range<usize>>,
    pub source_matches: Vec<Range<usize>>,
}

/// Finds the first case-insensitive substring match of `needle` inside `haystack`,
/// returning valid UTF-8 byte bounds in `haystack`.
fn find_ci(haystack: &str, needle: &str) -> Option<Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle.as_bytes();
        if n.len() > h.len() {
            return None;
        }
        return h
            .windows(n.len())
            .position(|w| w.eq_ignore_ascii_case(n))
            .map(|start| start..start + n.len());
    }
    let needle_chars: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if needle_chars.is_empty() {
        return None;
    }
    let hay_chars: Vec<(usize, char)> = haystack.char_indices().collect();
    for start_ci in 0..hay_chars.len() {
        let mut ni = 0usize;
        let mut ci = start_ci;
        while ci < hay_chars.len() && ni < needle_chars.len() {
            let mut matched = true;
            for lc in hay_chars[ci].1.to_lowercase() {
                if ni < needle_chars.len() && lc == needle_chars[ni] {
                    ni += 1;
                } else {
                    matched = false;
                    break;
                }
            }
            if !matched {
                break;
            }
            ci += 1;
        }
        if ni == needle_chars.len() {
            let start_byte = hay_chars[start_ci].0;
            let end_byte = hay_chars.get(ci).map_or(haystack.len(), |&(b, _)| b);
            return Some(start_byte..end_byte);
        }
    }
    None
}

fn merge_ranges(ranges: &mut Vec<Range<usize>>) {
    if ranges.len() <= 1 {
        return;
    }
    ranges.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges.drain(..) {
        if let Some(last) = merged.last_mut()
            && r.start <= last.end
        {
            last.end = last.end.max(r.end);
        } else {
            merged.push(r);
        }
    }
    *ranges = merged;
}

fn key_matches_word(user_key: &str, display_key: &str, word: &str) -> bool {
    if find_ci(user_key, word).is_some() || find_ci(display_key, word).is_some() {
        return true;
    }
    if word.contains('+') {
        let parts: Vec<&str> = word.split('+').filter(|p| !p.is_empty()).collect();
        if !parts.is_empty() {
            return user_key.split(' ').any(|chord| {
                let tokens: Vec<&str> = chord.split('+').collect();
                parts.iter().all(|p| tokens.iter().any(|t| t.eq_ignore_ascii_case(p)))
            });
        }
    }
    false
}

/// Takes `name:value` (quotes allowed) out of `query`.
fn take_filter(query: &mut String, name: &str) -> Option<String> {
    let start = query.to_ascii_lowercase().find(name)?;
    let after = query[start + name.len()..].trim_start();
    let (value, rest) = match after.strip_prefix('"').and_then(|q| q.split_once('"')) {
        Some(quoted) => quoted,
        None => after.split_once(char::is_whitespace).unwrap_or((after, "")),
    };
    let (value, rest) = (value.to_lowercase(), rest.to_string());
    query.truncate(start);
    query.push_str(&rest);
    Some(value)
}

/// Filters `rows` by `query`, preserving row order and returning highlight ranges for each matching row.
/// `@source:` and `@ext:` narrow the rows first, as Code-OSS `keybindingsEditorModel.ts`.
pub(crate) fn search_rows(rows: &[KeybindingRow], query: &str) -> Vec<RowMatch> {
    let mut rest = query.to_string();
    let source = take_filter(&mut rest, "@source:").and_then(|s| match s.as_str() {
        "default" | "system" => Some(Source::System),
        "extension" => Some(Source::Extension),
        "user" => Some(Source::User),
        _ => None,
    });
    let extension = if source.is_none() { take_filter(&mut rest, "@ext:") } else { None };
    let mut found = match_rows(rows, &rest);
    found.retain(|m| {
        let row = &rows[m.index];
        source.is_none_or(|s| row.source == s)
            && extension.as_ref().is_none_or(|wanted| {
                row.extension.as_ref().is_some_and(|(id, name)| id == wanted || name.to_lowercase() == *wanted)
            })
    });
    found
}

fn match_rows(rows: &[KeybindingRow], query: &str) -> Vec<RowMatch> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return (0..rows.len())
            .map(|index| RowMatch { index, ..RowMatch::default() })
            .collect();
    }

    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let exact = trimmed[1..trimmed.len() - 1].trim();
        if exact.is_empty() {
            return (0..rows.len())
                .map(|index| RowMatch { index, ..RowMatch::default() })
                .collect();
        }
        return rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                let keys = row.keys.as_deref()?;
                let user_label = user_settings_label(keys);
                user_label
                    .eq_ignore_ascii_case(exact)
                    .then(|| RowMatch { index, ..RowMatch::default() })
            })
            .collect();
    }

    let words: Vec<&str> = trimmed.split_whitespace().collect();
    let mut out = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let mut m = RowMatch { index, ..RowMatch::default() };
        let user_key = row.keys.as_deref().map(user_settings_label);
        let display_key = row.keys.as_deref().map(key_label);
        let source_label = row.source_text();

        let mut all_matched = true;
        for &word in &words {
            let mut word_matched = false;
            if let Some(label) = row.label.as_deref()
                && let Some(r) = find_ci(label, word)
            {
                m.label_matches.push(r);
                word_matched = true;
            }
            if let Some(r) = find_ci(&row.command, word) {
                m.command_matches.push(r);
                word_matched = true;
            }
            if let Some(when) = row.when.as_deref()
                && let Some(r) = find_ci(when, word)
            {
                m.when_matches.push(r);
                word_matched = true;
            }
            if let Some(r) = find_ci(source_label, word) {
                m.source_matches.push(r);
                word_matched = true;
            }
            if let (Some(uk), Some(dk)) = (user_key.as_deref(), display_key.as_deref())
                && key_matches_word(uk, dk, word)
            {
                word_matched = true;
            }
            if !word_matched {
                all_matched = false;
                break;
            }
        }
        if all_matched {
            merge_ranges(&mut m.label_matches);
            merge_ranges(&mut m.command_matches);
            merge_ranges(&mut m.when_matches);
            merge_ranges(&mut m.source_matches);
            out.push(m);
        }
    }
    out
}

/// Filters `rows` by `query`, returning matching indices in row order.
#[allow(dead_code)]
pub(crate) fn filter_rows(rows: &[KeybindingRow], query: &str) -> Vec<usize> {
    search_rows(rows, query).into_iter().map(|m| m.index).collect()
}
