//! `yo` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/yo.ts`.

use super::generators::GeneratorSuggestion;

pub(super) fn has_post_process(id: &str) -> bool {
    id == "yo:yeomanGeneratorList"
}

/// `yeomanGeneratorList` (`yo.ts:24-50`).
pub(super) fn post_process(id: &str, stdout: &str) -> Option<Vec<GeneratorSuggestion>> {
    has_post_process(id).then(|| {
        stdout
            .split('\n')
            .filter(|line| !line.trim().is_empty() && *line != "Available Generators:")
            .map(|line| {
                let title = title_case(line);
                GeneratorSuggestion {
                    name: line.trim().to_string(),
                    description: Some(format!("{title} Generator")),
                    display_name: Some(title),
                    ..GeneratorSuggestion::default()
                }
            })
            .collect()
    })
}

/// `toTitleCase` (`yo.ts:1-9`): each `\w\S*` run is capitalized, the rest of it lowercased.
fn title_case(s: &str) -> String {
    let mut in_word = false;
    s.trim()
        .chars()
        .map(|c| {
            if c.is_whitespace() {
                in_word = false;
                c
            } else if in_word {
                c.to_ascii_lowercase()
            } else {
                in_word = c.is_ascii_alphanumeric() || c == '_';
                c.to_ascii_uppercase()
            }
        })
        .collect()
}
