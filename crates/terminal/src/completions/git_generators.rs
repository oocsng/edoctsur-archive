//! Git completion generators ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/git.ts`.
//!
//! Executes `git` subprocesses with Code-OSS's timeout (`execute.ts:23`) and
//! caching (`cache.ts`, `git.ts:192-194`). Intended to run off the UI thread
//! (called from `complete()` inside `background_spawn`).

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{OnceLock, RwLock, mpsc};
use std::time::{Duration, Instant};

use super::spec_engine::{SpecNode, SuggestionItem};
use super::tokens::ParsedLine;
use super::{Completion, CompletionKind};

/// Matches `extensions/terminal-suggest/src/fig/execute.ts:23`.
const GIT_TIMEOUT: Duration = if cfg!(windows) {
    Duration::from_secs(20)
} else {
    Duration::from_secs(5)
};

/// TTL for `gitGenerators.aliases` (`git.ts:192-194`, stale-while-revalidate).
const ALIAS_CACHE_TTL: Duration = Duration::from_secs(5);
/// TTL for `git help -a` external commands (`git.ts:4074-4097`).
const EXTERNAL_CMD_CACHE_TTL: Duration = Duration::from_secs(60);

/// Common `git for-each-ref` arguments (`git.ts:154-160`).
const GIT_BRANCH_FOR_EACH_REF_ARGS: &[&str] = &[
    "--no-optional-locks",
    "for-each-ref",
    "--sort=-committerdate",
    "--format=%(refname:short)|%(authorname)|%(objectname:short)|%(subject)|%(committerdate:relative)",
];

struct Cached<T> {
    fetched_at: Instant,
    value: T,
}

type PairCache = RwLock<HashMap<PathBuf, Cached<Vec<(String, String)>>>>;

fn alias_cache() -> &'static PairCache {
    static CACHE: OnceLock<PairCache> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn external_cmd_cache() -> &'static PairCache {
    static CACHE: OnceLock<PairCache> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Cleans subprocess stdout matching `extensions/terminal-suggest/src/fig/execute.ts:10-15`.
fn clean_output(output: &str) -> String {
    let normalized = output.replace("\r\n", "\n").replace("\x1b[?25h", "");
    normalized.trim_matches('\n').to_string()
}

/// Strips a leading `warning:` or `error:` line (`git.ts:12-16`).
fn filter_messages(out: &str) -> &str {
    if out.starts_with("warning:") || out.starts_with("error:") {
        out.split_once('\n').map_or("", |(_, rest)| rest)
    } else {
        out
    }
}

/// Spawns `git <args>` in `cwd` with `GIT_TIMEOUT`, preventing console flashes on Windows.
fn run_git(cwd: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;

    let (tx, rx) = mpsc::sync_channel::<String>(1);
    std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = stdout.read_to_string(&mut buf);
        let _ = tx.send(buf);
    });

    match rx.recv_timeout(GIT_TIMEOUT) {
        Ok(raw) => {
            let _ = child.wait();
            Some(clean_output(&raw))
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

fn push_item(
    out: &mut Vec<Completion>,
    label: String,
    description: Option<String>,
    kind: CompletionKind,
    parsed: &ParsedLine<'_>,
) {
    out.push(Completion {
        label,
        detail: description.clone(),
        documentation: description,
        kind,
        replacement_start: parsed.replacement_start,
        replacement_len: parsed.replacement_len,
    });
}

fn file_kind(path: &str) -> CompletionKind {
    if path.ends_with('/') {
        CompletionKind::Folder
    } else {
        CompletionKind::File
    }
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
fn post_process_tracked_files(out: &str, parsed: &ParsedLine<'_>, items: &mut Vec<Completion>) {
    let output = filter_messages(out);
    if output.is_empty() || output.starts_with("fatal:") {
        return;
    }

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
        push_item(
            items,
            file.to_string(),
            Some("Changed tracked files".to_string()),
            file_kind(file),
            parsed,
        );
    }
}

/// Parses `git status --short` for `gitGenerators.files_for_staging` (`git.ts:381-478`).
fn post_process_files_for_staging(
    out: &str,
    tokens: &[&str],
    parsed: &ParsedLine<'_>,
    items: &mut Vec<Completion>,
) {
    let output = filter_messages(out);
    if output.is_empty() || output.starts_with("fatal:") {
        return;
    }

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
        push_item(
            items,
            format!("{dir}*"),
            Some("Wildcard".to_string()),
            CompletionKind::Argument,
            parsed,
        );
    }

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
        let already_entered = tokens.iter().any(|&ctx| {
            ctx == file
                || (ctx.ends_with('*') && file.starts_with(&ctx[..ctx.len() - 1]))
                || (ctx.starts_with('*') && file.ends_with(&ctx[1..]))
        });
        if already_entered {
            continue;
        }

        push_item(
            items,
            file.to_string(),
            Some("Changed file".to_string()),
            file_kind(file),
            parsed,
        );
    }
}

