//! Terminal completion providers for Windows Git Bash, matching Code-OSS
//! `terminal-suggest` and `TerminalCompletionService`.

pub mod builtins;
pub mod fs;
mod generators;
mod generators_cargo;
mod generators_docker;
pub mod path_exec;
mod spec_engine;
pub mod specs;
pub mod tokens;

#[cfg(test)]
mod generators_tests;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::Path;

use self::fs::ResourceOptions;
use self::tokens::{TokenType, char_to_byte_idx, parse_line};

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

/// Computes terminal completions for the given prompt state.
pub fn complete(req: &CompletionRequest) -> Vec<Completion> {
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

    let parsed = parse_line(req.value, req.cursor);
    let cdpath = std::env::var("CDPATH").ok();

    match parsed.token_type {
        TokenType::Command => {
            // Builtins first, then PATH executables, then cwd files/folders
            // (`extensions/terminal-suggest/src/terminalSuggestMain.ts:277,308-317`).
            let mut items =
                builtins::builtin_completions(parsed.replacement_start, parsed.replacement_len);
            let mut seen: HashSet<String> = items
                .iter()
                .map(|c| c.label.to_ascii_lowercase())
                .collect();

            if let Some(path_env) = req.path_env {
                items.extend(path_exec::path_completions(
                    path_env,
                    parsed.replacement_start,
                    parsed.replacement_len,
                    None,
                    &mut seen,
                ));
            }

            items.extend(fs::resolve_resources(
                ResourceOptions {
                    cwd: req.cwd,
                    home: req.home,
                    cdpath: None,
                    show_files: true,
                    show_directories: true,
                    is_cd_command: false,
                },
                parsed.current_token,
                parsed.replacement_start,
                parsed.replacement_len,
            ));

            items
        }
        TokenType::Argument => {
            // Gate command specs on available commands (shell builtins + PATH executables,
            // stripping Windows executable extensions).
            // Matches `extensions/terminal-suggest/src/fig/figInterface.ts:51-101`
            // and `extensions/terminal-suggest/src/terminalSuggestMain.ts:488-495,556-559`.
            let cmd = specs::strip_exe_ext(parsed.command).to_ascii_lowercase();
            let command_available = builtins::is_builtin(&cmd)
                || req
                    .path_env
                    .is_some_and(|p| path_exec::has_path_command(p, &cmd, None));

            if command_available
                && let Some(spec) = specs::complete_spec_with_env(&parsed, req.cwd, req.path_env)
            {
                let mut items = spec.items;
                if spec.show_files || spec.show_directories {
                    items.extend(fs::resolve_resources(
                        ResourceOptions {
                            cwd: req.cwd,
                            home: req.home,
                            cdpath: cdpath.as_deref(),
                            show_files: spec.show_files,
                            show_directories: spec.show_directories,
                            is_cd_command: spec.is_cd_command,
                        },
                        parsed.current_token,
                        parsed.replacement_start,
                        parsed.replacement_len,
                    ));
                }
                items
            } else {
                // Fallback to filesystem completions (`terminalSuggestMain.ts:310-317`).
                fs::resolve_resources(
                    ResourceOptions {
                        cwd: req.cwd,
                        home: req.home,
                        cdpath: None,
                        show_files: true,
                        show_directories: true,
                        is_cd_command: false,
                    },
                    parsed.current_token,
                    parsed.replacement_start,
                    parsed.replacement_len,
                )
            }
        }
    }
}
