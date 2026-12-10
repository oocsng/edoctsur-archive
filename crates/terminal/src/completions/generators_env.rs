//! `env` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/env.ts`.

use super::generators::{GeneratorContext, GeneratorSuggestion};

pub(super) fn has_custom(id: &str) -> bool {
    id == "env:environmentVariables"
}

/// `environmentVariables` (`env.ts:1-11`).
pub(super) fn custom(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<GeneratorSuggestion>> {
    has_custom(id).then(|| variables(ctx.env_vars()))
}

/// Code-OSS suggests `Object.values` of the environment, not the names.
pub(super) fn variables(env: Vec<(String, String)>) -> Vec<GeneratorSuggestion> {
    env.into_iter()
        .map(|(_, value)| GeneratorSuggestion::described(value, "Environment variable"))
        .collect()
}
