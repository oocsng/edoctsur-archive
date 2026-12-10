//! `yarn` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/yarn.ts`.

use serde_json::Value;

use super::generators::{GeneratorContext, GeneratorSuggestion};
use super::generators_npm;

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(
        id,
        "yarn:allDependenciesGenerator"
            | "yarn:configList"
            | "yarn:dependenciesGenerator"
            | "yarn:createCLIsGenerator"
            | "yarn:npmScriptsGenerator"
    )
}

pub(super) fn has_custom(id: &str) -> bool {
    matches!(
        id,
        "yarn:getGlobalPackagesGenerator" | "yarn:npmSearchGenerator"
    )
}

pub(super) fn has_script(id: &str) -> bool {
    id == "yarn:createCLIsGenerator"
}

/// `yarn:run` and `yarn:alias` are both `yarnScriptParserDirectives`.
pub(super) fn has_alias(id: &str) -> bool {
    matches!(id, "yarn:run" | "yarn:alias")
}

/// `createCLIsGenerator.script` (`yarn.ts:357-370`).
pub(super) fn resolve_script(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<String>> {
    if !has_script(id) {
        return None;
    }
    let term = ctx.tokens.last().filter(|t| !t.is_empty())?;
    Some(vec![
        "curl".to_string(),
        "-s".to_string(),
        "-H".to_string(),
        "Accept: application/json".to_string(),
        format!("https://api.npms.io/v2/search?q=create-{term}&size=20"),
    ])
}

pub(super) fn post_process(
    id: &str,
    stdout: &str,
    ctx: &GeneratorContext<'_>,
) -> Option<Vec<GeneratorSuggestion>> {
    let json = || serde_json::from_str::<Value>(stdout).unwrap_or_default();
    match id {
        // `yarn.ts:95-111`
        "yarn:allDependenciesGenerator" => Some(
            json()["data"]["trees"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|tree| tree["name"].as_str()?.split('@').next())
                .map(GeneratorSuggestion::simple)
                .collect(),
        ),
        // `yarn.ts:113-138`
        "yarn:configList" => Some(config_keys(stdout)),
        // `yarn.ts:140-175`
        "yarn:dependenciesGenerator" => {
            Some(generators_npm::parse_dependencies(stdout, &ctx.tokens))
        }
        // `yarn.ts:374-385`: strips the `create-` prefix.
        "yarn:createCLIsGenerator" => Some(
            json()["results"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| {
                    let package = &item["package"];
                    let name = package["name"].as_str()?;
                    Some(GeneratorSuggestion {
                        name: name.chars().skip(7).collect(),
                        description: package["description"].as_str().map(str::to_string),
                        ..GeneratorSuggestion::default()
                    })
                })
                .collect(),
        ),
        // `yarn.ts:6`: imported from `npm.ts`.
        "yarn:npmScriptsGenerator" => {
            generators_npm::post_process("npm:npmScriptsGenerator", stdout)
        }
        _ => None,
    }
}

/// The keys of the first `{...}` block, with upstream's two quoting replacements.
fn config_keys(stdout: &str) -> Vec<GeneratorSuggestion> {
    let (Some(start), Some(end)) = (stdout.find('{'), stdout.find('}')) else {
        return Vec::new();
    };
    let Some(block) = stdout.get(start..=end) else {
        return Vec::new();
    };
    let block = block
        .replacen("lastUpdateCheck", "'lastUpdateCheck'", 1)
        .replacen("registry", "'lastUpdateCheck'", 1);
    serde_json::from_str::<serde_json::Map<String, Value>>(&block)
        .map(|config| config.keys().map(GeneratorSuggestion::simple).collect())
        .unwrap_or_default()
}

pub(super) fn custom(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<GeneratorSuggestion>> {
    match id {
        "yarn:npmSearchGenerator" => generators_npm::custom("npm:npmSearchGenerator", ctx),
        // `getGlobalPackagesGenerator` (`yarn.ts:55-93`).
        "yarn:getGlobalPackagesGenerator" => {
            let dir = ctx.execute("yarn", &["global", "dir"])?;
            let path = format!("{}/package.json", dir.stdout.trim());
            let out = ctx.execute("cat", &[&path])?;
            Some(parse_global_packages(&out.stdout, &ctx.tokens))
        }
        _ => None,
    }
}

pub(super) fn parse_global_packages(
    package_json: &str,
    tokens: &[String],
) -> Vec<GeneratorSuggestion> {
    let pkg: Value = serde_json::from_str(package_json).unwrap_or_default();
    ["dependencies", "devDependencies"]
        .iter()
        .filter_map(|group| pkg[*group].as_object())
        .flat_map(|deps| deps.keys())
        .filter(|name| !tokens.contains(name))
        .map(GeneratorSuggestion::simple)
        .collect()
}

/// `yarnScriptParserDirectives.alias` (`yarn.ts:8-27`).
pub(super) fn resolve_alias(token: &str, ctx: &GeneratorContext<'_>) -> Option<String> {
    let prefix = ctx.execute("npm", &["prefix"])?;
    if prefix.status != 0 {
        return None;
    }
    let path = format!("{}/package.json", prefix.stdout.trim());
    parse_script_alias(&ctx.execute("cat", &[&path])?.stdout, token)
}

pub(super) fn parse_script_alias(package_json: &str, token: &str) -> Option<String> {
    let pkg: Value = serde_json::from_str(package_json).ok()?;
    let script = pkg["scripts"][token].as_str()?;
    (!script.is_empty()).then(|| script.to_string())
}
