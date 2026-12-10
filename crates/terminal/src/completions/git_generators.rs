//! Git completion generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/git.ts`.
//!
//! All subprocess execution, timeout enforcement, and caching flow through
//! `generators.rs` via the `"git:*"` hook registry.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};

use super::CompletionKind;
use super::generators::{GeneratorContext, GeneratorSuggestion};

/// TTL for `git help -a` external commands (`git.ts:4074-4097`).
const EXTERNAL_CMD_CACHE_TTL: Duration = Duration::from_secs(60);

struct Cached<T> {
    fetched_at: Instant,
    value: T,
}

type PairCache = RwLock<HashMap<PathBuf, Cached<Vec<(String, String)>>>>;

fn external_cmd_cache() -> &'static PairCache {
    static CACHE: OnceLock<PairCache> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Strips a leading `warning:` or `error:` line (`git.ts:12-16`).
pub(super) fn filter_messages(out: &str) -> &str {
    if out.starts_with("warning:") || out.starts_with("error:") {
        out.split_once('\n').map_or("", |(_, rest)| rest)
    } else {
        out
    }
}

fn file_kind(path: &str) -> CompletionKind {
    if path.ends_with('/') {
        CompletionKind::Folder
    } else {
        CompletionKind::File
    }
}

fn item(name: String, description: Option<String>, kind: Option<CompletionKind>) -> GeneratorSuggestion {
    GeneratorSuggestion {
        name,
        display_name: None,
        description,
        kind,
        hidden: false,
    }
}

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(
        id,
        "git:gitGenerators.commits"
            | "git:gitGenerators.aliases"
            | "git:gitGenerators.revs"
            | "git:gitGenerators.stashes"
            | "git:gitGenerators.treeish"
            | "git:gitGenerators.remoteLocalBranches"
            | "git:gitGenerators.localBranches"
            | "git:gitGenerators.remotes"
            | "git:gitGenerators.tags"
            | "git:gitGenerators.files_for_staging"
            | "git:gitGenerators.getStagedFiles"
            | "git:gitGenerators.getUnstagedFiles"
            | "git:gitGenerators.getChangedTrackedFiles"
            | "git:gitGenerators.configKeys"
    )
}

pub(super) fn has_custom(id: &str) -> bool {
    id == "git:gitGenerators.localOrRemoteBranches"
}

/// Parses `git for-each-ref` or fallback `git branch` output (`git.ts:63-151`).
pub(super) fn post_process_branches(
    out: &str,
    insert_without_remotes: bool,
) -> Vec<(String, String)> {
    let output = filter_messages(out);
    if output.starts_with("fatal:") {
        return Vec::new();
    }

    let mut seen = HashSet::new();
    let mut result = Vec::new();

    for branch in output.split('\n') {
        let trimmed = branch.trim();
        if trimmed.is_empty() || trimmed.starts_with("HEAD") {
            continue;
        }

        let parts: Vec<&str> = branch.split('|').collect();
        let (name, description) = if parts.len() < 5 {
            let old_parts: Vec<&str> = trimmed.split_whitespace().collect();
            if old_parts.len() > 1 && old_parts[0] == "*" {
                if branch.contains("HEAD detached") {
                    continue;
                }
                (
                    branch.replace('*', "").trim().to_string(),
                    "Current branch".to_string(),
                )
            } else {
                let mut name = if old_parts.len() > 1 && old_parts[0] == "+" {
                    branch.replace('+', "").trim().to_string()
                } else {
                    trimmed.to_string()
                };
                let mut desc = "Branch".to_string();
                if insert_without_remotes && name.starts_with("remotes/") {
                    if let Some(slash) = name[8..].find('/') {
                        name = name[8 + slash + 1..].to_string();
                    }
                    desc = "Remote branch".to_string();
                }
                if let Some(space) = name.find(' ') {
                    name.truncate(space);
                }
                (name, desc)
            }
        } else {
            let mut name = parts[0].trim().to_string();
            let author = parts[1].trim();
            let hash = parts[2].trim();
            let subject = parts[3].trim();
            let time_ago = parts[4].trim();
            let desc = format!("{time_ago} \u{2022} {author} \u{2022} {hash} \u{2022} {subject}");

            if insert_without_remotes
                && name.starts_with("remotes/")
                && let Some(slash) = name[8..].find('/')
            {
                name = name[8 + slash + 1..].to_string();
            }
            (name, desc)
        };

        if !name.is_empty() && seen.insert(name.clone()) {
            result.push((name, description));
        }
    }

    result
}

