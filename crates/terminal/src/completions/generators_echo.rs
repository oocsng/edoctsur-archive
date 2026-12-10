//! `echo` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/echo.ts`.

use super::generators::{GeneratorContext, GeneratorSuggestion};

pub(super) fn has_custom(id: &str) -> bool {
    id == "echo:environmentVariableGenerator"
}

/// `environmentVariableGenerator` (`echo.ts:1-14`).
pub(super) fn custom(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<GeneratorSuggestion>> {
    has_custom(id).then(|| variables(&ctx.tokens, ctx.env_vars()))
}

pub(super) fn variables(
    tokens: &[String],
    env: Vec<(String, String)>,
) -> Vec<GeneratorSuggestion> {
    if tokens.len() >= 3 && !tokens.last().is_some_and(|t| t.starts_with('$')) {
        return Vec::new();
    }
    env.into_iter()
        .map(|(key, _)| GeneratorSuggestion::described(format!("${key}"), "Environment Variable"))
        .collect()
}
