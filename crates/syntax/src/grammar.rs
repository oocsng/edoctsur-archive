use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use edoctsur_extensions::GrammarContribution;
use serde_json::{Map, Value};

use crate::regex::{CompiledRegex, has_backrefs};
use crate::rule::{
    CaptureRule, EndPattern, IncludeTarget, InjectionClause, InjectionRule, LazyRegex, PatternItem,
    RepoId, Rule, RuleId, RuleKind, WhilePattern, parse_selector_clauses,
};
use crate::state::{StateFrame, StateStack};
use crate::tokenizer::{LineTokens, tokenize_line_impl};

/// Lazily loads and caches TextMate grammars by scope name.
pub struct Registry {
    paths: HashMap<String, PathBuf>,
    scopes_by_lang: HashMap<String, String>,
    injectors_by_target: HashMap<String, Vec<String>>,
    embedded_languages: HashMap<String, BTreeMap<String, String>>,
    cache: RwLock<HashMap<String, Option<Arc<Grammar>>>>,
}

impl Registry {
    pub fn new(grammars: &[GrammarContribution]) -> Self {
        let mut paths = HashMap::new();
        let mut scopes_by_lang = HashMap::new();
        let mut injectors_by_target: HashMap<String, Vec<String>> = HashMap::new();
        let mut embedded_languages: HashMap<String, BTreeMap<String, String>> = HashMap::new();
        for g in grammars {
            paths.insert(g.scope_name.clone(), g.path.clone());
            if let Some(lang) = &g.language {
                scopes_by_lang.insert(lang.clone(), g.scope_name.clone());
            }
            for target in &g.injection_to {
                let list = injectors_by_target.entry(target.clone()).or_default();
                if !list.contains(&g.scope_name) {
                    list.push(g.scope_name.clone());
                }
            }
            if !g.embedded_languages.is_empty() {
                embedded_languages
                    .entry(g.scope_name.clone())
                    .or_default()
                    .extend(g.embedded_languages.clone());
            }
        }
        Self {
            paths,
            scopes_by_lang,
            injectors_by_target,
            embedded_languages,
            cache: RwLock::new(HashMap::new()),
        }
    }

    /// Loads a grammar by its TextMate scope name (e.g. `"source.rust"`).
    /// Returns `None` (logging one warning) if the scope is unknown, missing, or unparsable.
    pub fn grammar(&self, scope_name: &str) -> Option<Arc<Grammar>> {
        if let Some(cached) = self.cache.read().unwrap().get(scope_name) {
            return cached.clone();
        }

        let loaded = self.load_grammar(scope_name);
        let mut cache = self.cache.write().unwrap();
        // Another thread may have loaded it concurrently; keep the first entry.
        cache
            .entry(scope_name.to_owned())
            .or_insert(loaded)
            .clone()
    }

    /// Returns the TextMate scope name registered for `language_id`, if any.
    pub fn scope_for_language(&self, language_id: &str) -> Option<&str> {
        self.scopes_by_lang.get(language_id).map(String::as_str)
    }

    pub(crate) fn has_injectors_for(&self, target_scope: &str) -> bool {
        if self.injectors_by_target.is_empty() {
            return false;
        }
        let mut prefix = target_scope;
        loop {
            if self.injectors_by_target.contains_key(prefix) {
                return true;
            }
            match prefix.rfind('.') {
                Some(dot) => prefix = &prefix[..dot],
                None => return false,
            }
        }
    }

