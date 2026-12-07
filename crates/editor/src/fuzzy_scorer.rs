//! Quick Open fuzzy file/item scorer.
//!
//! Reproduces the ranking and match ranges of Code-OSS's `fuzzyScorer` (`prepareQuery`,
//! `scoreItemFuzzy`, `compareItemsByFuzzyScore`), verified by `crates/editor/tests/quick_open_golden.rs`.
//! Text is compared in UTF-16 code units so returned `(start, end)` match ranges are UTF-16 offsets.

use std::cmp::Ordering;

const NO_MATCH: i32 = 0;
const PATH_PREFIX_SCORE: i32 = 1 << 18;
const LABEL_PREFIX_SCORE: i32 = 1 << 17;
const LABEL_SCORE: i32 = 1 << 16;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ItemScore {
    pub score: i32,
    pub label_match: Vec<(u32, u32)>,
    pub description_match: Vec<(u32, u32)>,
}

#[derive(Clone, Debug)]
struct PreparedQueryPiece {
    normalized: Vec<u16>,
    normalized_lower: Vec<u16>,
    contains_path_separator: bool,
    expect_contiguous_match: bool,
}

#[derive(Clone, Debug)]
pub struct PreparedQuery {
    piece: PreparedQueryPiece,
    values: Option<Vec<PreparedQueryPiece>>,
}

#[cfg(windows)]
const NATIVE_SEP: u16 = b'\\' as u16;
#[cfg(not(windows))]
const NATIVE_SEP: u16 = b'/' as u16;

fn is_path_sep(u: u16) -> bool {
    u == b'/' as u16 || u == b'\\' as u16
}

fn is_word_sep(u: u16) -> bool {
    matches!(
        u,
        0x5f /* _ */ | 0x2d /* - */ | 0x2e /* . */ | 0x20 /* space */ | 0x27 /* ' */ | 0x22 /* " */ | 0x3a /* : */
    )
}

fn lower_u16(u: u16) -> u16 {
    match char::from_u32(u32::from(u)) {
        Some(c) => {
            let mut it = c.to_lowercase();
            match (it.next(), it.next()) {
                (Some(l), None) if (l as u32) < 0x1_0000 => l as u16,
                _ => u,
            }
        }
        None => u,
    }
}

fn is_upper_u16(u: u16) -> bool {
    u != lower_u16(u)
}

fn normalize_sep(u: u16) -> u16 {
    if is_path_sep(u) { NATIVE_SEP } else { u }
}

fn prepare_piece(raw: &str) -> PreparedQueryPiece {
    let mut s = raw;
    let mut expect_contiguous_match = false;
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        expect_contiguous_match = true;
        s = &s[1..s.len() - 1];
    }

    let original: Vec<u16> = s.encode_utf16().collect();
    let mut normalized = Vec::with_capacity(original.len());
    let mut contains_path_separator = false;
    for &u in &original {
        if u == b' ' as u16 || u == b'*' as u16 {
            continue;
        }
        if is_path_sep(u) {
            contains_path_separator = true;
            normalized.push(NATIVE_SEP);
        } else {
            normalized.push(u);
        }
    }
    let normalized_lower: Vec<u16> = normalized.iter().copied().map(lower_u16).collect();
    PreparedQueryPiece {
        normalized,
        normalized_lower,
        contains_path_separator,
        expect_contiguous_match,
    }
}

pub fn prepare_query(s: &str) -> PreparedQuery {
    let piece = prepare_piece(s);
    let parts: Vec<&str> = s.split(' ').filter(|p| !p.is_empty()).collect();
    let values = if parts.len() > 1 {
        Some(parts.into_iter().map(prepare_piece).collect())
    } else {
        None
    };
    PreparedQuery { piece, values }
}

/// Converts a sorted list of matched UTF-16 character positions into merged `(start, end)` ranges.
fn positions_to_ranges(positions: &[u32]) -> Vec<(u32, u32)> {
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for &pos in positions {
        if let Some(last) = ranges.last_mut()
            && last.1 == pos
        {
            last.1 = pos + 1;
            continue;
        }
        ranges.push((pos, pos + 1));
    }
    ranges
}

fn merge_ranges(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    if ranges.len() <= 1 {
        return ranges;
    }
    ranges.sort_by_key(|&(s, e)| (s, e));
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    for (s, e) in ranges {
        if let Some(last) = out.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
            continue;
        }
        out.push((s, e));
    }
    out
}

