//! `pnpm` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/pnpm.ts`.

use super::generators::{GeneratorContext, GeneratorSuggestion};
use super::git_generators::filter_messages;
use super::{generators_npm, generators_yarn};

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(
        id,
        "pnpm:searchBranches"
            | "pnpm:generatorInstalledPackages"
            | "pnpm:npmScriptsGenerator"
            | "pnpm:dependenciesGenerator"
    )
}

pub(super) fn has_custom(id: &str) -> bool {
    id == "pnpm:npmSearchGenerator"
}

pub(super) fn post_process(
    id: &str,
    stdout: &str,
    ctx: &GeneratorContext<'_>,
) -> Option<Vec<GeneratorSuggestion>> {
    match id {
        // `pnpm.ts:8-9`: imported from `npm.ts` and `yarn.ts`.
        "pnpm:npmScriptsGenerator" => {
            generators_npm::post_process("npm:npmScriptsGenerator", stdout)
        }
        "pnpm:dependenciesGenerator" => {
            generators_yarn::post_process("yarn:dependenciesGenerator", stdout, ctx)
        }
        // `pnpm.ts:17-49`
        "pnpm:searchBranches" => Some(branches(stdout)),
        // `pnpm.ts:51-90`
        "pnpm:generatorInstalledPackages" => Some(installed_packages(stdout)),
        _ => None,
    }
}

pub(super) fn custom(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<GeneratorSuggestion>> {
    has_custom(id).then(|| generators_npm::custom("npm:npmSearchGenerator", ctx))?
}

fn branches(stdout: &str) -> Vec<GeneratorSuggestion> {
    let output = filter_messages(stdout);
    if output.starts_with("fatal:") {
        return Vec::new();
    }
    output
        .split('\n')
        .map(|line| {
            let mut parts = line.split_whitespace();
            let marker = parts.next();
            let marked = parts.next().is_some();
            if marked && marker == Some("*") {
                let name = line.replacen('*', "", 1);
                GeneratorSuggestion::described(name.trim(), "Current branch")
            } else if marked && marker == Some("+") {
                GeneratorSuggestion::described(line.replacen('+', "", 1).trim(), "Branch")
            } else {
                GeneratorSuggestion::described(line.trim(), "Branch")
            }
        })
        .collect()
}

/// `pnpm ls` rows become `name@version`, skipping headers and workspace links.
fn installed_packages(stdout: &str) -> Vec<GeneratorSuggestion> {
    if stdout.contains("ERR_PNPM") {
        return Vec::new();
    }
    stdout
        .split('\n')
        .skip(3)
        .filter(|row| {
            !row.is_empty()
                && !row.to_lowercase().contains("dependencies")
                && !row.contains("link:")
        })
        .map(|row| GeneratorSuggestion::simple(row.replacen(char::is_whitespace, "@", 1)))
        .collect()
}
