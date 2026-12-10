//! `kill` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/kill.ts`.

use super::generators::GeneratorSuggestion;

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(id, "kill:" | "kill:-s")
}

pub(super) fn post_process(id: &str, stdout: &str) -> Option<Vec<GeneratorSuggestion>> {
    Some(match id {
        // `kill.ts:17-31`. A row without a command throws upstream, which drops every row.
        "kill:" => stdout
            .split('\n')
            .map(|line| {
                let mut cols = line.split_whitespace();
                let (pid, path) = (cols.next()?, cols.next()?);
                let name = path.rsplit('/').next().unwrap_or(path);
                Some(GeneratorSuggestion {
                    name: pid.to_string(),
                    display_name: Some(format!("{pid} ({name})")),
                    description: Some(path.to_string()),
                    ..GeneratorSuggestion::default()
                })
            })
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default(),
        // `kill.ts:39-48`: every `\w+` run is a signal name.
        "kill:-s" => stdout
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|word| !word.is_empty())
            .map(|name| {
                GeneratorSuggestion::described(name, format!("Send {name} instead of TERM"))
            })
            .collect(),
        _ => return None,
    })
}
