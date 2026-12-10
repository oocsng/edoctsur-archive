//! `which` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/which.ts`.

use super::generators::GeneratorSuggestion;

pub(super) fn has_post_process(id: &str) -> bool {
    id == "which:programGenerator"
}

/// `programGenerator` (`which.ts:1-12`).
pub(super) fn post_process(id: &str, stdout: &str) -> Option<Vec<GeneratorSuggestion>> {
    has_post_process(id).then(|| {
        stdout
            .split('\n')
            .map(|path| {
                let name = path.rsplit('/').next().unwrap_or(path);
                GeneratorSuggestion::described(name, "Executable file")
            })
            .collect()
    })
}
