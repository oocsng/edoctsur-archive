//! `chown` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/chown.ts`.

use super::generators::{GeneratorContext, GeneratorSuggestion};

pub(super) fn has_custom(id: &str) -> bool {
    id == "chown:existingUsersandGroups"
}

/// `existingUsersandGroups` (`chown.ts:1-49`): users, or groups once a `:` is typed.
pub(super) fn custom(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<GeneratorSuggestion>> {
    if !has_custom(id) {
        return None;
    }
    let script = if ctx.tokens.iter().any(|t| t.contains(':')) {
        "dscl . -list /Groups PrimaryGroupID | tr -s ' '| sort -r"
    } else {
        "dscl . -list /Users UniqueID | tr -s ' '| sort -r"
    };
    let out = ctx.execute("bash", &["-c", script])?;
    Some(parse_table(&out.stdout, &ctx.tokens))
}

/// Parses `name id` rows; with an `-n` flag the numeric id is suggested instead of the name.
pub(super) fn parse_table(stdout: &str, tokens: &[String]) -> Vec<GeneratorSuggestion> {
    let colon = tokens.iter().any(|t| t.contains(':'));
    let numeric = tokens
        .iter()
        .any(|t| t.strip_prefix('-').is_some_and(|rest| rest.contains('n')));
    stdout
        .split('\n')
        .map(|line| {
            let mut cols = line.split(' ');
            let name = cols.next().unwrap_or("");
            let number = cols.next();
            let (kind, id_label) = if colon { ("Group", "gid") } else { ("User", "uid") };
            let (label, detail) = if numeric {
                (number.unwrap_or(""), name.to_string())
            } else {
                (name, format!("{id_label}: {}", number.unwrap_or("undefined")))
            };
            GeneratorSuggestion::described(label, format!("{kind} - {detail}"))
        })
        .collect()
}