/// Runs `gitGenerators.aliases` with stale-while-revalidate caching (`git.ts:190-214`).
fn read_git_aliases(cwd: &Path) -> Vec<(String, String)> {
    let key = cwd.to_path_buf();
    if let Ok(guard) = alias_cache().read()
        && let Some(entry) = guard.get(&key)
        && entry.fetched_at.elapsed() < ALIAS_CACHE_TTL
    {
        return entry.value.clone();
    }

    let mut result = Vec::new();
    if let Some(out) = run_git(cwd, &["--no-optional-locks", "config", "--get-regexp", "^alias."])
    {
        let mut seen = HashSet::new();
        for line in out.split('\n') {
            let Some(rest) = line.strip_prefix("alias.") else {
                continue;
            };
            let (name, value) = match rest.split_once(' ') {
                Some((n, v)) => (n, v),
                None => (rest, ""),
            };
            if !name.is_empty() && seen.insert(name.to_string()) {
                result.push((name.to_string(), format!("Alias for '{value}'")));
            }
        }
    }

    if let Ok(mut guard) = alias_cache().write() {
        guard.insert(
            key,
            Cached {
                fetched_at: Instant::now(),
                value: result.clone(),
            },
        );
    }
    result
}

/// External `git-*` subcommands from `git help -a` (`git.ts:4010-4097`).
pub(super) fn generate_git_subcommands(
    cwd: &Path,
    parsed: &ParsedLine<'_>,
    existing_subcommands: &[SpecNode],
    out: &mut Vec<Completion>,
) {
    let key = cwd.to_path_buf();
    let entries = if let Ok(guard) = external_cmd_cache().read()
        && let Some(entry) = guard.get(&key)
        && entry.fetched_at.elapsed() < EXTERNAL_CMD_CACHE_TTL
    {
        entry.value.clone()
    } else {
        let mut fetched = Vec::new();
        if let Some(stdout) = run_git(cwd, &["help", "-a"]) {
            let lines: Vec<&str> = stdout.trim().split('\n').collect();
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

    for (name, desc) in entries {
        if existing_subcommands
            .iter()
            .any(|sc| sc.name.iter().any(|n| n == &name))
        {
            continue;
        }
        push_item(out, name, Some(desc), CompletionKind::Method, parsed);
    }
}

/// Evaluates a `gitGenerators.*` generator by name. Returns `true` if handled.
pub(super) fn run_git_generator(
    gen_name: &str,
    kind: CompletionKind,
    parsed: &ParsedLine<'_>,
    cwd: &Path,
    existing_suggestions: &[SuggestionItem],
    out: &mut Vec<Completion>,
) -> bool {
    match gen_name {
        // `git.ts:164-187`
        "gitGenerators.commits" => {
            if let Some(out_str) =
                run_git(cwd, &["--no-optional-locks", "log", "--oneline", "-n", "1000"])
            {
                let output = filter_messages(&out_str);
                if !output.is_empty() && !output.starts_with("fatal:") {
                    let lines: Vec<&str> = output.split('\n').collect();
                    let hash_len = lines
                        .first()
                        .and_then(|l| l.find(' '))
                        .unwrap_or(7);
                    let desc_start = hash_len + 1;
                    for line in lines {
                        if line.is_empty() {
                            continue;
                        }
                        let hash = &line[..hash_len.min(line.len())];
                        let desc = (line.len() > desc_start)
                            .then(|| line[desc_start..].to_string());
                        push_item(out, hash.to_string(), desc, CompletionKind::Commit, parsed);
                    }
                }
            }
            true
        }
        // `git.ts:190-214`
        "gitGenerators.aliases" => {
            for (name, desc) in read_git_aliases(cwd) {
                push_item(out, name, Some(desc), kind, parsed);
            }
            true
        }
        // `git.ts:216-233`
        "gitGenerators.revs" => {
            if let Some(out_str) = run_git(cwd, &["rev-list", "--all", "--oneline"]) {
                let output = filter_messages(&out_str);
                if !output.is_empty() && !output.starts_with("fatal:") {
                    for line in output.split('\n') {
                        if line.is_empty() {
                            continue;
                        }
                        let split = 7.min(line.len());
                        let hash = &line[..split];
                        let desc = (line.len() > split).then(|| line[split..].to_string());
                        push_item(out, hash.to_string(), desc, CompletionKind::Commit, parsed);
                    }
                }
            }
            true
        }
        // `git.ts:237-255`
        "gitGenerators.stashes" => {
            if let Some(out_str) = run_git(cwd, &["--no-optional-locks", "stash", "list"]) {
                let output = filter_messages(&out_str);
                if !output.is_empty() && !output.starts_with("fatal:") {
                    for line in output.split('\n') {
                        if line.is_empty() {
                            continue;
                        }
                        let name = line.split(':').skip(2).collect::<Vec<_>>().join(":");
                        if !name.is_empty() {
                            push_item(out, name, None, CompletionKind::Stash, parsed);
                        }
                    }
                }
            }
            true
        }
        // `git.ts:263-281`
        "gitGenerators.treeish" => {
            if let Some(out_str) =
                run_git(cwd, &["--no-optional-locks", "diff", "--cached", "--name-only"])
            {
                let output = filter_messages(&out_str);
                if !output.is_empty() && !output.starts_with("fatal:") {
                    for file in output.split('\n') {
                        if file.is_empty() {
                            continue;
                        }
                        push_item(
                            out,
                            file.to_string(),
                            Some("Staged file".to_string()),
                            file_kind(file),
                            parsed,
                        );
                    }
                }
            }
            true
        }
        // `git.ts:284-291`
        "gitGenerators.remoteLocalBranches" => {
            let mut args = GIT_BRANCH_FOR_EACH_REF_ARGS.to_vec();
            args.push("refs/heads/");
            args.push("refs/remotes/");
            if let Some(out_str) = run_git(cwd, &args) {
                for (name, desc) in post_process_branches(&out_str, true) {
                    push_item(out, name, Some(desc), CompletionKind::Branch, parsed);
                }
            }
            true
        }
        // `git.ts:293-299`
        "gitGenerators.localBranches" => {
            let mut args = GIT_BRANCH_FOR_EACH_REF_ARGS.to_vec();
            args.push("refs/heads/");
            if let Some(out_str) = run_git(cwd, &args) {
                for (name, desc) in post_process_branches(&out_str, true) {
                    push_item(out, name, Some(desc), CompletionKind::Branch, parsed);
                }
            }
            true
        }
        // `git.ts:303-338`
        "gitGenerators.localOrRemoteBranches" => {
            let args: &[&str] = if parsed.args.contains(&"-r") {
                &["--no-optional-locks", "branch", "-r", "--no-color", "--sort=-committerdate"]
            } else {
                &["--no-optional-locks", "branch", "--no-color", "--sort=-committerdate"]
            };
            if let Some(out_str) = run_git(cwd, args) {
                for (name, desc) in post_process_branches(&out_str, true) {
                    push_item(out, name, Some(desc), CompletionKind::Branch, parsed);
                }
            }
            true
        }
        // `git.ts:340-362`
        "gitGenerators.remotes" => {
            if let Some(out_str) = run_git(cwd, &["--no-optional-locks", "remote", "-v"]) {
                let mut seen = HashSet::new();
                for line in out_str.split('\n') {
                    let Some((remote, _)) = line.split_once('\t') else {
                        continue;
                    };
                    if !remote.is_empty() && seen.insert(remote.to_string()) {
                        push_item(
                            out,
                            remote.to_string(),
                            Some("Remote".to_string()),
                            CompletionKind::Remote,
                            parsed,
                        );
                    }
                }
            }
            true
        }
        // `git.ts:364-378`
        "gitGenerators.tags" => {
            if let Some(out_str) = run_git(
                cwd,
                &["--no-optional-locks", "tag", "--list", "--sort=-committerdate"],
            ) {
                for tag in out_str.split('\n') {
                    if !tag.is_empty() {
                        push_item(out, tag.to_string(), None, CompletionKind::Tag, parsed);
                    }
                }
            }
            true
        }
        // `git.ts:381-478`
        "gitGenerators.files_for_staging" => {
            if let Some(out_str) = run_git(cwd, &["--no-optional-locks", "status", "--short"]) {
                post_process_files_for_staging(&out_str, &parsed.args, parsed, out);
            }
            true
        }
        // `git.ts:480-495`
        "gitGenerators.getStagedFiles" => {
            if let Some(out_str) = run_git(cwd, &["--no-optional-locks", "status", "--short"]) {
                let output = filter_messages(&out_str);
                if !output.is_empty() && !output.starts_with("fatal:") {
                    let filtered: Vec<&str> = output
                        .split('\n')
                        .filter(|l| l.starts_with("M ") || l.contains("A "))
                        .collect();
                    post_process_tracked_files(&filtered.join("\n"), parsed, out);
                }
            }
            true
        }
        // `git.ts:497-500`
        "gitGenerators.getUnstagedFiles" => {
            if let Some(out_str) = run_git(cwd, &["--no-optional-locks", "diff", "--name-only"]) {
                for file in out_str.split('\n') {
                    if !file.is_empty() {
                        push_item(out, file.to_string(), None, file_kind(file), parsed);
                    }
                }
            }
            true
        }
        // `git.ts:502-524`
        "gitGenerators.getChangedTrackedFiles" => {
            if let Some(out_str) = run_git(cwd, &["--no-optional-locks", "status", "--short"]) {
                let output = filter_messages(&out_str);
                if !output.is_empty() && !output.starts_with("fatal:") {
                    let staged_only =
                        parsed.args.contains(&"--staged") || parsed.args.contains(&"--cached");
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
                    post_process_tracked_files(&filtered.join("\n"), parsed, out);
                }
            }
            true
        }
        // `git.ts:4967-4985`
        "gitGenerators.configKeys" => {
            if let Some(out_str) = run_git(cwd, &["config", "--get-regexp", ".*"]) {
                let existing: HashSet<&str> = existing_suggestions
                    .iter()
                    .flat_map(|s| s.name.iter().map(String::as_str))
                    .collect();
                for line in out_str.trim().split('\n') {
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
                        push_item(out, key.to_string(), None, kind, parsed);
                    }
                }
            }
            true
        }
        _ => false,
    }
}