/// Core 2D DP fuzzy scorer matching `scoreFuzzy`.
fn score_fuzzy(
    target: &[u16],
    target_lower: &[u16],
    query: &[u16],
    query_lower: &[u16],
    allow_non_contiguous: bool,
) -> (i32, Vec<u32>) {
    let n = query.len();
    let m = target.len();
    if n == 0 || m == 0 || n > m {
        return (NO_MATCH, Vec::new());
    }

    // Fast subsequence check.
    let mut ti = 0usize;
    for &qc in query_lower {
        while ti < m && target_lower[ti] != qc {
            ti += 1;
        }
        if ti == m {
            return (NO_MATCH, Vec::new());
        }
        ti += 1;
    }

    let mut scores = vec![0i32; n * m];
    let mut matches = vec![0u32; n * m];

    for qi in 0..n {
        let q_char = query[qi];
        let q_lower = query_lower[qi];
        for ti in 0..m {
            let idx = qi * m + ti;
            let left_score = if ti > 0 { scores[idx - 1] } else { 0 };
            let diag_score = if qi > 0 && ti > 0 { scores[(qi - 1) * m + (ti - 1)] } else { 0 };
            let diag_matches = if qi > 0 && ti > 0 { matches[(qi - 1) * m + (ti - 1)] } else { 0 };

            let char_score = if (diag_score != 0 || qi == 0) && q_lower == target_lower[ti] {
                let mut s = 1i32;
                let consecutive = diag_matches;
                if consecutive > 0 {
                    // +6 for each of the first 3 consecutive matches, +3 thereafter.
                    s += if consecutive <= 3 {
                        (consecutive as i32) * 6
                    } else {
                        18 + ((consecutive as i32) - 3) * 3
                    };
                }
                if q_char == target[ti] {
                    s += 1;
                }
                if ti == 0 {
                    s += 8;
                } else {
                    let prev = target[ti - 1];
                    if is_path_sep(prev) {
                        s += 5;
                    } else if is_word_sep(prev) {
                        s += 4;
                    } else if consecutive == 0 && is_upper_u16(target[ti]) {
                        s += 2;
                    }
                }
                s
            } else {
                0
            };

            let valid_diag = char_score > 0
                && (allow_non_contiguous || qi == 0 || diag_matches > 0);
            if valid_diag && diag_score + char_score >= left_score {
                scores[idx] = diag_score + char_score;
                matches[idx] = diag_matches + 1;
            } else {
                scores[idx] = left_score;
                matches[idx] = 0;
            }
        }
    }

    let final_score = scores[(n - 1) * m + (m - 1)];
    if final_score == 0 {
        return (NO_MATCH, Vec::new());
    }

    let mut positions = Vec::with_capacity(n);
    let mut qi = n;
    let mut ti = m;
    while qi > 0 && ti > 0 {
        let idx = (qi - 1) * m + (ti - 1);
        if matches[idx] > 0 {
            positions.push((ti - 1) as u32);
            qi -= 1;
            ti -= 1;
        } else {
            ti -= 1;
        }
    }
    positions.reverse();
    (final_score, positions)
}

fn score_target(
    target: &[u16],
    target_lower: &[u16],
    query: &[u16],
    query_lower: &[u16],
    allow_non_contiguous: bool,
    is_label: bool,
) -> (i32, Vec<(u32, u32)>) {
    if target.is_empty() || query.is_empty() {
        return (NO_MATCH, Vec::new());
    }
    let (base_score, positions) = score_fuzzy(target, target_lower, query, query_lower, allow_non_contiguous);
    if base_score == 0 {
        return (NO_MATCH, Vec::new());
    }
    let ranges = positions_to_ranges(&positions);
    if !is_label {
        return (base_score, ranges);
    }

    // Label boost tiers:
    // - Exact label match (case-insensitive) or contiguous prefix: LABEL_PREFIX_SCORE + bonus
    // - Other label match: LABEL_SCORE
    let is_prefix = ranges.len() == 1 && ranges[0].0 == 0 && ranges[0].1 == query.len() as u32;
    if is_prefix {
        let bonus = ((query.len() as f64 / target.len() as f64) * 100.0).round() as i32;
        (LABEL_PREFIX_SCORE + base_score + bonus, ranges)
    } else {
        (LABEL_SCORE + base_score, ranges)
    }
}

