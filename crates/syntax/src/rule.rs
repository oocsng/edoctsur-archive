use std::sync::OnceLock;

use crate::grammar::GrammarInner;
use crate::regex::CompiledRegex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RuleId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RepoId(pub(crate) u32);

pub(crate) struct LazyRegex {
    pattern: String,
    compiled: OnceLock<CompiledRegex>,
}

impl LazyRegex {
    pub(crate) fn new(pattern: String) -> Self {
        Self {
            pattern,
            compiled: OnceLock::new(),
        }
    }

    pub(crate) fn get(&self, grammar: &GrammarInner) -> &CompiledRegex {
        self.compiled.get_or_init(|| {
            CompiledRegex::compile(&self.pattern, |err| {
                grammar.warn_invalid_regex_once(&self.pattern, err);
            })
        })
    }
}

pub(crate) enum EndPattern {
    Static(LazyRegex),
    Dynamic(String),
    Never,
}

pub(crate) struct CaptureRule {
    pub(crate) name: Option<String>,
    pub(crate) patterns_rule: Option<RuleId>,
}

pub(crate) enum IncludeTarget {
    SelfRoot,
    BaseRoot,
    LocalRepo {
        name: String,
        repo_chain: Vec<RepoId>,
    },
    External {
        scope: String,
        repo: Option<String>,
    },
}

pub(crate) enum PatternItem {
    Rule(RuleId),
    Include(IncludeTarget),
}

pub(crate) struct Rule {
    pub(crate) kind: RuleKind,
}

pub(crate) enum RuleKind {
    Match {
        pattern: LazyRegex,
        name: Option<String>,
        captures: Vec<(usize, CaptureRule)>,
    },
    BeginEnd {
        begin: LazyRegex,
        end: EndPattern,
        name: Option<String>,
        content_name: Option<String>,
        begin_captures: Vec<(usize, CaptureRule)>,
        end_captures: Vec<(usize, CaptureRule)>,
        patterns: Vec<PatternItem>,
        apply_end_pattern_last: bool,
    },
    IncludeOnly {
        patterns: Vec<PatternItem>,
    },
    /// Placeholder for `begin`/`while` rules (Task 6).
    BeginWhileUnsupported,
}
