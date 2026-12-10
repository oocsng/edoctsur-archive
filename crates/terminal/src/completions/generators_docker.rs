//! Docker spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/docker.ts`.

use serde_json::Value;

use super::generators::{GeneratorContext, GeneratorSuggestion};

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(
        id,
        "docker:runningDockerContainers"
            | "docker:allDockerContainers"
            | "docker:pausedDockerContainers"
            | "docker:allLocalImages"
            | "docker:allLocalImagesWithRepository"
            | "docker:dockerHubSearch"
            | "docker:allDockerContexts"
            | "docker:listDockerNetworks"
            | "docker:listDockerSwarmNodes"
            | "docker:listDockerPlugins"
            | "docker:listDockerSecrets"
            | "docker:listDockerServices"
            | "docker:listDockerServicesReplicas"
            | "docker:listDockerStacks"
            | "docker:listDockerVolumes"
            | "docker:build:--target"
            | "docker:builder:build:--target"
            | "docker:image:build:--target"
            | "docker:run"
            | "docker:container:run"
            | "docker:inspect#0"
            | "docker:inspect#1"
            | "docker:inspect#2"
    )
}

#[cfg(test)]
pub(super) fn has_script(id: &str) -> bool {
    matches!(
        id,
        "docker:dockerHubSearch"
            | "docker:build:--target"
            | "docker:builder:build:--target"
            | "docker:image:build:--target"
    )
}

