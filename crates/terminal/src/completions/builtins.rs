//! Static list of Bash shell builtins with one-line descriptions (no subprocess).
//! Mirrors the builtins contributed by `extensions/terminal-suggest/src/shell/bash.ts:14-68`.

use super::{Completion, CompletionKind};

/// Bash builtins and concise one-line descriptions (including `.` from `bash.ts:36-41`).
pub const BASH_BUILTINS: &[(&str, &str)] = &[
    (".", "Source a file in the current shell"),
    ("alias", "Define or display aliases"),
    ("bg", "Move jobs to the background"),
    ("bind", "Set Readline key bindings and variables"),
    ("break", "Exit for, while, or until loops"),
    ("builtin", "Execute shell builtins"),
    ("caller", "Return the context of the current subroutine call"),
    ("cd", "Change the shell working directory"),
    ("command", "Execute a simple command or display information about commands"),
    ("compgen", "Display possible completions depending on the options"),
    ("complete", "Specify how arguments are to be completed by Readline"),
    ("compopt", "Modify or display completion options"),
    ("continue", "Resume for, while, or until loops"),
    ("declare", "Set variable values and attributes"),
    ("dirs", "Display directory stack"),
    ("disown", "Remove jobs from current shell"),
    ("echo", "Write arguments to the standard output"),
    ("enable", "Enable and disable shell builtins"),
    ("eval", "Execute arguments as a shell command"),
    ("exec", "Replace the shell with the given command"),
    ("exit", "Exit the shell"),
    ("export", "Set export attribute for shell variables"),
    ("false", "Return an unsuccessful result"),
    ("fc", "Display or execute commands from the history list"),
    ("fg", "Move job to the foreground"),
    ("getopts", "Parse option arguments"),
    ("hash", "Remember or display program locations"),
    ("help", "Display information about builtin commands"),
    ("history", "Display or manipulate the history list"),
    ("jobs", "Display status of jobs"),
    ("kill", "Send a signal to a job"),
    ("let", "Evaluate arithmetic expressions"),
    ("local", "Define local variables"),
    ("logout", "Exit a login shell"),
    ("mapfile", "Read lines from the standard input into an indexed array variable"),
    ("popd", "Remove directories from stack"),
    ("printf", "Formats and prints ARGUMENTS under control of the FORMAT"),
    ("pushd", "Add directories to stack"),
    ("pwd", "Print the name of the current working directory"),
    ("read", "Read a line from the standard input and split it into fields"),
    ("readarray", "Read lines from a file into an array variable"),
    ("readonly", "Mark shell variables as unchangeable"),
    ("return", "Return from a shell function"),
    ("set", "Set or unset values of shell options and positional parameters"),
    ("shift", "Shift positional parameters"),
    ("shopt", "Set and unset shell options"),
    ("source", "Execute commands from a file in the current shell"),
    ("suspend", "Suspend shell execution"),
    ("test", "Evaluate conditional expression"),
    ("times", "Display process times"),
    ("trap", "Trap signals and other events"),
    ("true", "Return a successful result"),
    ("type", "Display information about command type"),
    ("typeset", "Set variable values and attributes"),
    ("ulimit", "Modify shell resource limits"),
    ("umask", "Display or set file mode mask"),
    ("unalias", "Remove each NAME from the list of defined aliases"),
    ("unset", "Unset values and attributes of shell variables and functions"),
    ("wait", "Wait for job completion and return exit status"),
];

/// Returns true if `cmd` is a Bash builtin (matching `extensions/terminal-suggest/src/shell/bash.ts:14-68`).
pub fn is_builtin(cmd: &str) -> bool {
    BASH_BUILTINS.iter().any(|&(name, _)| name == cmd)
}

/// Returns completions for all Bash builtins.
pub fn builtin_completions(replacement_start: usize, replacement_len: usize) -> Vec<Completion> {
    BASH_BUILTINS
        .iter()
        .map(|&(name, desc)| Completion {
            label: name.to_string(),
            detail: Some(desc.to_string()),
            documentation: Some(desc.to_string()),
            kind: CompletionKind::Method,
            replacement_start,
            replacement_len,
        })
        .collect()
}
