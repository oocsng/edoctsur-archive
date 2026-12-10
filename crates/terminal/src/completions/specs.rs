//! Declarative command specs: hand-ported `cd`, plus all Code-OSS
//! `terminal-suggest` Fig specs (including `git`) loaded lazily from
//! `assets/terminal/specs/*.json` via `spec_engine`.

use std::path::Path;

use super::tokens::ParsedLine;
use super::{Completion, CompletionKind};

/// Result of evaluating a command spec in argument position.
pub struct SpecResult {
    pub items: Vec<Completion>,
    pub show_files: bool,
    pub show_directories: bool,
    pub is_cd_command: bool,
}

/// Strips a Windows executable extension (e.g. `git.exe` -> `git`, `npm.cmd` -> `npm`) for spec matching.
/// Matches `removeAnyFileExtension` (`extensions/terminal-suggest/src/helpers/file.ts:6-8`)
/// and `extensions/terminal-suggest/src/terminalSuggestMain.ts:488-495`.
pub(super) fn strip_exe_ext(cmd: &str) -> &str {
    let base = cmd.rsplit(['/', '\\']).next().unwrap_or(cmd);
    super::path_exec::strip_windows_exe_ext(base, None)
}

/// Evaluates declarative command specs (`cd` and all JSON specs under
/// `assets/terminal/specs/`) for argument position.
pub fn complete_spec(parsed: &ParsedLine<'_>, cwd: Option<&Path>) -> Option<SpecResult> {
    complete_spec_with_env(parsed, cwd, None)
}

pub(super) fn complete_spec_with_env(
    parsed: &ParsedLine<'_>,
    cwd: Option<&Path>,
    path_env: Option<&str>,
) -> Option<SpecResult> {
    let cmd = strip_exe_ext(parsed.command).to_ascii_lowercase();
    match cmd.as_str() {
        "cd" => {
            // `extensions/terminal-suggest/src/completions/cd.ts:13-19`: `-` switches to last folder.
            let items = if parsed.args.is_empty() {
                let desc = "Switch to the last used folder".to_string();
                vec![Completion {
                    label: "-".to_string(),
                    detail: Some(desc.clone()),
                    documentation: Some(desc),
                    kind: CompletionKind::Argument,
                    replacement_start: parsed.replacement_start,
                    replacement_len: parsed.replacement_len,
                }]
            } else {
                Vec::new()
            };
            Some(SpecResult {
                items,
                show_files: false,
                show_directories: true,
                is_cd_command: true,
            })
        }
        _ => super::spec_engine::complete_json_spec_with_env(&cmd, parsed, cwd, path_env),
    }
}
