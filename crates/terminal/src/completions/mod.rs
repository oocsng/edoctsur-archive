//! Terminal completion providers for Windows Git Bash, matching Code-OSS
//! `terminal-suggest` and `TerminalCompletionService`.

pub mod builtins;
pub mod fs;
mod generators;
mod generators_apt;
mod generators_azd;
mod generators_brew;
mod generators_bundle;
mod generators_cargo;
mod generators_chown;
mod generators_code;
mod generators_dd;
mod generators_docker;
mod generators_docker_compose;
mod generators_echo;
mod generators_env;
mod generators_gh;
mod generators_id;
mod generators_kill;
mod generators_killall;
mod generators_lsof;
mod generators_mount;
mod generators_npm;
mod generators_npx;
mod generators_pnpm;
mod generators_ssh;
mod generators_which;
mod generators_yarn;
mod generators_yo;
mod git_generators;
pub mod path_exec;
pub mod shell_globals;
mod spec_engine;
pub mod specs;
pub mod tokens;

#[cfg(test)]
mod generators_ports_tests;
#[cfg(test)]
mod generators_tests;
#[cfg(test)]
mod git_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_shells;

use std::collections::HashSet;
use std::path::Path;

use self::fs::ResourceOptions;
use self::shell_globals::SuggestShell;
use self::tokens::{TokenType, char_to_byte_idx, parse_line_for_shell};

/// Completion item kind, matching `TerminalCompletionItemKind` in
/// `src/vs/workbench/contrib/terminalContrib/suggest/browser/terminalCompletionItem.ts:11-34`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    File,
    Folder,
    Method,
    Alias,
    Argument,
    Option,
    OptionValue,
    Flag,
    SymbolicLinkFile,
    SymbolicLinkFolder,
    Commit,
    Branch,
    Tag,
    Stash,
    Remote,
    PullRequest,
    PullRequestDone,
    InlineSuggestion,
    InlineSuggestionAlwaysOnTop,
}

/// A single terminal completion item.
#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub label: String,
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub kind: CompletionKind,
    /// Char index into `CompletionRequest::value` where replacement starts.
    pub replacement_start: usize,
    /// Char count in `CompletionRequest::value` to replace.
    pub replacement_len: usize,
}

/// Input context for computing terminal completions.
pub struct CompletionRequest<'a> {
    pub value: &'a str,
    pub cursor: usize,
    pub cwd: Option<&'a Path>,
    pub path_env: Option<&'a str>,
    pub home: Option<&'a Path>,
    pub explicit: bool,
}

/// Computes terminal completions for the given prompt state (defaults to Git Bash).
pub fn complete(req: &CompletionRequest) -> Vec<Completion> {
    complete_for_shell(req, Some(SuggestShell::GitBash), None)
}

/// Computes terminal completions for a specific shell type and optional shell executable path.
/// Unsupported shells (`None`, e.g. `cmd.exe`) return empty (`terminalSuggestMain.ts:264-267`).
pub fn complete_for_shell(
    req: &CompletionRequest,
    shell: Option<SuggestShell>,
    shell_exe: Option<&Path>,
) -> Vec<Completion> {
    let Some(shell) = shell else {
        return Vec::new();
    };
    let cursor_byte = char_to_byte_idx(req.value, req.cursor);
    // Match `terminalSuggestMain.ts:439`: if non-whitespace immediately follows cursor
    // and this is not an explicit invoke, return empty; when explicit, complete the
    // prefix up to cursor.
    if !req.explicit
        && cursor_byte < req.value.len()
        && req.value[cursor_byte..]
            .chars()
            .next()
            .is_some_and(|c| !c.is_whitespace())
    {
        return Vec::new();
    }

    let parsed = parse_line_for_shell(req.value, req.cursor, shell);
    let cdpath = std::env::var("CDPATH").ok();
    let globals = shell_exe
        .map(|exe| shell_globals::cached_shell_globals(shell, exe, req.path_env))
        .unwrap_or_default();

    match parsed.token_type {
        TokenType::Command => {
            // Shell globals (aliases, pwsh commands) first, then builtins, then PATH executables,
            // then cwd files/folders (`terminalSuggestMain.ts:276-277,308-317`).
            let mut items = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();

            for g in &globals {
                if seen.insert(g.label.to_ascii_lowercase()) {
                    items.push(g.to_completion(parsed.replacement_start, parsed.replacement_len));
                }
            }

            if shell.is_bash() {
                for b in builtins::builtin_completions(parsed.replacement_start, parsed.replacement_len)
                {
                    if seen.insert(b.label.to_ascii_lowercase()) {
                        items.push(b);
                    }
                }
            }

            if let Some(path_env) = req.path_env {
                items.extend(path_exec::path_completions(
                    path_env,
                    parsed.replacement_start,
                    parsed.replacement_len,
                    None,
                    &mut seen,
                ));
            }

            items.extend(fs::resolve_resources_for_shell(
                ResourceOptions {
                    cwd: req.cwd,
                    home: req.home,
                    cdpath: None,
                    show_files: true,
                    show_directories: true,
                    is_cd_command: false,
                },
                shell,
                parsed.current_token,
                parsed.replacement_start,
                parsed.replacement_len,
            ));

            items
        }
        TokenType::Argument => {
            // Gate command specs on available commands (shell globals + builtins + PATH executables,
            // stripping Windows executable extensions).
            // Matches `extensions/terminal-suggest/src/fig/figInterface.ts:51-101`
            // and `extensions/terminal-suggest/src/terminalSuggestMain.ts:488-495,556-559`.
            let cmd = specs::strip_exe_ext(parsed.command).to_ascii_lowercase();
            let in_globals = globals.iter().any(|g| g.label.eq_ignore_ascii_case(&cmd));
            let command_available = in_globals
                || (shell.is_bash() && builtins::is_builtin(&cmd))
                || (shell.is_powershell() && matches!(cmd.as_str(), "cd" | "set-location"))
                || req
                    .path_env
                    .is_some_and(|p| path_exec::has_path_command(p, &cmd, None));

            if command_available
                && let Some(spec) = specs::complete_spec_with_env(&parsed, req.cwd, req.path_env)
            {
                let mut items = spec.items;
                if spec.show_files || spec.show_directories {
                    items.extend(fs::resolve_resources_for_shell(
                        ResourceOptions {
                            cwd: req.cwd,
                            home: req.home,
                            cdpath: cdpath.as_deref(),
                            show_files: spec.show_files,
                            show_directories: spec.show_directories,
                            is_cd_command: spec.is_cd_command,
                        },
                        shell,
                        parsed.current_token,
                        parsed.replacement_start,
                        parsed.replacement_len,
                    ));
                }
                items
            } else {
                // Fallback to filesystem completions (`terminalSuggestMain.ts:310-317`).
                fs::resolve_resources_for_shell(
                    ResourceOptions {
                        cwd: req.cwd,
                        home: req.home,
                        cdpath: None,
                        show_files: true,
                        show_directories: true,
                        is_cd_command: false,
                    },
                    shell,
                    parsed.current_token,
                    parsed.replacement_start,
                    parsed.replacement_len,
                )
            }
        }
    }
}