fn score_piece(
    piece: &PreparedQueryPiece,
    label: &[u16],
    label_lower: &[u16],
    desc: &[u16],
    desc_lower: &[u16],
    path_lower: &[u16],
    allow_non_contiguous: bool,
) -> ItemScore {
    if piece.normalized.is_empty() {
        return ItemScore::default();
    }
    let allow = allow_non_contiguous && !piece.expect_contiguous_match;

    // 1. Exact path match (or exact label match when there is no description).
    let path_norm: Vec<u16> = path_lower.iter().copied().map(normalize_sep).collect();
    if path_norm == piece.normalized_lower {
        let label_match = if label.is_empty() { Vec::new() } else { vec![(0, label.len() as u32)] };
        let description_match = if desc.is_empty() { Vec::new() } else { vec![(0, desc.len() as u32)] };
        return ItemScore {
            score: PATH_PREFIX_SCORE,
            label_match,
            description_match,
        };
    }

    // 2. If query does not contain a path separator, try matching label first.
    if !piece.contains_path_separator {
        let (s, lm) = score_target(label, label_lower, &piece.normalized, &piece.normalized_lower, allow, true);
        if s > 0 {
            return ItemScore {
                score: s,
                label_match: lm,
                description_match: Vec::new(),
            };
        }
    }

    // 3. Match across full target (`description + sep + label`, or `label` if no description).
    if desc.is_empty() {
        let (s, lm) = score_target(label, label_lower, &piece.normalized, &piece.normalized_lower, allow, true);
        return ItemScore {
            score: s,
            label_match: lm,
            description_match: Vec::new(),
        };
    }

    // Build combined string: description + native_sep + label
    let mut combined = Vec::with_capacity(desc.len() + 1 + label.len());
    combined.extend_from_slice(desc);
    combined.push(NATIVE_SEP);
    combined.extend_from_slice(label);
    let mut combined_lower = Vec::with_capacity(combined.len());
    combined_lower.extend_from_slice(desc_lower);
    combined_lower.push(NATIVE_SEP);
    combined_lower.extend_from_slice(label_lower);

    let (base_score, positions) = score_fuzzy(
        &combined,
        &combined_lower,
        &piece.normalized,
        &piece.normalized_lower,
        allow,
    );
    if base_score == 0 {
        return ItemScore::default();
    }

    let label_offset = (desc.len() + 1) as u32;
    let mut desc_pos = Vec::new();
    let mut label_pos = Vec::new();
    for p in positions {
        if p < label_offset {
            desc_pos.push(p);
        } else {
            label_pos.push(p - label_offset);
        }
    }

    ItemScore {
        score: base_score,
        label_match: positions_to_ranges(&label_pos),
        description_match: positions_to_ranges(&desc_pos),
    }
}

pub fn score_item(
    q: &PreparedQuery,
    label: &str,
    description: &str,
    path: &str,
    allow_non_contiguous: bool,
) -> ItemScore {
    if q.piece.normalized.is_empty() {
        return ItemScore::default();
    }
    let label_u16: Vec<u16> = label.encode_utf16().collect();
    let label_lower: Vec<u16> = label_u16.iter().copied().map(lower_u16).collect();
    let desc_u16: Vec<u16> = description.encode_utf16().collect();
    let desc_lower: Vec<u16> = desc_u16.iter().copied().map(lower_u16).collect();
    let path_u16: Vec<u16> = path.encode_utf16().collect();
    let path_lower: Vec<u16> = path_u16.iter().copied().map(lower_u16).collect();

    if let Some(values) = &q.values {
        let mut total_score = 0i32;
        let mut label_matches = Vec::new();
        let mut desc_matches = Vec::new();
        for piece in values {
            let s = score_piece(
                piece,
                &label_u16,
                &label_lower,
                &desc_u16,
                &desc_lower,
                &path_lower,
                allow_non_contiguous,
            );
            if s.score == 0 {
                return ItemScore::default();
            }
            total_score += s.score;
            label_matches.extend(s.label_match);
            desc_matches.extend(s.description_match);
        }
        return ItemScore {
            score: total_score,
            label_match: merge_ranges(label_matches),
            description_match: merge_ranges(desc_matches),
        };
    }

    score_piece(
        &q.piece,
        &label_u16,
        &label_lower,
        &desc_u16,
        &desc_lower,
        &path_lower,
        allow_non_contiguous,
    )
}

fn char_group(c: char) -> (u8, u8) {
    if c.is_ascii_digit() {
        (1, 0)
    } else if c.is_alphabetic() {
        (2, 0)
    } else {
        // UCA primary order for common filename punctuation: space, '_', '-', ',', ';', ':', '!', '?', '.', '/', '\\'
        let sub = match c {
            ' ' => 0,
            '_' => 1,
            '-' => 2,
            '.' => 3,
            '/' => 4,
            '\\' => 5,
            _ => 6,
        };
        (0, sub)
    }
}

