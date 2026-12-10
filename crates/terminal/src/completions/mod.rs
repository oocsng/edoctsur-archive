//! Placeholder terminal completion providers (replaced at merge by the providers worker).
//! Shared interface contract matching Code-OSS `TerminalCompletionItemKind` (`terminalCompletionItem.ts:11-34`).

use std::path::Path;

/// Code-OSS `TerminalCompletionItemKind` (`terminalCompletionItem.ts:11-34`).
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

#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub label: String,
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub kind: CompletionKind,
    /// Char index into `CompletionRequest::value` where replacement starts.
    pub replacement_start: usize,
    /// Char length in `CompletionRequest::value` to replace.
    pub replacement_len: usize,
}

pub struct CompletionRequest<'a> {
    pub value: &'a str,
    pub cursor: usize,
    pub cwd: Option<&'a Path>,
    pub path_env: Option<&'a str>,
    pub home: Option<&'a Path>,
    pub explicit: bool,
}

/// Placeholder provider: returns files and folders from `req.cwd` so UI builds and tests work.
pub fn complete(req: &CompletionRequest) -> Vec<Completion> {
    let Some(cwd) = req.cwd else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(cwd) else {
        return Vec::new();
    };
    let prefix_chars: Vec<char> = req.value.chars().take(req.cursor).collect();
    let token_start = prefix_chars
        .iter()
        .rposition(|c| c.is_whitespace())
        .map_or(0, |i| i + 1);
    let replacement_len = prefix_chars.len().saturating_sub(token_start);

    let mut out = Vec::new();
    for entry in entries.flatten().take(64) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        let (label, kind) = if is_dir {
            (format!("{name}/"), CompletionKind::Folder)
        } else {
            (name, CompletionKind::File)
        };
        out.push(Completion {
            label,
            detail: None,
            documentation: None,
            kind,
            replacement_start: token_start,
            replacement_len,
        });
    }
    out
}
