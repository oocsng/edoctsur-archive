//! `id` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/id.ts`.

use super::generators::GeneratorSuggestion;

pub(super) fn has_post_process(id: &str) -> bool {
    id == "id:"
}

/// macOS user list (`id.ts:61-69`).
pub(super) fn post_process(id: &str, stdout: &str) -> Option<Vec<GeneratorSuggestion>> {
    has_post_process(id).then(|| {
        stdout
            .trim()
            .split('\n')
            .map(GeneratorSuggestion::simple)
            .collect()
    })
}
