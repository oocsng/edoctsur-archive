//! `npx` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/npx.ts`.

use super::generators::GeneratorSuggestion;

pub(super) fn has_post_process(id: &str) -> bool {
    id == "npx:"
}

/// Local `node_modules/.bin` entries (`npx.ts:13-28`).
pub(super) fn post_process(id: &str, stdout: &str) -> Option<Vec<GeneratorSuggestion>> {
    has_post_process(id).then(|| stdout.split('\n').map(GeneratorSuggestion::simple).collect())
}
