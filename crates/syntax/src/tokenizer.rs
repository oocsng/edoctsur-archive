use std::collections::HashMap;
use std::sync::Arc;

use onig::Region;

use crate::grammar::{GrammarInner, Registry};
use crate::regex::{CompiledRegex, MatchResult, resolve_backrefs, substitute_scope_name};
use crate::rule::{CaptureRule, EndPattern, RuleId, RuleKind};
use crate::state::{StateFrame, StateStack};

/// A syntax token starting at byte offset `start` within a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub start: usize,
    pub scopes: Vec<Arc<str>>,
}

/// The result of tokenizing a single line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineTokens {
    pub tokens: Vec<Token>,
    pub end_state: StateStack,
}

const MAX_STACK_DEPTH: usize = 128;

struct ActiveFrame {
    frame: Arc<StateFrame>,
    /// Line-local byte position where this frame's `begin` started (`None` if entered on a prior line).
    enter_pos: Option<usize>,
    /// Line-local byte position for `\G` anchoring (`None` if entered on a prior line).
    anchor_pos: Option<usize>,
}

#[derive(Clone)]
enum CachedMatch {
    NoMatch,
    Match(MatchResult),
}

enum Winner {
    End(MatchResult),
    Candidate {
        grammar: Arc<GrammarInner>,
        rule_id: RuleId,
        matched: MatchResult,
    },
}

struct TokenBuilder {
    tokens: Vec<Token>,
    last_emitted: usize,
}

impl TokenBuilder {
    fn new() -> Self {
        Self {
            tokens: Vec::new(),
            last_emitted: 0,
        }
    }

    fn emit_up_to(&mut self, end: usize, scopes: &[Arc<str>]) {
        if end <= self.last_emitted {
            return;
        }
        let start = self.last_emitted;
        self.last_emitted = end;
        if let Some(last) = self.tokens.last()
            && last.scopes.as_slice() == scopes
        {
            return;
        }
        self.tokens.push(Token {
            start,
            scopes: scopes.to_vec(),
        });
    }

    fn finish(self, line_len: usize, fallback_scopes: &[Arc<str>]) -> Vec<Token> {
        let mut tokens = self.tokens;
        if tokens.is_empty() && line_len == 0 {
            tokens.push(Token {
                start: 0,
                scopes: fallback_scopes.to_vec(),
            });
        }
        tokens
    }
}

pub(crate) fn tokenize_line_impl(
    base_grammar: &Arc<GrammarInner>,
    reg: &Registry,
    line: &str,
    state: &StateStack,
) -> LineTokens {
    let mut stack: Vec<ActiveFrame> = Vec::with_capacity(16);
    let is_first_line = match state.top() {
        None => {
            stack.push(ActiveFrame {
                frame: base_grammar.root_frame(),
                enter_pos: None,
                anchor_pos: None,
            });
            true
        }
        Some(top) => {
            let mut cur = Some(top);
            while let Some(fr) = cur {
                stack.push(ActiveFrame {
                    frame: Arc::clone(fr),
                    enter_pos: None,
                    anchor_pos: None,
                });
                cur = fr.parent.as_ref();
            }
            stack.reverse();
            false
        }
    };

    let mut line_nl = String::with_capacity(line.len() + 1);
    line_nl.push_str(line);
    line_nl.push('\n');

    let mut tokens = TokenBuilder::new();
    tokenize_buffer(
        base_grammar,
        reg,
        &line_nl,
        0,
        line.len(),
        is_first_line,
        &mut stack,
        &mut tokens,
    );

    let final_frame = Arc::clone(&stack.last().expect("stack never empty").frame);
    let tokens = tokens.finish(line.len(), &final_frame.content_scopes);
    LineTokens {
        tokens,
        end_state: StateStack::from_frame(final_frame),
    }
}

