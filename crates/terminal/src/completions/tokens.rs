//! Command-line tokenization and reset-operator detection for Bash / Git Bash.
//! Matches `extensions/terminal-suggest/src/tokens.ts:9-50` and
//! `extensions/terminal-suggest/src/terminalSuggestMain.ts:431-461`.

/// Whether the cursor is in command position or argument position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenType {
    Command,
    Argument,
}

/// Bash command-reset operators from `extensions/terminal-suggest/src/tokens.ts:15`.
pub const BASH_RESET_OPERATORS: &[&str] = &[
    ">>", "2>>", "&>>", "2>", "&>", "|&", "&&", "||", "<<", ">", "<", "|", "&", ";", "(", "{",
];

/// Zsh command-reset operators from `extensions/terminal-suggest/src/tokens.ts:16`.
pub const ZSH_RESET_OPERATORS: &[&str] = &[
    ">>", "2>>", "&>>", "<<<", "2>", "&>", "<>", "|&", "&&", "||", "<<", "<(", ">", "<", "|", "&",
    ";", "(", "{",
];

/// PowerShell command-reset operators from `extensions/terminal-suggest/src/tokens.ts:17`.
pub const PWSH_RESET_OPERATORS: &[&str] = &[
    " -notcontains ",
    " -contains ",
    " -notlike ",
    " -notmatch ",
    " -notin ",
    " -like ",
    " -match ",
    " -and ",
    " -not ",
    " -or ",
    " -eq ",
    " -ne ",
    " -gt ",
    " -lt ",
    " -ge ",
    " -le ",
    " -in ",
    "2>>",
    "*>>",
    ">>",
    "2>",
    "*>",
    ">",
    "<",
    "|",
    ";",
    "!",
    "&",
];

/// Parsed command-line context at the cursor position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedLine<'a> {
    pub token_type: TokenType,
    /// The command name (first token of the current pipeline/list segment), if any.
    pub command: &'a str,
    /// Completed arguments before the token under the cursor.
    pub args: Vec<&'a str>,
    /// The token currently being typed up to the cursor (may be empty after whitespace).
    pub current_token: &'a str,
    /// Char index in the full prompt `value` where `current_token` starts.
    pub replacement_start: usize,
    /// Char length of `current_token`.
    pub replacement_len: usize,
}

/// Converts a char index (clamped to string char length) to a UTF-8 byte index.
pub fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(s.len())
}

/// Splits a command segment on unescaped ASCII spaces, preserving `\ ` inside tokens.
/// Matches `cursorPrefix.split(/(?<!\\) /)` in `terminalCompletionService.ts:274,280`.
pub fn split_unescaped_spaces(s: &str) -> Vec<(usize, &str)> {
    let mut parts = Vec::new();
    let bytes = s.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b' ' && (i == 0 || bytes[i - 1] != b'\\') {
            parts.push((start, &s[start..i]));
            start = i + 1;
        }
        i += 1;
    }
    parts.push((start, &s[start..]));
    parts
}

/// Finds the byte offset immediately after the last reset operator in `before_cursor`.
fn after_last_reset_operator(before_cursor: &str, ops: &[&str]) -> usize {
    let mut best_end = 0usize;
    for op in ops {
        if let Some(idx) = before_cursor.rfind(op) {
            let end = idx + op.len();
            if end > best_end {
                best_end = end;
            }
        }
    }
    best_end
}

/// Parses `value` up to `cursor` (a char index) into the current command segment,
/// token type, and replacement range (using Bash reset operators).
pub fn parse_line(value: &str, cursor: usize) -> ParsedLine<'_> {
    parse_line_with_ops(value, cursor, BASH_RESET_OPERATORS)
}

/// Parses `value` up to `cursor` using shell-specific reset operators
/// (`extensions/terminal-suggest/src/tokens.ts:14-20`).
pub fn parse_line_for_shell(
    value: &str,
    cursor: usize,
    shell: super::shell_globals::SuggestShell,
) -> ParsedLine<'_> {
    let ops = match shell {
        super::shell_globals::SuggestShell::PowerShell
        | super::shell_globals::SuggestShell::WindowsPowerShell => PWSH_RESET_OPERATORS,
        super::shell_globals::SuggestShell::Zsh => ZSH_RESET_OPERATORS,
        super::shell_globals::SuggestShell::Bash
        | super::shell_globals::SuggestShell::GitBash
        | super::shell_globals::SuggestShell::Fish => BASH_RESET_OPERATORS,
    };
    parse_line_with_ops(value, cursor, ops)
}

fn parse_line_with_ops<'a>(value: &'a str, cursor: usize, ops: &[&str]) -> ParsedLine<'a> {
    let cursor_byte = char_to_byte_idx(value, cursor);
    let before_cursor = &value[..cursor_byte];

    let seg_start = after_last_reset_operator(before_cursor, ops);
    let after_reset = &before_cursor[seg_start..];
    let trimmed_offset = after_reset.len() - after_reset.trim_start().len();
    let segment_byte_start = seg_start + trimmed_offset;
    let segment = &before_cursor[segment_byte_start..];

    let raw_parts = split_unescaped_spaces(segment);
    let ends_with_unescaped_space = before_cursor.ends_with(' ')
        && !before_cursor.ends_with("\\ ");

    let (token_byte_start, current_token) = if ends_with_unescaped_space || segment.is_empty() {
        (cursor_byte, "")
    } else if let Some(&(rel_start, tok)) = raw_parts.last() {
        (segment_byte_start + rel_start, tok)
    } else {
        (cursor_byte, "")
    };

    let completed_tokens: Vec<&str> = if ends_with_unescaped_space {
        raw_parts
            .iter()
            .map(|&(_, t)| t)
            .filter(|t| !t.is_empty())
            .collect()
    } else if raw_parts.len() > 1 {
        raw_parts[..raw_parts.len() - 1]
            .iter()
            .map(|&(_, t)| t)
            .filter(|t| !t.is_empty())
            .collect()
    } else {
        Vec::new()
    };

    let (token_type, command, args) = if completed_tokens.is_empty() {
        (TokenType::Command, current_token, Vec::new())
    } else {
        (
            TokenType::Argument,
            completed_tokens[0],
            completed_tokens[1..].to_vec(),
        )
    };

    let replacement_start = value[..token_byte_start].chars().count();
    let replacement_len = current_token.chars().count();

    ParsedLine {
        token_type,
        command,
        args,
        current_token,
        replacement_start,
        replacement_len,
    }
}
