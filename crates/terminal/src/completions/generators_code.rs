//! `code` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/code.ts`.
//! Shared by `code`, `code-insiders`, `code-tunnel` and `code-tunnel-insiders`.

use super::generators::GeneratorSuggestion;

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(
        id,
        "code:createCodeGenerators"
            | "code-insiders:createCodeGenerators"
            | "code-tunnel:createCodeGenerators"
            | "code-tunnel-insiders:createCodeGenerators"
    )
}

/// `parseInstalledExtensions` (`code.ts:373-383`).
pub(super) fn post_process(id: &str, stdout: &str) -> Option<Vec<GeneratorSuggestion>> {
    has_post_process(id).then(|| {
        stdout
            .split('\n')
            .filter(|line| !line.is_empty())
            .map(|line| {
                let mut parts = line.split('@');
                let name = parts.next().unwrap_or("");
                let version = parts.next().unwrap_or("undefined");
                GeneratorSuggestion::described(name, format!("Version: {version}"))
            })
            .collect()
    })
}