/// Dynamic `script(context)` hooks for `docker.ts`.
pub(super) fn resolve_script(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<String>> {
    match id {
        // `docker.ts:74-78`
        "docker:dockerHubSearch" => {
            let search_term = ctx.tokens.last().map(String::as_str).unwrap_or("");
            if search_term.is_empty() {
                return None;
            }
            Some(vec![
                "docker".to_string(),
                "search".to_string(),
                search_term.to_string(),
                "--format".to_string(),
                "{{ json . }}".to_string(),
            ])
        }
        // `docker.ts:347-360`
        "docker:build:--target"
        | "docker:builder:build:--target"
        | "docker:image:build:--target" => {
            let dockerfile = find_flag_value(&ctx.tokens, "-f")
                .or_else(|| find_flag_value(&ctx.tokens, "--file"))
                .unwrap_or("Dockerfile");
            Some(vec![
                "grep".to_string(),
                "-iE".to_string(),
                "FROM.*AS".to_string(),
                dockerfile.to_string(),
            ])
        }
        _ => None,
    }
}

/// `postProcess(out)` hooks for `docker.ts`.
pub(super) fn post_process(
    id: &str,
    stdout: &str,
    _ctx: &GeneratorContext<'_>,
) -> Option<Vec<GeneratorSuggestion>> {
    let items = match id {
        // `docker.ts:1-14, 28-46`
        "docker:runningDockerContainers"
        | "docker:allDockerContainers"
        | "docker:pausedDockerContainers" => parse_jsonl(stdout)
            .filter_map(|v| {
                let names = json_str(&v, "Names")?;
                let image = json_str(&v, "Image").unwrap_or("");
                Some(GeneratorSuggestion {
                    name: names.to_string(),
                    display_name: Some(format!("{names} ({image})")),
                    ..GeneratorSuggestion::default()
                })
            })
            .collect(),

        // `docker.ts:47-59`
        "docker:allLocalImages" => parse_jsonl(stdout)
            .filter_map(|v| {
                let id_val = json_str(&v, "ID")?;
                let repo = json_str(&v, "Repository").unwrap_or("");
                Some(GeneratorSuggestion {
                    name: id_val.to_string(),
                    display_name: Some(format!("{repo} - {id_val}")),
                    ..GeneratorSuggestion::default()
                })
            })
            .collect(),

        // `docker.ts:60-72`
        "docker:allLocalImagesWithRepository" => parse_jsonl(stdout)
            .filter_map(|v| {
                let repo = json_str(&v, "Repository")?;
                let id_val = json_str(&v, "ID").unwrap_or("");
                Some(GeneratorSuggestion {
                    name: repo.to_string(),
                    display_name: Some(format!("{repo} - {id_val}")),
                    ..GeneratorSuggestion::default()
                })
            })
            .collect(),

        // `docker.ts:79-87`
        "docker:dockerHubSearch" => parse_jsonl(stdout)
            .filter_map(|v| Some(GeneratorSuggestion::simple(json_str(&v, "Name")?)))
            .collect(),

        // `docker.ts:92-104`
        "docker:allDockerContexts" => parse_jsonl(stdout)
            .filter_map(|v| {
                let name = json_str(&v, "Name")?;
                let desc = json_str(&v, "Description").map(str::to_string);
                Some(GeneratorSuggestion {
                    name: name.to_string(),
                    description: desc,
                    ..GeneratorSuggestion::default()
                })
            })
            .collect(),

        // `docker.ts:16-25, 105-108, 123-130` (`sharedPostProcess`)
        "docker:listDockerNetworks"
        | "docker:listDockerPlugins"
        | "docker:listDockerSecrets" => parse_jsonl(stdout)
            .filter_map(|v| {
                let name = json_str(&v, "Name")?;
                let id_val = json_str(&v, "ID").map(str::to_string);
                Some(GeneratorSuggestion {
                    name: name.to_string(),
                    description: id_val,
                    ..GeneratorSuggestion::default()
                })
            })
            .collect(),

        // `docker.ts:109-122`
        "docker:listDockerSwarmNodes" => parse_jsonl(stdout)
            .filter_map(|v| {
                let id_val = json_str(&v, "ID")?;
                let host = json_str(&v, "Hostname").unwrap_or("");
                let status = json_str(&v, "Status").map(str::to_string);
                Some(GeneratorSuggestion {
                    name: id_val.to_string(),
                    display_name: Some(format!("{id_val} - {host}")),
                    description: status,
                    ..GeneratorSuggestion::default()
                })
            })
            .collect(),

        // `docker.ts:131-143`
        "docker:listDockerServices" => parse_jsonl(stdout)
            .filter_map(|v| {
                let name = json_str(&v, "Name")?;
                let image = json_str(&v, "Image").map(str::to_string);
                Some(GeneratorSuggestion {
                    name: name.to_string(),
                    description: image,
                    ..GeneratorSuggestion::default()
                })
            })
            .collect(),

        // `docker.ts:144-156`
        "docker:listDockerServicesReplicas" => parse_jsonl(stdout)
            .filter_map(|v| {
                let name = json_str(&v, "Name")?;
                let image = json_str(&v, "Image").map(str::to_string);
                Some(GeneratorSuggestion {
                    name: format!("{name}="),
                    description: image,
                    ..GeneratorSuggestion::default()
                })
            })
            .collect(),

        // `docker.ts:157-180`
        "docker:listDockerStacks" | "docker:listDockerVolumes" => parse_jsonl(stdout)
            .filter_map(|v| Some(GeneratorSuggestion::simple(json_str(&v, "Name")?)))
            .collect(),

        // `docker.ts:361-378` (`/(?:[aA][sS]\s+)([\w:.-]+)/`)
        "docker:build:--target"
        | "docker:builder:build:--target"
        | "docker:image:build:--target" => stdout
            .lines()
            .filter_map(extract_dockerfile_stage_alias)
            .map(GeneratorSuggestion::simple)
            .collect(),

        // `docker.ts:1994-2003`
        "docker:run" | "docker:container:run" => stdout
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|line| {
                let mut parts = line.split(' ');
                let repo = parts.next()?;
                let size = parts.next().unwrap_or("");
                let tag = parts.next().unwrap_or("");
                let id_val = parts.next().unwrap_or("");
                Some(GeneratorSuggestion {
                    name: repo.to_string(),
                    description: Some(format!("{id_val}@{tag} - {size}")),
                    ..GeneratorSuggestion::default()
                })
            })
            .collect(),

        // `docker.ts:2614-2620`
        "docker:inspect#0" => parse_jsonl(stdout)
            .filter_map(|v| {
                let id_val = json_str(&v, "ID")?;
                let image = json_str(&v, "Image").unwrap_or("");
                Some(GeneratorSuggestion {
                    name: id_val.to_string(),
                    display_name: Some(format!("[con] {id_val} ({image})")),
                    ..GeneratorSuggestion::default()
                })
            })
            .collect(),

        // `docker.ts:2624-2642`
        "docker:inspect#1" => parse_jsonl(stdout)
            .filter_map(|v| {
                let id_val = json_str(&v, "ID")?;
                let repo = json_str(&v, "Repository").unwrap_or("<none>");
                let tag = json_str(&v, "Tag").unwrap_or("<none>");
                let display = if repo == "<none>" {
                    id_val.to_string()
                } else if tag != "<none>" {
                    format!("{repo}:{tag}")
                } else {
                    repo.to_string()
                };
                Some(GeneratorSuggestion {
                    name: id_val.to_string(),
                    display_name: Some(format!("[img] {display}")),
                    ..GeneratorSuggestion::default()
                })
            })
            .collect(),

        // `docker.ts:2646-2652`
        "docker:inspect#2" => parse_jsonl(stdout)
            .filter_map(|v| {
                let name = json_str(&v, "Name")?;
                Some(GeneratorSuggestion {
                    name: name.to_string(),
                    display_name: Some(format!("[vol] {name}")),
                    ..GeneratorSuggestion::default()
                })
            })
            .collect(),

        _ => return None,
    };
    Some(items)
}

fn parse_jsonl(stdout: &str) -> impl Iterator<Item = Value> + '_ {
    stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
}

fn json_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)?.as_str()
}

fn find_flag_value<'a>(tokens: &'a [String], flag: &str) -> Option<&'a str> {
    let idx = tokens.iter().position(|t| t == flag)?;
    tokens.get(idx + 1).map(String::as_str).filter(|s| !s.is_empty())
}

/// Extracts the stage alias after `AS ` in a Dockerfile `FROM ... AS <alias>` line
/// (`docker.ts:366`: `/(?:[aA][sS]\s+)([\w:.-]+)/`).
fn extract_dockerfile_stage_alias(line: &str) -> Option<String> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        let is_as = bytes[i].eq_ignore_ascii_case(&b'a') && bytes[i + 1].eq_ignore_ascii_case(&b's');
        let after_ws = bytes[i + 2].is_ascii_whitespace();
        let before_ok = i == 0 || bytes[i - 1].is_ascii_whitespace();
        if is_as && after_ws && before_ok {
            let rest = line[i + 2..].trim_start();
            let alias: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.' | '-'))
                .collect();
            if !alias.is_empty() {
                return Some(alias);
            }
        }
        i += 1;
    }
    None
}
