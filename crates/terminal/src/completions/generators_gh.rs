//! `gh` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/gh.ts`.

use serde_json::Value;

use super::CompletionKind;
use super::generators::{GeneratorContext, GeneratorSuggestion};
use super::git_generators::filter_messages;

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(
        id,
        "gh:remoteBranches" | "gh:listRepositories" | "gh:listPR" | "gh:listAlias"
    )
}

pub(super) fn has_custom(id: &str) -> bool {
    id == "gh:listCustomRepositories"
}

pub(super) fn post_process(id: &str, stdout: &str) -> Option<Vec<GeneratorSuggestion>> {
    Some(match id {
        // `gh.ts:18-57`
        "gh:remoteBranches" => remote_branches(stdout),
        // `gh.ts:139-175`: one JSON object per line.
        "gh:listRepositories" => parse_repositories(&format!(
            "[{}]",
            stdout.lines().collect::<Vec<_>>().join(",")
        )),
        // `gh.ts:176-196`
        "gh:listPR" => serde_json::from_str::<Vec<Value>>(stdout)
            .unwrap_or_default()
            .iter()
            .filter_map(|pr| {
                let number = pr["number"].as_u64()?;
                let head = pr["headRefName"].as_str().unwrap_or_default();
                Some(GeneratorSuggestion {
                    name: number.to_string(),
                    display_name: pr["title"].as_str().map(str::to_string),
                    description: Some(format!("#{number} | {head}")),
                    kind: Some(if pr["state"] == "OPEN" {
                        CompletionKind::PullRequest
                    } else {
                        CompletionKind::PullRequestDone
                    }),
                    ..GeneratorSuggestion::default()
                })
            })
            .collect(),
        // `gh.ts:197-212`. A line without `:` throws upstream, which drops every line.
        "gh:listAlias" => stdout
            .split('\n')
            .map(|line| {
                let mut parts = line.split(':');
                let (name, content) = (parts.next()?.trim(), parts.next()?.trim());
                Some(GeneratorSuggestion::described(
                    name,
                    format!("Alias for '{content}'"),
                ))
            })
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default(),
        _ => return None,
    })
}

fn remote_branches(stdout: &str) -> Vec<GeneratorSuggestion> {
    let output = filter_messages(stdout);
    // An empty line throws upstream (`match` returns null), which drops every branch.
    if output.starts_with("fatal:") || output.split('\n').any(|l| l.trim().is_empty()) {
        return Vec::new();
    }
    output
        .split('\n')
        .filter_map(|line| {
            let mut name = strip_remote(line.trim());
            let mut parts = line.split_whitespace();
            let marker = parts.next();
            if parts.next().is_some() {
                if marker == Some("*") {
                    if line.contains("HEAD detached") {
                        return None;
                    }
                    return Some(GeneratorSuggestion::described(
                        line.replacen('*', "", 1).trim(),
                        "Current branch",
                    ));
                } else if marker == Some("+") {
                    name = line.replacen('+', "", 1).trim().to_string();
                }
            }
            Some(GeneratorSuggestion {
                kind: Some(CompletionKind::Branch),
                ..GeneratorSuggestion::described(name, "Branch")
            })
        })
        .collect()
}

/// `replace(/\w+\//, "")`: drops the first `remote/` segment.
fn strip_remote(name: &str) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    for (slash, _) in name.match_indices('/') {
        let start = name[..slash].trim_end_matches(word).len();
        if start < slash {
            return format!("{}{}", &name[..start], &name[slash + 1..]);
        }
    }
    name.to_string()
}

/// `listCustomRepositories` (`gh.ts:75-137`): repositories of the `owner/` being typed.
pub(super) fn custom(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<GeneratorSuggestion>> {
    if !has_custom(id) {
        return None;
    }
    let owner = ctx
        .tokens
        .last()
        .and_then(|t| t.split('/').next())
        .unwrap_or("");
    if owner.is_empty() {
        return Some(Vec::new());
    }
    let out = ctx.execute(
        "gh",
        &["repo", "list", owner, "--limit", "9999", "--json", "nameWithOwner,description,isPrivate"],
    )?;
    if out.status != 0 {
        return Some(Vec::new());
    }
    Some(parse_repositories(&out.stdout))
}

/// `listRepoMapFunction` (`gh.ts:65-71`).
pub(super) fn parse_repositories(json: &str) -> Vec<GeneratorSuggestion> {
    serde_json::from_str::<Vec<Value>>(json)
        .unwrap_or_default()
        .iter()
        .filter_map(|repo| {
            Some(GeneratorSuggestion {
                name: repo["nameWithOwner"].as_str()?.to_string(),
                description: repo["description"].as_str().map(str::to_string),
                ..GeneratorSuggestion::default()
            })
        })
        .collect()
}

/// `parserDirectives.alias` (`gh.ts:282-299`).
pub(super) fn resolve_alias(token: &str, ctx: &GeneratorContext<'_>) -> Option<String> {
    parse_alias(&ctx.execute("gh", &["alias", "list"])?.stdout, token)
}

pub(super) fn parse_alias(stdout: &str, token: &str) -> Option<String> {
    let prefix = format!("{token}:\t");
    stdout
        .split('\n')
        .find_map(|line| line.strip_prefix(&prefix))
        .map(|value| value.trim().to_string())
}