    pub(crate) fn injector_grammars(&self, target_scope: &str) -> Vec<Arc<GrammarInner>> {
        if !self.has_injectors_for(target_scope) {
            return Vec::new();
        }
        let mut scopes: Vec<&str> = Vec::new();
        let mut prefix = target_scope;
        loop {
            if let Some(list) = self.injectors_by_target.get(prefix) {
                for s in list {
                    if !scopes.contains(&s.as_str()) {
                        scopes.push(s.as_str());
                    }
                }
            }
            match prefix.rfind('.') {
                Some(dot) => prefix = &prefix[..dot],
                None => break,
            }
        }
        scopes
            .into_iter()
            .filter_map(|s| self.grammar(s).map(|g| Arc::clone(&g.inner)))
            .collect()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn embedded_languages(&self, scope_name: &str) -> Option<&BTreeMap<String, String>> {
        self.embedded_languages.get(scope_name)
    }

    fn load_grammar(&self, scope_name: &str) -> Option<Arc<Grammar>> {
        let Some(path) = self.paths.get(scope_name) else {
            eprintln!("edoctsur-syntax: unknown grammar scope {scope_name:?}");
            return None;
        };
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                eprintln!(
                    "edoctsur-syntax: cannot read grammar {scope_name:?} from {}: {e}",
                    path.display()
                );
                return None;
            }
        };
        let value = match parse_grammar_file(path, &bytes) {
            Ok(v) => v,
            Err(msg) => {
                eprintln!(
                    "edoctsur-syntax: cannot parse grammar {scope_name:?} from {}: {msg}",
                    path.display()
                );
                return None;
            }
        };
        let Some(obj) = value.as_object() else {
            eprintln!(
                "edoctsur-syntax: grammar {scope_name:?} in {} is not an object",
                path.display()
            );
            return None;
        };
        let inner = Arc::new(GrammarInner::from_object(scope_name, obj));
        Some(Arc::new(Grammar { inner }))
    }
}

/// A compiled TextMate grammar capable of line-by-line tokenization.
pub struct Grammar {
    pub(crate) inner: Arc<GrammarInner>,
}

impl Grammar {
    /// Returns the initial tokenizer state before line 0 of a document.
    pub fn initial_state(&self) -> StateStack {
        StateStack::initial()
    }

    /// Tokenizes a single line (without line terminator) starting from `state`.
    pub fn tokenize_line(&self, reg: &Registry, line: &str, state: &StateStack) -> LineTokens {
        tokenize_line_impl(&self.inner, reg, line, state)
    }
}

#[derive(Clone)]
pub(crate) struct CandidateRule {
    pub(crate) grammar: Arc<GrammarInner>,
    pub(crate) rule_id: RuleId,
}

pub(crate) struct ExpandedRule {
    pub(crate) candidates: Vec<CandidateRule>,
    /// Distinct external grammars referenced while expanding this rule.
    pub(crate) referenced_grammars: Vec<Arc<GrammarInner>>,
}

type ExpandedCandidatesMap = HashMap<(RuleId, Arc<str>), Arc<ExpandedRule>>;

pub(crate) struct GrammarInner {
    pub(crate) scope_name: Arc<str>,
    pub(crate) root_rule: RuleId,
    pub(crate) rules: Vec<Rule>,
    /// Lexical repositories: index 0 is the grammar's top-level `repository`.
    pub(crate) repos: Vec<HashMap<String, RuleId>>,
    /// Grammar-level `"injections"` map (selector -> rule).
    pub(crate) own_injections: Vec<InjectionRule>,
    /// Top-level `"injectionSelector"` used when this grammar is contributed via `injectTo`.
    pub(crate) injection_selector: Vec<InjectionClause>,
    /// Cached root frame for lines starting at depth 1 (root grammar).
    root_frame: OnceLock<Arc<StateFrame>>,
    /// Expanded candidate rule lists keyed by `(container_rule_id, base_scope_name)`.
    expanded_cache: RwLock<ExpandedCandidatesMap>,
    /// Cache of dynamically resolved `end`/`while` regexes (after backref substitution).
    dynamic_end_cache: RwLock<HashMap<String, Arc<CompiledRegex>>>,
    /// Ensures at most one invalid-regex warning is printed per grammar.
    warned_invalid_regex: AtomicBool,
}