/// Parses tracked file lines from `git status --short` (`git.ts:18-57`).
fn post_process_tracked_files(out: &str) -> Vec<GeneratorSuggestion> {
    let output = filter_messages(out);
    if output.is_empty() || output.starts_with("fatal:") {
        return Vec::new();
    }

    let mut items = Vec::new();
    for line in output.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split(' ');
        let _working = parts.next();
        let raw_file: String = parts.collect::<Vec<_>>().join(" ");
        let file = raw_file.trim().trim_matches('"');
        if file.is_empty() {
            continue;
        }
        items.push(item(
            file.to_string(),
            Some("Changed tracked files".to_string()),
            Some(file_kind(file)),
        ));
    }
    items
}

/// Parses `git status --short` for `gitGenerators.files_for_staging` (`git.ts:381-478`).
fn post_process_files_for_staging(out: &str, tokens: &[String]) -> Vec<GeneratorSuggestion> {
    let output = filter_messages(out);
    if output.is_empty() || output.starts_with("fatal:") {
        return Vec::new();
    }

    let mut items = Vec::new();
    let lines: Vec<&str> = output.split('\n').filter(|l| !l.trim().is_empty()).collect();

    // Directory wildcards when >= 2 consecutive files share a directory (`git.ts:409-432`).
    let paths: Vec<String> = lines
        .iter()
        .map(|file| {
            let prefix = match file.rfind('/') {
                Some(idx) => &file[..=idx],
                None => "",
            };
            let trimmed = prefix.trim();
            let mut parts = trimmed.split(' ');
            let _ = parts.next();
            parts.collect::<Vec<_>>().join(" ").trim().to_string()
        })
        .collect();

    let mut dir_arr: Vec<String> = Vec::new();
    if paths.len() >= 2 {
        let mut current_dir = &paths[0];
        let mut count = 1usize;
        for (i, path) in paths.iter().enumerate().skip(1) {
            if !current_dir.is_empty() && path.contains(current_dir.as_str()) && i + 1 != paths.len()
            {
                count += 1;
            } else {
                if count >= 2 && !current_dir.is_empty() {
                    dir_arr.push(current_dir.clone());
                }
                count = 1;
            }
            current_dir = path;
        }
    }

    for dir in dir_arr {
        items.push(item(
            format!("{dir}*"),
            Some("Wildcard".to_string()),
            Some(CompletionKind::Argument),
        ));
    }

    // Completed args exclude command name (index 0) and current token (last).
    let entered = tokens
        .get(1..tokens.len().saturating_sub(1))
        .unwrap_or(&[]);

    for line in lines {
        let trimmed = line.trim();
        let mut parts = trimmed.split(' ');
        let _working = parts.next();
        let raw_file: String = parts.collect::<Vec<_>>().join(" ");
        let file = raw_file.trim().trim_matches('"');
        if file.is_empty() {
            continue;
        }

        // Filter out files already present in the command buffer (`git.ts:435-445`).
        let already_entered = entered.iter().any(|ctx| {
            let ctx = ctx.as_str();
            ctx == file
                || (ctx.ends_with('*') && file.starts_with(&ctx[..ctx.len() - 1]))
                || (ctx.starts_with('*') && file.ends_with(&ctx[1..]))
        });
        if already_entered {
            continue;
        }

        items.push(item(
            file.to_string(),
            Some("Changed file".to_string()),
            Some(file_kind(file)),
        ));
    }
    items
}

