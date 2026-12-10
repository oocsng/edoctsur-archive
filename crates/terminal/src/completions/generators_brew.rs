//! `brew` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/brew.ts`.

use super::generators::{GeneratorContext, GeneratorSuggestion};

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(
        id,
        "brew:servicesGenerator"
            | "brew:repositoriesGenerator"
            | "brew:formulaeGenerator"
            | "brew:outdatedformulaeGenerator"
            | "brew:generateAllFormulae"
            | "brew:generateAllCasks"
            | "brew:generateAliases"
            | "brew:cask:uninstall"
    )
}

pub(super) fn has_custom(id: &str) -> bool {
    id == "brew:abv:--category"
}

pub(super) fn post_process(
    id: &str,
    stdout: &str,
    ctx: &GeneratorContext<'_>,
) -> Option<Vec<GeneratorSuggestion>> {
    if !has_post_process(id) {
        return None;
    }
    let lines = stdout.split('\n');
    let all = |description: &str| {
        stdout
            .split('\n')
            .map(|line| GeneratorSuggestion::described(line, description))
            .collect::<Vec<_>>()
    };
    Some(match id {
        // `brew.ts:1-13`. `servicesGenerator(action)` is one id here: the action is the
        // subcommand after `services`.
        "brew:servicesGenerator" => {
            let action = ctx
                .tokens
                .iter()
                .skip_while(|t| *t != "services")
                .nth(1)
                .map_or_else(String::new, |sub| capitalize(sub));
            lines
                .filter(|line| !line.contains("unbound"))
                .map(|line| GeneratorSuggestion::described(line, format!("{action} {line}")))
                .collect()
        }
        // `brew.ts:15-20`
        "brew:repositoriesGenerator" => lines.map(GeneratorSuggestion::simple).collect(),
        // `brew.ts:22-34`
        "brew:formulaeGenerator" => lines
            .filter(|line| !line.contains('='))
            .map(|line| GeneratorSuggestion::described(line, "Installed formula"))
            .collect(),
        // `brew.ts:36-45`
        "brew:outdatedformulaeGenerator" => all("Outdated formula"),
        // `brew.ts:47-57`
        "brew:generateAllFormulae" => all("Formula"),
        // `brew.ts:59-69`
        "brew:generateAllCasks" => all("Cask"),
        // `brew.ts:70-85`
        "brew:generateAliases" => lines
            .filter(|line| !line.trim().is_empty())
            .map(|line| GeneratorSuggestion::described(line, format!("Execute alias {line}")))
            .collect(),
        // `brew.ts:1280-1291`
        _ => all("Installed formula"),
    })
}

/// `brew info --category` (`brew.ts:315-335`).
pub(super) fn custom(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<GeneratorSuggestion>> {
    if !has_custom(id) {
        return None;
    }
    let typed = ctx.tokens.get(2..ctx.tokens.len().saturating_sub(1)).unwrap_or_default();
    let names: &[&str] = if typed.iter().any(|t| !t.starts_with('-')) {
        &["install", "install-on-request", "build-error"]
    } else {
        &["cask-install", "os-version"]
    };
    Some(names.iter().copied().map(GeneratorSuggestion::simple).collect())
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}