impl GrammarInner {
    fn from_object(requested_scope: &str, obj: &Map<String, Value>) -> Self {
        let scope_name: Arc<str> = obj
            .get("scopeName")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(requested_scope)
            .into();

        let mut builder = GrammarBuilder {
            rules: Vec::new(),
            repos: Vec::new(),
        };

        // Reserve rule 0 for the root rule and repo 0 for the top-level repository.
        let root_rule = builder.alloc_placeholder();
        let top_repo = builder.alloc_repo();
        let repo_chain = vec![top_repo];

        if let Some(repo_obj) = obj.get("repository").and_then(Value::as_object) {
            builder.parse_repo_into(top_repo, repo_obj, &repo_chain);
        }
        let patterns = obj
            .get("patterns")
            .and_then(Value::as_array)
            .map(|arr| builder.parse_patterns(arr, &repo_chain))
            .unwrap_or_default();

        builder.rules[root_rule.0 as usize] = Rule {
            kind: RuleKind::IncludeOnly { patterns },
        };

        let mut own_injections = Vec::new();
        if let Some(inj_obj) = obj.get("injections").and_then(Value::as_object) {
            for (selector_str, rule_val) in inj_obj {
                let Some(rule_obj) = rule_val.as_object() else {
                    continue;
                };
                if is_disabled(rule_obj) {
                    continue;
                }
                let clauses = parse_selector_clauses(selector_str);
                if clauses.is_empty() {
                    continue;
                }
                let id = builder.alloc_placeholder();
                let rule = builder.parse_rule_body(rule_obj, &repo_chain);
                builder.rules[id.0 as usize] = rule;
                own_injections.push(InjectionRule {
                    clauses,
                    rule_id: id,
                });
            }
        }

        let injection_selector = obj
            .get("injectionSelector")
            .and_then(Value::as_str)
            .map(parse_selector_clauses)
            .unwrap_or_default();

        Self {
            scope_name,
            root_rule,
            rules: builder.rules,
            repos: builder.repos,
            own_injections,
            injection_selector,
            root_frame: OnceLock::new(),
            expanded_cache: RwLock::new(HashMap::new()),
            dynamic_end_cache: RwLock::new(HashMap::new()),
            warned_invalid_regex: AtomicBool::new(false),
        }
    }

    pub(crate) fn root_frame(self: &Arc<Self>) -> Arc<StateFrame> {
        Arc::clone(self.root_frame.get_or_init(|| {
            let scopes = vec![Arc::clone(&self.scope_name)];
            Arc::new(StateFrame {
                parent: None,
                grammar: Arc::clone(self),
                rule_id: self.root_rule,
                name_scopes: scopes.clone(),
                content_scopes: scopes,
                resolved_end: None,
                compiled_end: None,
            })
        }))
    }

    pub(crate) fn rule(&self, id: RuleId) -> &Rule {
        &self.rules[id.0 as usize]
    }

    pub(crate) fn warn_invalid_regex_once(&self, pattern: &str, err: &str) {
        if !self.warned_invalid_regex.swap(true, Ordering::Relaxed) {
            eprintln!(
                "edoctsur-syntax: invalid regex in grammar {:?} ({pattern:?}): {err}",
                self.scope_name
            );
        }
    }

    pub(crate) fn compile_dynamic_end(&self, resolved: &str) -> Arc<CompiledRegex> {
        if let Some(cached) = self.dynamic_end_cache.read().unwrap().get(resolved) {
            return Arc::clone(cached);
        }
        let compiled = Arc::new(CompiledRegex::compile(resolved, |err| {
            self.warn_invalid_regex_once(resolved, err);
        }));
        let mut cache = self.dynamic_end_cache.write().unwrap();
        Arc::clone(
            cache
                .entry(resolved.to_owned())
                .or_insert_with(|| Arc::clone(&compiled)),
        )
    }

    /// Returns the flattened, priority-ordered candidate rules and referenced external grammars
    /// for `rule_id` when tokenizing under `base_grammar`.
    pub(crate) fn expanded(
        self: &Arc<Self>,
        rule_id: RuleId,
        base_grammar: &Arc<GrammarInner>,
        reg: &Registry,
    ) -> Arc<ExpandedRule> {
        let key = (rule_id, Arc::clone(&base_grammar.scope_name));
        if let Some(cached) = self.expanded_cache.read().unwrap().get(&key) {
            return Arc::clone(cached);
        }

        let mut candidates = Vec::new();
        let mut referenced_grammars = Vec::new();
        let mut seen_grammars = HashSet::new();
        seen_grammars.insert(Arc::as_ptr(self));
        let mut visited_containers = HashSet::new();
        let mut added_rules = HashSet::new();
        // Start expanding the container's patterns without blocking a BeginEnd/BeginWhile rule
        // from matching recursively inside its own body.
        let patterns = match &self.rule(rule_id).kind {
            RuleKind::IncludeOnly { patterns } => {
                visited_containers.insert((Arc::as_ptr(self), rule_id));
                patterns.as_slice()
            }
            RuleKind::BeginEnd { patterns, .. } | RuleKind::BeginWhile { patterns, .. } => {
                patterns.as_slice()
            }
            RuleKind::Match { .. } => &[],
        };
        expand_pattern_list(
            self,
            patterns,
            base_grammar,
            reg,
            &mut visited_containers,
            &mut added_rules,
            &mut seen_grammars,
            &mut referenced_grammars,
            &mut candidates,
        );
        let arc = Arc::new(ExpandedRule {
            candidates,
            referenced_grammars,
        });

        let mut cache = self.expanded_cache.write().unwrap();
        Arc::clone(cache.entry(key).or_insert_with(|| Arc::clone(&arc)))
    }