/// `postProcess(out, tokens)` hooks for `git.ts`.
pub(super) fn post_process(
    id: &str,
    stdout: &str,
    ctx: &GeneratorContext<'_>,
) -> Option<Vec<GeneratorSuggestion>> {
    let items = match id {
        // `git.ts:164-187`
        "git:gitGenerators.commits" => {
            let output = filter_messages(stdout);
            if output.is_empty() || output.starts_with("fatal:") {
                Vec::new()
            } else {
                let lines: Vec<&str> = output.split('\n').collect();
                let hash_len = lines.first().and_then(|l| l.find(' ')).unwrap_or(7);
                let desc_start = hash_len + 1;
                lines
                    .into_iter()
                    .filter(|l| !l.is_empty())
                    .map(|line| {
                        let hash = &line[..hash_len.min(line.len())];
                        let desc = (line.len() > desc_start)
                            .then(|| line[desc_start..].to_string());
                        item(hash.to_string(), desc, Some(CompletionKind::Commit))
                    })
                    .collect()
            }
        }

        // `git.ts:190-214`
        "git:gitGenerators.aliases" => {
            let mut seen = HashSet::new();
            let mut result = Vec::new();
            for line in stdout.split('\n') {
                let Some(rest) = line.strip_prefix("alias.") else {
                    continue;
                };
                let (name, value) = match rest.split_once(' ') {
                    Some((n, v)) => (n, v),
                    None => (rest, ""),
                };
                if !name.is_empty() && seen.insert(name.to_string()) {
                    result.push(item(
                        name.to_string(),
                        Some(format!("Alias for '{value}'")),
                        None,
                    ));
                }
            }
            result
        }

        // `git.ts:216-233`
        "git:gitGenerators.revs" => {
            let output = filter_messages(stdout);
            if output.is_empty() || output.starts_with("fatal:") {
                Vec::new()
            } else {
                output
                    .split('\n')
                    .filter(|l| !l.is_empty())
                    .map(|line| {
                        let split = 7.min(line.len());
                        let hash = &line[..split];
                        let desc = (line.len() > split).then(|| line[split..].to_string());
                        item(hash.to_string(), desc, Some(CompletionKind::Commit))
                    })
                    .collect()
            }
        }

        // `git.ts:237-255`
        "git:gitGenerators.stashes" => {
            let output = filter_messages(stdout);
            if output.is_empty() || output.starts_with("fatal:") {
                Vec::new()
            } else {
                output
                    .split('\n')
                    .filter(|l| !l.is_empty())
                    .filter_map(|line| {
                        let name = line.split(':').skip(2).collect::<Vec<_>>().join(":");
                        (!name.is_empty()).then(|| item(name, None, Some(CompletionKind::Stash)))
                    })
                    .collect()
            }
        }

        // `git.ts:263-281`
        "git:gitGenerators.treeish" => {
            let output = filter_messages(stdout);
            if output.is_empty() || output.starts_with("fatal:") {
                Vec::new()
            } else {
                output
                    .split('\n')
                    .filter(|f| !f.is_empty())
                    .map(|file| {
                        item(
                            file.to_string(),
                            Some("Staged file".to_string()),
                            Some(file_kind(file)),
                        )
                    })
                    .collect()
            }
        }

        // `git.ts:284-299`
        "git:gitGenerators.remoteLocalBranches" | "git:gitGenerators.localBranches" => {
            post_process_branches(stdout, true)
                .into_iter()
                .map(|(name, desc)| item(name, Some(desc), Some(CompletionKind::Branch)))
                .collect()
        }

        // `git.ts:340-362`
        "git:gitGenerators.remotes" => {
            let mut seen = HashSet::new();
            let mut result = Vec::new();
            for line in stdout.split('\n') {
                let Some((remote, _)) = line.split_once('\t') else {
                    continue;
                };
                if !remote.is_empty() && seen.insert(remote.to_string()) {
                    result.push(item(
                        remote.to_string(),
                        Some("Remote".to_string()),
                        Some(CompletionKind::Remote),
                    ));
                }
            }
            result
        }

        // `git.ts:364-378`
        "git:gitGenerators.tags" => stdout
            .split('\n')
            .filter(|t| !t.is_empty())
            .map(|tag| item(tag.to_string(), None, Some(CompletionKind::Tag)))
            .collect(),

        // `git.ts:381-478`
        "git:gitGenerators.files_for_staging" => {
            post_process_files_for_staging(stdout, &ctx.tokens)
        }

        // `git.ts:480-495`
        "git:gitGenerators.getStagedFiles" => {
            let output = filter_messages(stdout);
            if output.is_empty() || output.starts_with("fatal:") {
                Vec::new()
            } else {
                let filtered: Vec<&str> = output
                    .split('\n')
                    .filter(|l| l.starts_with("M ") || l.contains("A "))
                    .collect();
                post_process_tracked_files(&filtered.join("\n"))
            }
        }

        // `git.ts:497-500`
        "git:gitGenerators.getUnstagedFiles" => stdout
            .split('\n')
            .filter(|f| !f.is_empty())
            .map(|file| item(file.to_string(), None, Some(file_kind(file))))
            .collect(),

        // `git.ts:502-524`
        "git:gitGenerators.getChangedTrackedFiles" => {
            let output = filter_messages(stdout);
            if output.is_empty() || output.starts_with("fatal:") {
                Vec::new()
            } else {
                let staged_only = ctx.tokens.iter().any(|t| t == "--staged" || t == "--cached");
                let filtered: Vec<&str> = output
                    .split('\n')
                    .filter(|l| {
                        if staged_only {
                            l.starts_with("M ") || l.contains("A ")
                        } else {
                            l.contains("M ") || l.contains("A ")
                        }
                    })
                    .collect();
                post_process_tracked_files(&filtered.join("\n"))
            }
        }

        // `git.ts:4967-4985`
        "git:gitGenerators.configKeys" => {
            let existing: HashSet<&str> = ctx
                .existing_suggestions
                .iter()
                .map(String::as_str)
                .collect();
            let mut result = Vec::new();
            for line in stdout.trim().split('\n') {
                let Some((key, _)) = line.split_once(' ') else {
                    continue;
                };
                if key.is_empty() {
                    continue;
                }
                if key.starts_with("alias.")
                    || key.starts_with("branch.")
                    || key.starts_with("remote.")
                    || !existing.contains(key)
                {
                    result.push(item(key.to_string(), None, None));
                }
            }
            result
        }

        _ => return None,
    };
    Some(items)
}

