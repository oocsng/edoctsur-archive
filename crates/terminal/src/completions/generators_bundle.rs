//! `bundle` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/bundle.ts`.

use super::generators::GeneratorSuggestion;

pub(super) fn has_post_process(id: &str) -> bool {
    id == "bundle:gemfileGemsGenerator"
}

/// `gemfileGemsGenerator` (`bundle.ts:1-12`).
pub(super) fn post_process(id: &str, stdout: &str) -> Option<Vec<GeneratorSuggestion>> {
    has_post_process(id).then(|| {
        stdout
            .split('\n')
            .map(|gem| GeneratorSuggestion::described(gem, "Gem"))
            .collect()
    })
}