    /// Expands an injection's target rule into candidates (handles both `IncludeOnly` wrappers
    /// and direct `Match` / `BeginEnd` / `BeginWhile` injection rules).
    pub(crate) fn injection_candidates(
        self: &Arc<Self>,
        rule_id: RuleId,
        base_grammar: &Arc<GrammarInner>,
        reg: &Registry,
    ) -> Arc<ExpandedRule> {
        match &self.rule(rule_id).kind {
            RuleKind::IncludeOnly { .. } => self.expanded(rule_id, base_grammar, reg),
            RuleKind::Match { .. }
            | RuleKind::BeginEnd { .. }
            | RuleKind::BeginWhile { .. } => Arc::new(ExpandedRule {
                candidates: vec![CandidateRule {
                    grammar: Arc::clone(self),
                    rule_id,
                }],
                referenced_grammars: Vec::new(),
            }),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn expand_container(
    grammar: &Arc<GrammarInner>,
    rule_id: RuleId,
    base_grammar: &Arc<GrammarInner>,
    reg: &Registry,
    visited_containers: &mut HashSet<(*const GrammarInner, RuleId)>,
    added_rules: &mut HashSet<(*const GrammarInner, RuleId)>,
    seen_grammars: &mut HashSet<*const GrammarInner>,
    referenced_grammars: &mut Vec<Arc<GrammarInner>>,
    out: &mut Vec<CandidateRule>,
) {
    if seen_grammars.insert(Arc::as_ptr(grammar)) {
        referenced_grammars.push(Arc::clone(grammar));
    }
    let key = (Arc::as_ptr(grammar), rule_id);
    if !visited_containers.insert(key) {
        return;
    }

    let patterns = match &grammar.rule(rule_id).kind {
        RuleKind::IncludeOnly { patterns } => patterns.as_slice(),
        RuleKind::BeginEnd { patterns, .. } | RuleKind::BeginWhile { patterns, .. } => {
            patterns.as_slice()
        }
        RuleKind::Match { .. } => return,
    };

    expand_pattern_list(
        grammar,
        patterns,
        base_grammar,
        reg,
        visited_containers,
        added_rules,
        seen_grammars,
        referenced_grammars,
        out,
    );
}

#[allow(clippy::too_many_arguments)]
fn expand_rule_ref(
    grammar: &Arc<GrammarInner>,
    rule_id: RuleId,
    base_grammar: &Arc<GrammarInner>,
    reg: &Registry,
    visited_containers: &mut HashSet<(*const GrammarInner, RuleId)>,
    added_rules: &mut HashSet<(*const GrammarInner, RuleId)>,
    seen_grammars: &mut HashSet<*const GrammarInner>,
    referenced_grammars: &mut Vec<Arc<GrammarInner>>,
    out: &mut Vec<CandidateRule>,
) {
    if seen_grammars.insert(Arc::as_ptr(grammar)) {
        referenced_grammars.push(Arc::clone(grammar));
    }
    match &grammar.rule(rule_id).kind {
        RuleKind::Match { .. }
        | RuleKind::BeginEnd { .. }
        | RuleKind::BeginWhile { .. } => {
            let key = (Arc::as_ptr(grammar), rule_id);
            if added_rules.insert(key) {
                out.push(CandidateRule {
                    grammar: Arc::clone(grammar),
                    rule_id,
                });
            }
        }
        RuleKind::IncludeOnly { .. } => {
            expand_container(
                grammar,
                rule_id,
                base_grammar,
                reg,
                visited_containers,
                added_rules,
                seen_grammars,
                referenced_grammars,
                out,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn expand_pattern_list(
    grammar: &Arc<GrammarInner>,
    patterns: &[PatternItem],
    base_grammar: &Arc<GrammarInner>,
    reg: &Registry,
    visited_containers: &mut HashSet<(*const GrammarInner, RuleId)>,
    added_rules: &mut HashSet<(*const GrammarInner, RuleId)>,
    seen_grammars: &mut HashSet<*const GrammarInner>,
    referenced_grammars: &mut Vec<Arc<GrammarInner>>,
    out: &mut Vec<CandidateRule>,
) {
    for item in patterns {
        match item {
            PatternItem::Rule(id) => {
                expand_rule_ref(
                    grammar,
                    *id,
                    base_grammar,
                    reg,
                    visited_containers,
                    added_rules,
                    seen_grammars,
                    referenced_grammars,
                    out,
                );
            }
            PatternItem::Include(target) => match target {
                IncludeTarget::SelfRoot => {
                    expand_container(
                        grammar,
                        grammar.root_rule,
                        base_grammar,
                        reg,
                        visited_containers,
                        added_rules,
                        seen_grammars,
                        referenced_grammars,
                        out,
                    );
                }
                IncludeTarget::BaseRoot => {
                    expand_container(
                        base_grammar,
                        base_grammar.root_rule,
                        base_grammar,
                        reg,
                        visited_containers,
                        added_rules,
                        seen_grammars,
                        referenced_grammars,
                        out,
                    );
                }
                IncludeTarget::LocalRepo { name, repo_chain } => {
                    // Search from innermost lexical repository outward to top-level repository.
                    for &repo_id in repo_chain.iter().rev() {
                        if let Some(&target_id) = grammar.repos[repo_id.0 as usize].get(name) {
                            expand_rule_ref(
                                grammar,
                                target_id,
                                base_grammar,
                                reg,
                                visited_containers,
                                added_rules,
                                seen_grammars,
                                referenced_grammars,
                                out,
                            );
                            break;
                        }
                    }
                }
                IncludeTarget::External { scope, repo } => {
                    if let Some(ext) = reg.grammar(scope) {
                        if let Some(repo_name) = repo {
                            if let Some(&target_id) = ext.inner.repos[0].get(repo_name) {
                                expand_rule_ref(
                                    &ext.inner,
                                    target_id,
                                    base_grammar,
                                    reg,
                                    visited_containers,
                                    added_rules,
                                    seen_grammars,
                                    referenced_grammars,
                                    out,
                                );
                            }
                        } else {
                            expand_container(
                                &ext.inner,
                                ext.inner.root_rule,
                                base_grammar,
                                reg,
                                visited_containers,
                                added_rules,
                                seen_grammars,
                                referenced_grammars,
                                out,
                            );
                        }
                    }
                }
            },
        }
    }
}

struct GrammarBuilder {
    rules: Vec<Rule>,
    repos: Vec<HashMap<String, RuleId>>,
}

impl GrammarBuilder {
    fn alloc_placeholder(&mut self) -> RuleId {
        let id = RuleId(self.rules.len() as u32);
        self.rules.push(Rule {
            kind: RuleKind::IncludeOnly {
                patterns: Vec::new(),
            },
        });
        id
    }

    fn alloc_repo(&mut self) -> RepoId {
        let id = RepoId(self.repos.len() as u32);
        self.repos.push(HashMap::new());
        id
    }

    fn parse_repo_into(
        &mut self,
        repo_id: RepoId,
        repo_obj: &Map<String, Value>,
        repo_chain: &[RepoId],
    ) {
        // Reserve rule IDs for all repository entries first so mutual/forward references resolve.
        let mut entries: Vec<(String, RuleId, &Map<String, Value>)> =
            Vec::with_capacity(repo_obj.len());
        for (name, val) in repo_obj {
            if let Some(obj) = val.as_object() {
                let id = self.alloc_placeholder();
                self.repos[repo_id.0 as usize].insert(name.clone(), id);
                entries.push((name.clone(), id, obj));
            }
        }
        for (_, id, obj) in entries {
            let rule = self.parse_rule_body(obj, repo_chain);
            self.rules[id.0 as usize] = rule;
        }
    }

    fn parse_patterns(&mut self, arr: &[Value], repo_chain: &[RepoId]) -> Vec<PatternItem> {
        let mut out = Vec::with_capacity(arr.len());
        for val in arr {
            let Some(obj) = val.as_object() else {
                continue;
            };
            if is_disabled(obj) {
                continue;
            }
            if let Some(include_str) = obj.get("include").and_then(Value::as_str) {
                if let Some(target) = parse_include(include_str, repo_chain) {
                    out.push(PatternItem::Include(target));
                }
                continue;
            }
            let id = self.alloc_placeholder();
            let rule = self.parse_rule_body(obj, repo_chain);
            self.rules[id.0 as usize] = rule;
            out.push(PatternItem::Rule(id));
        }
        out
    }

    fn parse_rule_body(&mut self, obj: &Map<String, Value>, parent_repos: &[RepoId]) -> Rule {
        if is_disabled(obj) {
            return Rule {
                kind: RuleKind::IncludeOnly {
                    patterns: Vec::new(),
                },
            };
        }

        // Extend lexical repository chain if this rule defines its own nested `repository`.
        let mut owned_chain;
        let repo_chain: &[RepoId] =
            if let Some(nested) = obj.get("repository").and_then(Value::as_object) {
                let nested_id = self.alloc_repo();
                owned_chain = parent_repos.to_vec();
                owned_chain.push(nested_id);
                self.parse_repo_into(nested_id, nested, &owned_chain);
                &owned_chain
            } else {
                parent_repos
            };

        let name = non_empty_str(obj, "name").map(str::to_owned);
        let content_name = non_empty_str(obj, "contentName").map(str::to_owned);

        if let Some(match_pat) = obj.get("match").and_then(Value::as_str) {
            let captures = obj
                .get("captures")
                .and_then(Value::as_object)
                .map(|m| self.parse_captures(m, repo_chain))
                .unwrap_or_default();
            return Rule {
                kind: RuleKind::Match {
                    pattern: LazyRegex::new(match_pat.to_owned()),
                    name,
                    captures,
                },
            };
        }

        if let Some(begin_pat) = obj.get("begin").and_then(Value::as_str) {
            let fallback_captures = obj.get("captures").and_then(Value::as_object);
            let begin_captures = obj
                .get("beginCaptures")
                .and_then(Value::as_object)
                .or(fallback_captures)
                .map(|m| self.parse_captures(m, repo_chain))
                .unwrap_or_default();
            let patterns = obj
                .get("patterns")
                .and_then(Value::as_array)
                .map(|arr| self.parse_patterns(arr, repo_chain))
                .unwrap_or_default();

            if let Some(while_pat) = obj.get("while").and_then(Value::as_str) {
                let while_pattern = if has_backrefs(while_pat) {
                    WhilePattern::Dynamic(while_pat.to_owned())
                } else {
                    WhilePattern::Static(LazyRegex::new(while_pat.to_owned()))
                };
                let while_captures = obj
                    .get("whileCaptures")
                    .and_then(Value::as_object)
                    .or(fallback_captures)
                    .map(|m| self.parse_captures(m, repo_chain))
                    .unwrap_or_default();
                return Rule {
                    kind: RuleKind::BeginWhile {
                        begin: LazyRegex::new(begin_pat.to_owned()),
                        while_pattern,
                        name,
                        content_name,
                        begin_captures,
                        while_captures,
                        patterns,
                    },
                };
            }

            let end = match obj.get("end").and_then(Value::as_str) {
                Some(end_pat) if has_backrefs(end_pat) => EndPattern::Dynamic(end_pat.to_owned()),
                Some(end_pat) => EndPattern::Static(LazyRegex::new(end_pat.to_owned())),
                None => EndPattern::Never,
            };

            let end_captures = obj
                .get("endCaptures")
                .and_then(Value::as_object)
                .or(fallback_captures)
                .map(|m| self.parse_captures(m, repo_chain))
                .unwrap_or_default();

            let apply_end_pattern_last = is_truthy(obj.get("applyEndPatternLast"));

            return Rule {
                kind: RuleKind::BeginEnd {
                    begin: LazyRegex::new(begin_pat.to_owned()),
                    end,
                    name,
                    content_name,
                    begin_captures,
                    end_captures,
                    patterns,
                    apply_end_pattern_last,
                },
            };
        }

        if let Some(include_str) = obj.get("include").and_then(Value::as_str) {
            let patterns = parse_include(include_str, repo_chain)
                .into_iter()
                .map(PatternItem::Include)
                .collect();
            return Rule {
                kind: RuleKind::IncludeOnly { patterns },
            };
        }

        let patterns = obj
            .get("patterns")
            .and_then(Value::as_array)
            .map(|arr| self.parse_patterns(arr, repo_chain))
            .unwrap_or_default();
        Rule {
            kind: RuleKind::IncludeOnly { patterns },
        }
    }

    fn parse_captures(
        &mut self,
        map: &Map<String, Value>,
        repo_chain: &[RepoId],
    ) -> Vec<(usize, CaptureRule)> {
        let mut out = Vec::new();
        for (k, v) in map {
            let Ok(idx) = k.parse::<usize>() else {
                continue;
            };
            let Some(obj) = v.as_object() else {
                continue;
            };
            let name = non_empty_str(obj, "name").map(str::to_owned);
            let patterns_rule = obj
                .get("patterns")
                .and_then(Value::as_array)
                .filter(|arr| !arr.is_empty())
                .map(|arr| {
                    let id = self.alloc_placeholder();
                    let patterns = self.parse_patterns(arr, repo_chain);
                    self.rules[id.0 as usize] = Rule {
                        kind: RuleKind::IncludeOnly { patterns },
                    };
                    id
                });
            if name.is_some() || patterns_rule.is_some() {
                out.push((idx, CaptureRule { name, patterns_rule }));
            }
        }
        out.sort_by_key(|(idx, _)| *idx);
        out
    }
}

fn parse_include(raw: &str, repo_chain: &[RepoId]) -> Option<IncludeTarget> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if s == "$self" {
        return Some(IncludeTarget::SelfRoot);
    }
    if s == "$base" {
        return Some(IncludeTarget::BaseRoot);
    }
    if let Some(repo) = s.strip_prefix('#') {
        if repo.is_empty() {
            return None;
        }
        return Some(IncludeTarget::LocalRepo {
            name: repo.to_owned(),
            repo_chain: repo_chain.to_vec(),
        });
    }
    if let Some((scope, repo)) = s.split_once('#') {
        if scope.is_empty() {
            return None;
        }
        let repo_opt = (!repo.is_empty()).then(|| repo.to_owned());
        return Some(IncludeTarget::External {
            scope: scope.to_owned(),
            repo: repo_opt,
        });
    }
    Some(IncludeTarget::External {
        scope: s.to_owned(),
        repo: None,
    })
}

fn non_empty_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn is_truthy(val: Option<&Value>) -> bool {
    match val {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().is_some_and(|i| i != 0),
        Some(Value::String(s)) => s == "1" || s.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

fn is_disabled(obj: &Map<String, Value>) -> bool {
    is_truthy(obj.get("disabled"))
}

fn parse_grammar_file(path: &Path, bytes: &[u8]) -> Result<Value, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let looks_xml = bytes
        .iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| b == b'<');

    if matches!(ext.as_deref(), Some("tmlanguage" | "plist")) || looks_xml {
        let pv = plist::from_bytes::<plist::Value>(bytes).map_err(|e| e.to_string())?;
        return Ok(plist_to_json(pv));
    }

    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
    serde_json::from_str(stripped).map_err(|e| e.to_string())
}

fn plist_to_json(v: plist::Value) -> Value {
    match v {
        plist::Value::Array(arr) => Value::Array(arr.into_iter().map(plist_to_json).collect()),
        plist::Value::Dictionary(dict) => {
            let mut map = Map::with_capacity(dict.len());
            for (k, val) in dict {
                map.insert(k, plist_to_json(val));
            }
            Value::Object(map)
        }
        plist::Value::Boolean(b) => Value::Bool(b),
        plist::Value::String(s) => Value::String(s),
        plist::Value::Integer(i) => {
            if let Some(n) = i.as_signed() {
                Value::from(n)
            } else if let Some(n) = i.as_unsigned() {
                Value::from(n)
            } else {
                Value::Null
            }
        }
        plist::Value::Real(f) => Value::from(f),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_carries_embedded_languages() {
        let mut embedded = BTreeMap::new();
        embedded.insert("meta.embedded.block.js".into(), "javascript".into());
        embedded.insert("meta.embedded.block.css".into(), "css".into());

        let reg = Registry::new(&[GrammarContribution {
            language: Some("html".into()),
            scope_name: "text.html.test".into(),
            path: PathBuf::from("nonexistent.json"),
            embedded_languages: embedded.clone(),
            injection_to: Vec::new(),
        }]);

        assert_eq!(reg.embedded_languages("text.html.test"), Some(&embedded));
        assert_eq!(reg.embedded_languages("source.unknown"), None);
    }
}
