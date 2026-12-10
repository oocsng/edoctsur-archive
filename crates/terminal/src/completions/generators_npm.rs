//! `npm` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/npm.ts`.
//! `npmSearchGenerator` and `npmScriptsGenerator` are shared with `yarn` and `pnpm`.

use std::fs;
use std::path::Path;

use serde_json::Value;

use super::generators::{GeneratorContext, GeneratorSuggestion};

/// The walk-up script of `npmScriptsGenerator` and the `dependenciesGenerator`s (`npm.ts:211-215`).
const PACKAGE_JSON_SCRIPT: &str =
    "until [[ -f package.json ]] || [[ $PWD = ' / ' ]]; do cd ..; done; cat package.json";

pub(super) fn has_post_process(id: &str) -> bool {
    id == "npm:npmScriptsGenerator"
}

pub(super) fn has_custom(id: &str) -> bool {
    matches!(
        id,
        "npm:npmSearchGenerator" | "npm:workspaceGenerator" | "npm:dependenciesGenerator"
    )
}

/// Answers [`PACKAGE_JSON_SCRIPT`] in-process: no bash needed, and without a `package.json`
/// the upstream loop spins until its timeout, which also yields nothing.
pub(super) fn package_json_script_output(args: &[String], cwd: &Path) -> Option<String> {
    (args.last()? == PACKAGE_JSON_SCRIPT).then(|| read_package_json(cwd))
}

/// The nearest `package.json` at or above `cwd`, or `""`.
pub(super) fn read_package_json(cwd: &Path) -> String {
    cwd.ancestors()
        .map(|dir| dir.join("package.json"))
        .find(|path| path.is_file())
        .and_then(|path| fs::read_to_string(path).ok())
        .unwrap_or_default()
}

/// `npmScriptsGenerator` (`npm.ts:205-252`); a `fig` entry overrides a script's suggestion.
pub(super) fn post_process(id: &str, stdout: &str) -> Option<Vec<GeneratorSuggestion>> {
    if !has_post_process(id) {
        return None;
    }
    let pkg: Value = serde_json::from_str(stdout).unwrap_or_default();
    let Some(scripts) = pkg["scripts"].as_object() else {
        return Some(Vec::new());
    };
    Some(
        scripts
            .iter()
            .map(|(name, contents)| {
                let fig = &pkg["fig"][name.as_str()];
                let field = |key: &str| fig[key].as_str().map(str::to_string);
                GeneratorSuggestion {
                    name: field("name").unwrap_or_else(|| name.clone()),
                    display_name: field("displayName"),
                    description: field("description")
                        .or_else(|| contents.as_str().map(str::to_string)),
                    hidden: fig["hidden"] == true,
                    ..GeneratorSuggestion::default()
                }
            })
            .collect(),
    )
}

pub(super) fn custom(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<GeneratorSuggestion>> {
    match id {
        "npm:npmSearchGenerator" => Some(search(ctx)),
        // `npm.ts:123-158`. The nearest `package.json` stands in for `npm prefix` + `cat`.
        "npm:workspaceGenerator" => Some(parse_workspaces(&read_package_json(ctx.cwd))),
        // `npm.ts:160-203`
        "npm:dependenciesGenerator" => {
            if ctx.tokens.iter().any(|t| t == "-g" || t == "--global") {
                let out = ctx.execute("bash", &["-c", "ls -1 `npm root -g`"])?;
                Some(parse_global_dependencies(&out.stdout))
            } else {
                Some(parse_dependencies(&read_package_json(ctx.cwd), &ctx.tokens))
            }
        }
        _ => None,
    }
}

pub(super) fn parse_workspaces(package_json: &str) -> Vec<GeneratorSuggestion> {
    let pkg: Value = serde_json::from_str(package_json).unwrap_or_default();
    pkg["workspaces"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|ws| GeneratorSuggestion::described(ws, "Workspaces"))
        .collect()
}

/// Dependencies not already on the command line (`npm.ts:164-190`, `yarn.ts:146-174`).
pub(super) fn parse_dependencies(package_json: &str, tokens: &[String]) -> Vec<GeneratorSuggestion> {
    let pkg: Value = serde_json::from_str(package_json).unwrap_or_default();
    // Upstream `Object.assign`s the other groups into `dependencies` before labelling, so any
    // package with a version is labelled "dependency".
    let mut merged = serde_json::Map::new();
    for group in ["dependencies", "devDependencies", "optionalDependencies"] {
        if let Some(deps) = pkg[group].as_object() {
            merged.extend(deps.clone());
        }
    }
    merged
        .iter()
        .filter(|(name, _)| !tokens.contains(name))
        .map(|(name, version)| {
            let label = if version.as_str() != Some("") {
                "dependency"
            } else if pkg["optionalDependencies"][name.as_str()]
                .as_str()
                .is_some_and(|v| !v.is_empty())
            {
                "optionalDependency"
            } else {
                "devDependency"
            };
            GeneratorSuggestion::described(name, label)
        })
        .collect()
}

pub(super) fn parse_global_dependencies(stdout: &str) -> Vec<GeneratorSuggestion> {
    stdout
        .split('\n')
        .map(|name| GeneratorSuggestion::described(name, "Global dependency"))
        .collect()
}

/// `name@` asks for versions, anything else for packages (`npm.ts:22-100`).
fn search(ctx: &GeneratorContext<'_>) -> Vec<GeneratorSuggestion> {
    let term = ctx.tokens.last().map_or("", String::as_str);
    if term.is_empty() {
        return Vec::new();
    }
    let args = search_args(term);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    ctx.execute("curl", &args)
        .map(|out| parse_search(&out.stdout, term))
        .unwrap_or_default()
}

pub(super) fn search_args(term: &str) -> [String; 4] {
    let (accept, url) = match term.strip_suffix('@') {
        Some(name) => (
            "Accept: application/vnd.npm.install-v1+json",
            format!("https://registry.npmjs.org/{name}"),
        ),
        None => (
            "Accept: application/json",
            format!("https://api.npms.io/v2/search/suggestions?q={term}&size=20"),
        ),
    };
    ["-s".to_string(), "-H".to_string(), accept.to_string(), url]
}

pub(super) fn parse_search(stdout: &str, term: &str) -> Vec<GeneratorSuggestion> {
    let Ok(data) = serde_json::from_str::<Value>(stdout) else {
        return Vec::new();
    };
    // A scoped name starts with `@`, so only a second one means "versions".
    let wants_versions = term.matches('@').count() > usize::from(term.starts_with('@'));
    if wants_versions {
        let Some(versions) = data["versions"].as_object() else {
            return Vec::new();
        };
        let tags = data["dist-tags"].as_object().into_iter().flatten();
        tags.map(|(tag, version)| {
            GeneratorSuggestion::described(tag, version.as_str().unwrap_or_default())
        })
        .chain(versions.keys().rev().map(GeneratorSuggestion::simple))
        .collect()
    } else {
        data.as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let package = &item["package"];
                Some(GeneratorSuggestion {
                    name: package["name"].as_str()?.to_string(),
                    description: package["description"].as_str().map(str::to_string),
                    ..GeneratorSuggestion::default()
                })
            })
            .collect()
    }
}
