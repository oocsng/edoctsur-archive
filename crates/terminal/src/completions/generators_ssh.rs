//! `ssh` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/ssh.ts`.
//! Also used by `scp` and `rsync`, which import these generators.

use std::collections::HashSet;

use super::generators::{GeneratorContext, GeneratorSuggestion};

/// Upstream recurses without a limit; this stops an `Include` cycle.
const MAX_INCLUDE_DEPTH: usize = 8;

pub(super) fn has_custom(id: &str) -> bool {
    matches!(
        id,
        "ssh:knownHosts"
            | "ssh:configHosts"
            | "scp:knownHosts"
            | "scp:configHosts"
            | "rsync:knownHosts"
            | "rsync:configHosts"
    )
}

pub(super) fn custom(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<GeneratorSuggestion>> {
    if !has_custom(id) {
        return None;
    }
    // Git Bash sets `HOME`; a GUI process on Windows only has `USERPROFILE`.
    let env = ctx.env_vars();
    let var = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let home = var("HOME").or_else(|| var("USERPROFILE")).unwrap_or("");
    let cat = |path: &str| ctx.execute("cat", &[path]).map(|o| o.stdout).unwrap_or_default();

    Some(if id.ends_with(":knownHosts") {
        // `ssh.ts:56-79`
        let user = ctx.tokens.get(1).map_or("", String::as_str);
        parse_known_hosts(&cat(&format!("{home}/.ssh/known_hosts")), user)
    } else {
        // `ssh.ts:81-100`
        parse_config_hosts(&config_lines("config", home, &cat, 0))
    })
}

pub(super) fn parse_known_hosts(stdout: &str, token: &str) -> Vec<GeneratorSuggestion> {
    // Also suggest hosts when `user@` is already typed.
    let user = if token.ends_with('@') { token } else { "" };
    let mut seen = HashSet::new();
    stdout
        .split('\n')
        .filter_map(find_host)
        .filter(|host| seen.insert(*host))
        .map(|host| GeneratorSuggestion::described(format!("{user}{host}"), "SSH host"))
        .collect()
}

/// First match of `knownHostRegex`, `(?:[a-zA-Z0-9-]+\.)+[a-zA-Z0-9]+` (`ssh.ts:1`).
fn find_host(line: &str) -> Option<&str> {
    let b = line.as_bytes();
    let run = |from: usize, dash: bool| {
        from + b[from..]
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || (dash && **c == b'-'))
            .count()
    };
    (0..b.len()).find_map(|start| {
        let mut pos = start;
        let mut end = None;
        loop {
            let label = run(pos, true);
            if label == pos || b.get(label) != Some(&b'.') {
                break;
            }
            pos = label + 1;
            let tail = run(pos, false);
            if tail > pos {
                end = Some(tail);
            }
        }
        end.map(|end| &line[start..end])
    })
}

/// `resolveAbsolutePath` (`ssh.ts:3-22`) with the fixed base `~/.ssh`.
fn resolve_path(path: &str, home: &str) -> String {
    if path.starts_with('/') || path.starts_with("~/") || path == "~" {
        path.replacen('~', home, 1)
    } else {
        format!("{home}/.ssh/{path}")
    }
}

/// `getConfigLines` (`ssh.ts:24-54`): a config file's lines followed by its includes'.
pub(super) fn config_lines(
    file: &str,
    home: &str,
    cat: &dyn Fn(&str) -> String,
    depth: usize,
) -> Vec<String> {
    let mut lines: Vec<String> = cat(&resolve_path(file, home))
        .split('\n')
        .map(|l| l.trim().to_string())
        .collect();
    if depth < MAX_INCLUDE_DEPTH {
        let included: Vec<String> = lines
            .iter()
            .filter(|l| l.to_lowercase().starts_with("include "))
            .filter_map(|l| l.split(' ').nth(1))
            .flat_map(|f| config_lines(f, home, cat, depth + 1))
            .collect();
        lines.extend(included);
    }
    lines
}

pub(super) fn parse_config_hosts(lines: &[String]) -> Vec<GeneratorSuggestion> {
    lines
        .iter()
        .filter(|l| l.to_lowercase().starts_with("host ") && !l.contains('*'))
        .filter_map(|l| l.split(' ').nth(1))
        .map(|host| GeneratorSuggestion::described(host, "SSH host"))
        .collect()
}
