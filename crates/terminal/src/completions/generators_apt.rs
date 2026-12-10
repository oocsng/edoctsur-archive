//! `apt` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/apt.ts`.

use super::generators::{GeneratorContext, GeneratorSuggestion};

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(id, "apt:installedPackages" | "apt:upgradablePackages")
}

pub(super) fn has_custom(id: &str) -> bool {
    id == "apt:packages"
}

/// `installedPackages` / `upgradablePackages` (`apt.ts:37-67`).
pub(super) fn post_process(id: &str, stdout: &str) -> Option<Vec<GeneratorSuggestion>> {
    has_post_process(id).then(|| {
        stdout
            .trim()
            .split('\n')
            .map(|line| {
                // `substring(0, indexOf("/"))` is empty without a slash.
                let name = line.split_once('/').map_or("", |(name, _)| name);
                GeneratorSuggestion::described(name, "Package")
            })
            .collect()
    })
}

/// `packages` (`apt.ts:3-35`).
pub(super) fn custom(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<GeneratorSuggestion>> {
    if !has_custom(id) {
        return None;
    }
    let token = ctx.tokens.last().map_or("", String::as_str);
    if token.is_empty() {
        return Some(Vec::new());
    }
    let out = ctx.execute("apt", &["list"])?;
    Some(parse_packages(&out.stdout, token))
}

pub(super) fn parse_packages(stdout: &str, token: &str) -> Vec<GeneratorSuggestion> {
    stdout
        .trim()
        .split('\n')
        .filter(|line| line.starts_with(token))
        .map(|line| {
            let name = line.split_once('/').map_or(line, |(name, _)| name);
            GeneratorSuggestion::described(name, "Package")
        })
        .collect()
}
