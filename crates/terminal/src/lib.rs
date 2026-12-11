//! The integrated terminal: screen model, key encoding, shell profiles and (on Windows) ConPTY.

pub mod cell;
pub mod completions;
pub mod input;
pub mod process_title;
pub mod profiles;
#[cfg(windows)]
pub mod pty;
pub mod screen;
pub mod shell_integration;

pub use cell::{Cell, Color, Flags};
pub use completions::{
    Completion, CompletionKind, CompletionRequest, complete, complete_for_shell,
    shell_globals::SuggestShell,
};
pub use input::{KeyMods, MouseReport, MouseReportAction, MouseReportButton, encode_key, encode_mouse, encode_paste};
pub use process_title::{ProcessNode, ShellTitleTracker, ShellType, shell_type, strip_exe, traverse_tree};
#[cfg(windows)]
pub use process_title::process_title_for_pid;
pub use profiles::{
    Profile, WSL_MIN_WINDOWS_BUILD, allow_wsl_discovery, default_profile, fs_read_dir_names,
    refresh_wsl_distros, windows_build_number, windows_profiles, wsl_distros,
    wsl_path_win_to_unix,
};
#[cfg(windows)]
pub use pty::{Pty, PtyEvent};
pub use screen::{CursorShape, Modes, MouseEncoding, MouseProtocol, Screen};
pub use shell_integration::{
    CommandDetection, CommandRef, CurrentCommand, InjectionResult, MarkerId, PromptInputModel,
    PromptInputState, TerminalCommand, deserialize_osc_message, generate_nonce,
    inject_shell_integration, parse_osc7_cwd, parse_osc9_9_cwd,
};