/// Case-insensitive natural comparison (punctuation before digits before letters, digit runs
/// compared numerically, matching VS Code's `Intl.Collator({ numeric: true })` fallback).
fn compare_str_case_insensitive(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ac), Some(bc)) if ac.is_ascii_digit() && bc.is_ascii_digit() => {
                let mut an = String::new();
                while let Some(&c) = ai.peek() {
                    if c.is_ascii_digit() {
                        an.push(c);
                        ai.next();
                    } else {
                        break;
                    }
                }
                let mut bn = String::new();
                while let Some(&c) = bi.peek() {
                    if c.is_ascii_digit() {
                        bn.push(c);
                        bi.next();
                    } else {
                        break;
                    }
                }
                let at = an.trim_start_matches('0');
                let bt = bn.trim_start_matches('0');
                let ord = at.len().cmp(&bt.len()).then_with(|| at.cmp(bt)).then_with(|| an.len().cmp(&bn.len()));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(ac), Some(bc)) => {
                ai.next();
                bi.next();
                let ga = char_group(ac);
                let gb = char_group(bc);
                let ord = ga.cmp(&gb).then_with(|| ac.to_lowercase().cmp(bc.to_lowercase()));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn match_span(score: &ItemScore, desc_len: u32) -> Option<u32> {
    if !score.description_match.is_empty() {
        let start = score.description_match[0].0;
        let end = if let Some(&(_, le)) = score.label_match.last() {
            desc_len + 1 + le
        } else {
            score.description_match.last().unwrap().1
        };
        Some(end.saturating_sub(start))
    } else if !score.label_match.is_empty() {
        let start = score.label_match[0].0;
        let end = score.label_match.last().unwrap().1;
        Some(end.saturating_sub(start))
    } else {
        None
    }
}

fn compare_anything(a: &str, b: &str, look_for_lower: &str) -> Ordering {
    let al = a.to_lowercase();
    let bl = b.to_lowercase();
    if !look_for_lower.is_empty() {
        let a_prefix = al.starts_with(look_for_lower);
        let b_prefix = bl.starts_with(look_for_lower);
        if a_prefix != b_prefix {
            return if a_prefix { Ordering::Less } else { Ordering::Greater };
        }
        let a_suffix = al.ends_with(look_for_lower);
        let b_suffix = bl.ends_with(look_for_lower);
        if a_suffix != b_suffix {
            return if a_suffix { Ordering::Less } else { Ordering::Greater };
        }
    }
    compare_str_case_insensitive(a, b)
}

pub fn compare_items(
    a: (&ItemScore, &str, &str, &str),
    b: (&ItemScore, &str, &str, &str),
    query: &PreparedQuery,
) -> Ordering {
    let (sa, la, da, pa) = a;
    let (sb, lb, db, pb) = b;

    // 1. Higher score first.
    if sa.score != sb.score {
        return sb.score.cmp(&sa.score);
    }

    // 2. Prefer matches that hit the label over description-only matches.
    let a_has_label = !sa.label_match.is_empty();
    let b_has_label = !sb.label_match.is_empty();
    if a_has_label != b_has_label {
        return if a_has_label { Ordering::Less } else { Ordering::Greater };
    }

    let la_len = la.encode_utf16().count() as u32;
    let lb_len = lb.encode_utf16().count() as u32;
    let da_len = da.encode_utf16().count() as u32;
    let db_len = db.encode_utf16().count() as u32;

    if sa.score >= LABEL_SCORE {
        let range_span = |r: &[(u32, u32)]| r.first().zip(r.last()).map(|(f, l)| l.1.saturating_sub(f.0));
        if sa.score < LABEL_PREFIX_SCORE
            && let (Some(aspan), Some(bspan)) = (range_span(&sa.label_match), range_span(&sb.label_match))
            && aspan != bspan
        {
            return aspan.cmp(&bspan);
        }
        if la_len != lb_len {
            return la_len.cmp(&lb_len);
        }
        if sa.score >= LABEL_PREFIX_SCORE
            && let (Some(aspan), Some(bspan)) = (range_span(&sa.label_match), range_span(&sb.label_match))
            && aspan != bspan
        {
            return aspan.cmp(&bspan);
        }
        if let (Some(aspan), Some(bspan)) = (match_span(sa, da_len), match_span(sb, db_len))
            && aspan != bspan
        {
            return aspan.cmp(&bspan);
        }
        if da_len != db_len {
            return da_len.cmp(&db_len);
        }
    } else {
        // Path/description match: tighter span first, then shorter full path.
        if let (Some(span_a), Some(span_b)) = (match_span(sa, da_len), match_span(sb, db_len))
            && span_a != span_b
        {
            return span_a.cmp(&span_b);
        }
        let pa_len = pa.encode_utf16().count() as u32;
        let pb_len = pb.encode_utf16().count() as u32;
        if pa_len != pb_len {
            return pa_len.cmp(&pb_len);
        }
    }

    // 4. Fallback comparison (prefix/suffix of query on label, then alphabetical).
    let look_for = String::from_utf16_lossy(&query.piece.normalized_lower);
    compare_anything(la, lb, &look_for)
        .then_with(|| compare_str_case_insensitive(da, db))
        .then_with(|| compare_str_case_insensitive(pa, pb))
}