#[allow(clippy::too_many_arguments)]
fn tokenize_buffer(
    base_grammar: &Arc<GrammarInner>,
    reg: &Registry,
    text: &str,
    start_pos: usize,
    visible_len: usize,
    allow_a: bool,
    stack: &mut Vec<ActiveFrame>,
    tokens: &mut TokenBuilder,
) {
    let mut cache: HashMap<(*const GrammarInner, RuleId), CachedMatch> = HashMap::new();
    let mut region = Region::new();
    let mut pos: usize = start_pos;

    loop {
        let top = stack.last().expect("stack never empty");
        let allow_g = top.anchor_pos == Some(pos);

        let winner = find_best_match(
            base_grammar,
            reg,
            top,
            text,
            pos,
            allow_a,
            allow_g,
            &mut cache,
            &mut region,
        );

        let Some(winner) = winner else {
            tokens.emit_up_to(visible_len, &top.frame.content_scopes);
            break;
        };

        match winner {
            Winner::End(matched) => {
                let match_start = matched.start;
                let match_end = matched.end;
                let top_enter = top.enter_pos;
                tokens.emit_up_to(match_start.min(visible_len), &top.frame.content_scopes);

                // Prevent zero-length begin+end infinite loop at the same position.
                if match_end == pos && top_enter == Some(pos) {
                    if pos < text.len() {
                        let next_pos = next_char_boundary(text, pos);
                        tokens.emit_up_to(next_pos.min(visible_len), &top.frame.content_scopes);
                        pos = next_pos;
                        continue;
                    }
                    break;
                }

                let popped = stack.pop().expect("BeginEnd frame must exist");
                if let RuleKind::BeginEnd { end_captures, .. } =
                    &popped.frame.grammar.rule(popped.frame.rule_id).kind
                {
                    emit_captures(
                        text,
                        visible_len,
                        match_start,
                        match_end,
                        &matched.captures,
                        end_captures,
                        &popped.frame.name_scopes,
                        &popped.frame.grammar,
                        base_grammar,
                        reg,
                        tokens,
                    );
                }

                pos = match_end;
            }
            Winner::Candidate {
                grammar,
                rule_id,
                matched,
            } => {
                let match_start = matched.start;
                let match_end = matched.end;
                let top_content_scopes = top.frame.content_scopes.clone();
                tokens.emit_up_to(match_start.min(visible_len), &top_content_scopes);

                match &grammar.rule(rule_id).kind {
                    RuleKind::Match { name, captures, .. } => {
                        let mut match_scopes = top_content_scopes.clone();
                        push_optional_scopes(&mut match_scopes, name.as_deref(), text, &matched.captures);
                        emit_captures(
                            text,
                            visible_len,
                            match_start,
                            match_end,
                            &matched.captures,
                            captures,
                            &match_scopes,
                            &grammar,
                            base_grammar,
                            reg,
                            tokens,
                        );

                        if match_end == pos {
                            if pos < text.len() {
                                let next_pos = next_char_boundary(text, pos);
                                tokens.emit_up_to(
                                    next_pos.min(visible_len),
                                    &top_content_scopes,
                                );
                                pos = next_pos;
                                continue;
                            }
                            break;
                        }
                        pos = match_end;
                    }
                    RuleKind::BeginEnd {
                        end,
                        name,
                        content_name,
                        begin_captures,
                        ..
                    } => {
                        // Guard against runaway recursive zero-length `begin` rules.
                        if match_start == match_end
                            && match_end == pos
                            && stack.len() >= MAX_STACK_DEPTH
                        {
                            if pos < text.len() {
                                let next_pos = next_char_boundary(text, pos);
                                tokens.emit_up_to(
                                    next_pos.min(visible_len),
                                    &top_content_scopes,
                                );
                                pos = next_pos;
                                continue;
                            }
                            break;
                        }

                        let mut name_scopes = top_content_scopes;
                        push_optional_scopes(&mut name_scopes, name.as_deref(), text, &matched.captures);
                        let mut content_scopes = name_scopes.clone();
                        push_optional_scopes(
                            &mut content_scopes,
                            content_name.as_deref(),
                            text,
                            &matched.captures,
                        );

                        emit_captures(
                            text,
                            visible_len,
                            match_start,
                            match_end,
                            &matched.captures,
                            begin_captures,
                            &name_scopes,
                            &grammar,
                            base_grammar,
                            reg,
                            tokens,
                        );

                        let (resolved_end, compiled_end) = match end {
                            EndPattern::Dynamic(template) => {
                                let resolved = resolve_backrefs(template, text, &matched.captures);
                                let compiled = grammar.compile_dynamic_end(&resolved);
                                (Some(Arc::from(resolved)), Some(compiled))
                            }
                            EndPattern::Static(_) | EndPattern::Never => (None, None),
                        };

                        let parent = Arc::clone(&stack.last().expect("stack never empty").frame);
                        let new_frame = Arc::new(StateFrame {
                            parent: Some(parent),
                            grammar: Arc::clone(&grammar),
                            rule_id,
                            name_scopes,
                            content_scopes,
                            resolved_end,
                            compiled_end,
                        });
                        stack.push(ActiveFrame {
                            frame: new_frame,
                            enter_pos: Some(match_start),
                            anchor_pos: Some(match_end),
                        });

                        pos = match_end;
                    }
                    RuleKind::IncludeOnly { .. } | RuleKind::BeginWhileUnsupported => {}
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn find_best_match(
    base_grammar: &Arc<GrammarInner>,
    reg: &Registry,
    top: &ActiveFrame,
    text: &str,
    pos: usize,
    allow_a: bool,
    allow_g: bool,
    cache: &mut HashMap<(*const GrammarInner, RuleId), CachedMatch>,
    region: &mut Region,
) -> Option<Winner> {
    let mut best_pos = usize::MAX;
    let mut best: Option<Winner> = None;

    let (end_regex, apply_end_last) = match &top.frame.grammar.rule(top.frame.rule_id).kind {
        RuleKind::BeginEnd {
            end,
            apply_end_pattern_last,
            ..
        } => {
            let compiled = match end {
                EndPattern::Dynamic(_) => top.frame.compiled_end.as_deref(),
                EndPattern::Static(lazy) => Some(lazy.get(&top.frame.grammar)),
                EndPattern::Never => None,
            };
            (compiled, *apply_end_pattern_last)
        }
        _ => (None, false),
    };

    // By default, `end` has higher priority than child patterns on equal start position.
    if !apply_end_last
        && let Some(end_re) = end_regex
        && let Some(m) = end_re.search(text, pos, allow_a, allow_g, region)
    {
        best_pos = m.start;
        best = Some(Winner::End(m));
        if best_pos == pos {
            return best;
        }
    }

    let candidates = top
        .frame
        .grammar
        .candidates(top.frame.rule_id, base_grammar, reg);

    for cand in candidates.iter() {
        let compiled = match &cand.grammar.rule(cand.rule_id).kind {
            RuleKind::Match { pattern, .. } => pattern.get(&cand.grammar),
            RuleKind::BeginEnd { begin, .. } => begin.get(&cand.grammar),
            RuleKind::IncludeOnly { .. } | RuleKind::BeginWhileUnsupported => continue,
        };

        let matched = search_cached(
            &cand.grammar,
            cand.rule_id,
            compiled,
            text,
            pos,
            allow_a,
            allow_g,
            cache,
            region,
        );

        if let Some(m) = matched
            && m.start < best_pos
        {
            best_pos = m.start;
            best = Some(Winner::Candidate {
                grammar: Arc::clone(&cand.grammar),
                rule_id: cand.rule_id,
                matched: m,
            });
            if best_pos == pos {
                return best;
            }
        }
    }

    if apply_end_last
        && best_pos > pos
        && let Some(end_re) = end_regex
        && let Some(m) = end_re.search(text, pos, allow_a, allow_g, region)
        && m.start < best_pos
    {
        best = Some(Winner::End(m));
    }

    best
}

#[allow(clippy::too_many_arguments)]
fn search_cached(
    grammar: &Arc<GrammarInner>,
    rule_id: RuleId,
    compiled: &CompiledRegex,
    text: &str,
    pos: usize,
    allow_a: bool,
    allow_g: bool,
    cache: &mut HashMap<(*const GrammarInner, RuleId), CachedMatch>,
    region: &mut Region,
) -> Option<MatchResult> {
    // When `\G` is active, match results depend on `pos`, so bypass the per-line cache.
    if compiled.has_g_anchor && allow_g {
        return compiled.search(text, pos, allow_a, true, region);
    }

    let key = (Arc::as_ptr(grammar), rule_id);
    if let Some(entry) = cache.get(&key) {
        match entry {
            CachedMatch::NoMatch => return None,
            CachedMatch::Match(m) if m.start >= pos => return Some(m.clone()),
            CachedMatch::Match(_) => {}
        }
    }

    let result = compiled.search(text, pos, allow_a, false, region);
    let entry = match &result {
        Some(m) => CachedMatch::Match(m.clone()),
        None => CachedMatch::NoMatch,
    };
    cache.insert(key, entry);
    result
}

#[allow(clippy::too_many_arguments)]
fn emit_captures(
    text: &str,
    visible_len: usize,
    match_start: usize,
    match_end: usize,
    captures: &[Option<(usize, usize)>],
    capture_rules: &[(usize, CaptureRule)],
    base_scopes: &[Arc<str>],
    rule_grammar: &Arc<GrammarInner>,
    base_grammar: &Arc<GrammarInner>,
    reg: &Registry,
    tokens: &mut TokenBuilder,
) {
    let clamped_end = match_end.min(visible_len);
    if capture_rules.is_empty() {
        tokens.emit_up_to(clamped_end, base_scopes);
        return;
    }

    let mut cursor = match_start.min(visible_len);
    let mut cur_scopes: Vec<Arc<str>> = base_scopes.to_vec();
    let mut open: Vec<(usize, usize)> = Vec::new();

    for (cap_idx, cap_rule) in capture_rules {
        let Some(Some((raw_s, raw_e))) = captures.get(*cap_idx) else {
            continue;
        };
        let c_start = (*raw_s).min(visible_len);
        let c_end = (*raw_e).min(visible_len);
        if c_end <= cursor || c_start == c_end {
            continue;
        }

        while let Some(&(open_end, prev_len)) = open.last() {
            if open_end <= c_start {
                if open_end > cursor {
                    tokens.emit_up_to(open_end, &cur_scopes);
                    cursor = open_end;
                }
                cur_scopes.truncate(prev_len);
                open.pop();
            } else {
                break;
            }
        }

        if c_start > cursor {
            tokens.emit_up_to(c_start, &cur_scopes);
            cursor = c_start;
        }

        if let Some(pat_rule_id) = cap_rule.patterns_rule {
            // A capture with nested `patterns` sub-tokenizes from `base_scopes` (not enclosing
            // capture names) plus its own `name`, over `&text[..*raw_e]` starting at `*raw_s`
            // so lookbehinds can inspect preceding text on the line.
            let mut sub_scopes: Vec<Arc<str>> = base_scopes.to_vec();
            push_optional_scopes(&mut sub_scopes, cap_rule.name.as_deref(), text, captures);
            let sub_text = &text[..*raw_e];
            let mut sub_stack = vec![ActiveFrame {
                frame: Arc::new(StateFrame {
                    parent: None,
                    grammar: Arc::clone(rule_grammar),
                    rule_id: pat_rule_id,
                    name_scopes: sub_scopes.clone(),
                    content_scopes: sub_scopes.clone(),
                    resolved_end: None,
                    compiled_end: None,
                }),
                enter_pos: None,
                anchor_pos: None,
            }];
            tokenize_buffer(
                base_grammar,
                reg,
                sub_text,
                *raw_s,
                c_end,
                false,
                &mut sub_stack,
                tokens,
            );
            tokens.emit_up_to(c_end, &sub_scopes);
            cursor = c_end;
        } else {
            let prev_len = cur_scopes.len();
            push_optional_scopes(&mut cur_scopes, cap_rule.name.as_deref(), text, captures);
            open.push((c_end, prev_len));
        }
    }

    while let Some((open_end, prev_len)) = open.pop() {
        if open_end > cursor {
            tokens.emit_up_to(open_end, &cur_scopes);
            cursor = open_end;
        }
        cur_scopes.truncate(prev_len);
    }

    if clamped_end > cursor {
        tokens.emit_up_to(clamped_end, &cur_scopes);
    }
}

fn push_optional_scopes(
    dst: &mut Vec<Arc<str>>,
    template: Option<&str>,
    text: &str,
    captures: &[Option<(usize, usize)>],
) {
    let Some(tmpl) = template else {
        return;
    };
    let resolved = substitute_scope_name(tmpl, text, captures);
    for scope in resolved.split_ascii_whitespace() {
        if !scope.is_empty() {
            dst.push(Arc::from(scope));
        }
    }
}

fn next_char_boundary(s: &str, pos: usize) -> usize {
    if pos >= s.len() {
        return s.len();
    }
    let ch = s[pos..].chars().next().unwrap();
    pos + ch.len_utf8()
}
