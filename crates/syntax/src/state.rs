use std::fmt;
use std::sync::Arc;

use crate::grammar::GrammarInner;
use crate::regex::CompiledRegex;
use crate::rule::RuleId;

/// Immutable, structurally shared tokenizer state carried from one line to the next.
/// `StateStack::initial()` represents the state before line 0 of a document.
#[derive(Clone)]
pub struct StateStack(pub(crate) Option<Arc<StateFrame>>);

impl StateStack {
    pub(crate) fn initial() -> Self {
        Self(None)
    }

    pub(crate) fn from_frame(frame: Arc<StateFrame>) -> Self {
        Self(Some(frame))
    }

    pub(crate) fn top(&self) -> Option<&Arc<StateFrame>> {
        self.0.as_ref()
    }
}

impl PartialEq for StateStack {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => state_frame_eq(a, b),
            _ => false,
        }
    }
}

impl Eq for StateStack {}

impl fmt::Debug for StateStack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            None => write!(f, "StateStack(INITIAL)"),
            Some(frame) => {
                let mut scopes = Vec::new();
                let mut cur = Some(frame);
                while let Some(fr) = cur {
                    scopes.push((fr.grammar.scope_name.as_ref(), fr.rule_id.0));
                    cur = fr.parent.as_ref();
                }
                scopes.reverse();
                f.debug_tuple("StateStack").field(&scopes).finish()
            }
        }
    }
}

pub(crate) struct StateFrame {
    pub(crate) parent: Option<Arc<StateFrame>>,
    pub(crate) grammar: Arc<GrammarInner>,
    pub(crate) rule_id: RuleId,
    /// Scopes active for the rule's `begin`/`end` delimiters (`parent.content_scopes + rule.name`).
    pub(crate) name_scopes: Vec<Arc<str>>,
    /// Scopes active inside the rule body (`name_scopes + rule.contentName`).
    pub(crate) content_scopes: Vec<Arc<str>>,
    /// Resolved `end` regex source when the rule's `end` had backreferences.
    pub(crate) resolved_end: Option<Arc<str>>,
    /// Compiled dynamic `end` regex corresponding to `resolved_end`.
    pub(crate) compiled_end: Option<Arc<CompiledRegex>>,
}

fn state_frame_eq(a: &Arc<StateFrame>, b: &Arc<StateFrame>) -> bool {
    let mut cur_a = Some(a);
    let mut cur_b = Some(b);
    loop {
        match (cur_a, cur_b) {
            (None, None) => return true,
            (Some(fa), Some(fb)) => {
                if Arc::ptr_eq(fa, fb) {
                    return true;
                }
                if fa.rule_id != fb.rule_id
                    || fa.grammar.scope_name != fb.grammar.scope_name
                    || fa.resolved_end != fb.resolved_end
                    || fa.name_scopes != fb.name_scopes
                    || fa.content_scopes != fb.content_scopes
                {
                    return false;
                }
                cur_a = fa.parent.as_ref();
                cur_b = fb.parent.as_ref();
            }
            _ => return false,
        }
    }
}
