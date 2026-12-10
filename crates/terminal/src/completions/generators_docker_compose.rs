//! `docker-compose` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/docker-compose.ts`.

use super::generators::GeneratorContext;

#[cfg(test)]
pub(super) fn has_script(id: &str) -> bool {
    matches!(
        id,
        "docker-compose:servicesGenerator" | "docker-compose:profilesGenerator"
    )
}

/// `script(tokens)` of `servicesGenerator` / `profilesGenerator` (`docker-compose.ts:1-30`).
pub(super) fn resolve_script(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<String>> {
    let what = match id {
        "docker-compose:servicesGenerator" => "--services",
        "docker-compose:profilesGenerator" => "--profiles",
        _ => return None,
    };
    let mut argv: Vec<&str> = if ctx.tokens.first().is_some_and(|t| t == "docker") {
        vec!["docker", "compose"]
    } else {
        vec!["docker-compose"]
    };
    let mut rest = ctx.tokens.iter();
    while let Some(token) = rest.next() {
        if token == "-f"
            && let Some(file) = rest.next()
        {
            argv.extend(["-f", file]);
        }
    }
    argv.extend(["config", what]);
    Some(argv.into_iter().map(str::to_string).collect())
}