/// `custom(tokens, executeCommand)` hooks for `git.ts`.
pub(super) fn custom(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<GeneratorSuggestion>> {
    match id {
        // `git.ts:303-338`
        "git:gitGenerators.localOrRemoteBranches" => {
            let args: &[&str] = if ctx.tokens.iter().any(|t| t == "-r") {
                &[
                    "--no-optional-locks",
                    "branch",
                    "-r",
                    "--no-color",
                    "--sort=-committerdate",
                ]
            } else {
                &[
                    "--no-optional-locks",
                    "branch",
                    "--no-color",
                    "--sort=-committerdate",
                ]
            };
            let items = ctx
                .execute("git", args)
                .map(|out| {
                    post_process_branches(&out.stdout, true)
                        .into_iter()
                        .map(|(name, desc)| item(name, Some(desc), Some(CompletionKind::Branch)))
                        .collect()
                })
                .unwrap_or_default();
            Some(items)
        }
        _ => None,
    }
}

/// External `git-*` subcommands from `git help -a` (`git.ts:4010-4097`).
pub(super) fn generate_spec(ctx: &GeneratorContext<'_>) -> Vec<GeneratorSuggestion> {
    let key = ctx.cwd.to_path_buf();
    let entries = if let Ok(guard) = external_cmd_cache().read()
        && let Some(entry) = guard.get(&key)
        && entry.fetched_at.elapsed() < EXTERNAL_CMD_CACHE_TTL
    {
        entry.value.clone()
    } else {
        let mut fetched = Vec::new();
        if let Some(out) = ctx.execute("git", &["help", "-a"]) {
            let lines: Vec<&str> = out.stdout.trim().split('\n').collect();
            if let Some(start) = lines
                .iter()
                .position(|l| l.to_ascii_lowercase().contains("external commands"))
            {
                for line in lines.iter().skip(start + 1) {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        break;
                    }
                    if let Some(cmd_name) = trimmed.split_whitespace().next() {
                        let desc = match cmd_name {
                            "open" => "Open in your browser".to_string(),
                            "recent" => "Show recent local branches".to_string(),
                            "flow" => {
                                "Extensions to follow Vincent Driessen's branching model".to_string()
                            }
                            other => format!("Run git-{other}"),
                        };
                        fetched.push((cmd_name.to_string(), desc));
                    }
                }
            }
        }
        if let Ok(mut guard) = external_cmd_cache().write() {
            guard.insert(
                key,
                Cached {
                    fetched_at: Instant::now(),
                    value: fetched.clone(),
                },
            );
        }
        fetched
    };

    entries
        .into_iter()
        .map(|(name, desc)| item(name, Some(desc), Some(CompletionKind::Method)))
        .collect()
}

/// Resolves a git alias for `parserDirectives.alias` (`git.ts:4101-4112`).
pub(super) fn resolve_alias(token: &str, ctx: &GeneratorContext<'_>) -> Option<String> {
    let key = format!("alias.{token}");
    let out = ctx.execute("git", &["--no-optional-locks", "config", "--get", &key])?;
    if out.status != 0 {
        return None;
    }
    let val = out.stdout.trim();
    if val.is_empty() {
        return None;
    }
    Some(val.to_string())
}
