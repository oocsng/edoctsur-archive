//! `killall` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/killall.ts`.

use super::generators::GeneratorSuggestion;

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(id, "killall:" | "killall:-u")
}

pub(super) fn post_process(id: &str, stdout: &str) -> Option<Vec<GeneratorSuggestion>> {
    let lines = stdout.trim().split('\n');
    Some(match id {
        // `killall.ts:45-70`
        "killall:" => lines
            .map(|path| {
                let name = path.rsplit('/').next().unwrap_or(path);
                GeneratorSuggestion::described(name, path)
            })
            .collect(),
        // `killall.ts:115-123`
        "killall:-u" => lines.map(GeneratorSuggestion::simple).collect(),
        _ => return None,
    })
}
