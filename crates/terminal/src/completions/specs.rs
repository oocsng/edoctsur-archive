//! Declarative command specs for `cd`, `git`, `npm`, and `cargo`, ported from Code-OSS's Fig specs
//! (`extensions/terminal-suggest/src/completions/{cd,git,npm}.ts` and `upstream/cargo.ts`).
//!
//! shortcut: other Fig specs are left out — add declarative entries here when needed.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::tokens::ParsedLine;
use super::{Completion, CompletionKind};

/// Result of evaluating a command spec in argument position.
pub struct SpecResult {
    pub items: Vec<Completion>,
    pub show_files: bool,
    pub show_directories: bool,
    pub is_cd_command: bool,
}

struct FlagSpec {
    names: &'static [&'static str],
    description: &'static str,
    arg_name: Option<&'static str>,
}

/// Top git subcommands with descriptions from
/// `extensions/terminal-suggest/src/completions/git.ts`.
const GIT_SUBCOMMANDS: &[(&str, &str)] = &[
    ("add", "Add file contents to the index"),
    ("bisect", "Use binary search to find the commit that introduced a bug"),
    ("branch", "List, create, or delete branches"),
    ("checkout", "Switch branches or restore working tree files"),
    ("cherry-pick", "Apply the changes introduced by some existing commits"),
    ("clean", "Shows which files would be removed from working directory"),
    ("clone", "Clone a repository into a new directory"),
    ("commit", "Record changes to the repository"),
    ("config", "Change Git configuration"),
    ("diff", "Show changes between commits, commit and working tree, etc"),
    ("fetch", "Download objects and refs from another repository"),
    ("grep", "Print lines matching a pattern"),
    ("init", "Create an empty Git repository or reinitialize an existing one"),
    ("log", "Show commit logs"),
    ("merge", "Join two or more development histories together"),
    ("mv", "Move or rename a file, a directory, or a symlink"),
    ("pull", "Integrate with another repository"),
    ("push", "Update remote refs"),
    ("rebase", "Reapply commits on top of another base tip"),
    ("reflog", "Show history of events with hashes"),
    ("remote", "Manage remote repository"),
    ("reset", "Reset current HEAD to the specified state"),
    ("restore", "Restore working tree files"),
    ("revert", "Create new commit that undoes all of the changes made in <commit>, then apply it to the current branch"),
    ("rm", "Remove files from the working tree and from the index"),
    ("show", "Show various types of objects"),
    ("stash", "Temporarily stores all the modified tracked files"),
    ("status", "Show the working tree status"),
    ("submodule", "Initialize, update or inspect submodules"),
    ("switch", "Switch branches"),
    ("tag", "Create, list, delete or verify a tag object signed with GPG"),
    ("worktree", "Manage multiple working trees"),
];

/// Common flags for `git checkout` (`git.ts:8476-8555`).
const GIT_CHECKOUT_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        names: &["-b"],
        description: "Create a new branch named <new_branch> and start it at <start_point>",
        arg_name: Some("New Branch"),
    },
    FlagSpec {
        names: &["-B"],
        description: "Create or reset a branch named <new_branch> at <start_point>",
        arg_name: Some("New Branch"),
    },
    FlagSpec {
        names: &["-q", "--quiet"],
        description: "Quiet, suppress feedback messages",
        arg_name: None,
    },
    FlagSpec {
        names: &["-f", "--force"],
        description: "Proceed even if the index or the working tree differs from HEAD",
        arg_name: None,
    },
    FlagSpec {
        names: &["-t", "--track"],
        description: "When creating a new branch, set up 'upstream' configuration",
        arg_name: None,
    },
    FlagSpec {
        names: &["--no-track"],
        description: "Do not set up 'upstream' configuration",
        arg_name: None,
    },
    FlagSpec {
        names: &["--detach"],
        description: "Check out a commit for inspection and discardable experiments",
        arg_name: None,
    },
    FlagSpec {
        names: &["--orphan"],
        description: "Create a new orphan branch, named <new_branch>, and switch to it",
        arg_name: Some("New Branch"),
    },
];

/// Common flags for `git switch` (`git.ts:9656-9745`).
const GIT_SWITCH_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        names: &["-c", "--create"],
        description: "Create a new branch named <new-branch> starting at <start-point> before switching to the branch",
        arg_name: Some("new branch"),
    },
    FlagSpec {
        names: &["-C", "--force-create"],
        description: "Similar to --create except that if <new-branch> already exists it will be reset to <start-point>",
        arg_name: Some("new branch"),
    },
    FlagSpec {
        names: &["-d", "--detach"],
        description: "Switch to a commit for inspection and discardable experiments",
        arg_name: None,
    },
    FlagSpec {
        names: &["-f", "--force"],
        description: "An alias for --discard-changes",
        arg_name: None,
    },
    FlagSpec {
        names: &["--discard-changes"],
        description: "Proceed even if the index or the working tree differs from HEAD",
        arg_name: None,
    },
    FlagSpec {
        names: &["-m", "--merge"],
        description: "Perform a three-way merge between the current branch, working tree, and new branch",
        arg_name: None,
    },
    FlagSpec {
        names: &["-q", "--quiet"],
        description: "Quiet, suppress feedback messages",
        arg_name: None,
    },
    FlagSpec {
        names: &["-t", "--track"],
        description: "When creating a new branch, set up 'upstream' configuration",
        arg_name: None,
    },
];

/// Common flags for `git commit` (`git.ts:4441-4560`).
const GIT_COMMIT_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        names: &["-m", "--message"],
        description: "Use the given message as the commit message",
        arg_name: Some("message"),
    },
    FlagSpec {
        names: &["-a", "--all"],
        description: "Automatically stage files that have been modified and deleted",
        arg_name: None,
    },
    FlagSpec {
        names: &["--amend"],
        description: "Replace the tip of the current branch by creating a new commit",
        arg_name: None,
    },
    FlagSpec {
        names: &["--no-edit"],
        description: "Use the selected commit message without launching an editor",
        arg_name: None,
    },
    FlagSpec {
        names: &["--no-verify"],
        description: "Bypass the pre-commit and commit-msg hooks",
        arg_name: None,
    },
    FlagSpec {
        names: &["-v", "--verbose"],
        description: "Show unified diff of all file changes",
        arg_name: None,
    },
    FlagSpec {
        names: &["-p", "--patch"],
        description: "Use the interactive patch selection interface to choose which changes to commit",
        arg_name: None,
    },
    FlagSpec {
        names: &["-S", "--gpg-sign"],
        description: "GPG-sign commits",
        arg_name: None,
    },
];

/// Common flags for `git push` (`git.ts:5577-5680`).
const GIT_PUSH_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        names: &["-u", "--set-upstream"],
        description: "For every branch that is up to date or successfully pushed, add upstream (tracking) reference",
        arg_name: None,
    },
    FlagSpec {
        names: &["-f", "--force"],
        description: "Disable ancestor checks and overwrite remote ref",
        arg_name: None,
    },
    FlagSpec {
        names: &["--force-with-lease"],
        description: "Refuse to update a remote ref unless its current value matches expected",
        arg_name: None,
    },
    FlagSpec {
        names: &["--all"],
        description: "Push all branches (i.e. refs under refs/heads/)",
        arg_name: None,
    },
    FlagSpec {
        names: &["--tags"],
        description: "All refs under refs/tags are pushed, in addition to refspecs explicitly listed",
        arg_name: None,
    },
    FlagSpec {
        names: &["--prune"],
        description: "Remove remote branches that don't have a local counterpart",
        arg_name: None,
    },
    FlagSpec {
        names: &["-d", "--delete"],
        description: "All listed refs are deleted from the remote repository",
        arg_name: None,
    },
    FlagSpec {
        names: &["-n", "--dry-run"],
        description: "Do everything except actually send the updates",
        arg_name: None,
    },
];

/// Common flags for `git pull` (`git.ts:5763-5835`).
const GIT_PULL_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        names: &["-r", "--rebase"],
        description: "Fetch the remote's copy of current branch and rebases it into the local copy",
        arg_name: None,
    },
    FlagSpec {
        names: &["--ff-only"],
        description: "Resolve the merge as a fast-forward when possible; otherwise refuse to merge",
        arg_name: None,
    },
    FlagSpec {
        names: &["--no-ff"],
        description: "Create a merge commit in all cases, even when fast-forward is possible",
        arg_name: None,
    },
    FlagSpec {
        names: &["--autostash"],
        description: "Automatically create a temporary stash entry before the operation begins",
        arg_name: None,
    },
    FlagSpec {
        names: &["--all"],
        description: "Fetch all remotes",
        arg_name: None,
    },
    FlagSpec {
        names: &["-q", "--quiet"],
        description: "Quiet, suppress feedback messages",
        arg_name: None,
    },
];

/// Common flags for `git branch` (`git.ts:8227-8310`).
const GIT_BRANCH_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        names: &["-a", "--all"],
        description: "List both remote-tracking and local branches",
        arg_name: None,
    },
    FlagSpec {
        names: &["-r", "--remotes"],
        description: "List or delete the remote-tracking branches",
        arg_name: None,
    },
    FlagSpec {
        names: &["-d", "--delete"],
        description: "Delete fully merged branch",
        arg_name: Some("branch"),
    },
    FlagSpec {
        names: &["-D"],
        description: "Shortcut for --delete --force",
        arg_name: Some("branch"),
    },
    FlagSpec {
        names: &["-m", "--move"],
        description: "Move/rename a branch and its reflog",
        arg_name: Some("branch"),
    },
    FlagSpec {
        names: &["-M"],
        description: "Move/rename a branch, even if target exists",
        arg_name: Some("branch"),
    },
    FlagSpec {
        names: &["-l", "--list"],
        description: "List branch names",
        arg_name: None,
    },
    FlagSpec {
        names: &["-f", "--force"],
        description: "Reset <branchname> to <startpoint> even if <branchname> exists already",
        arg_name: None,
    },
];

/// Strips a Windows executable extension (e.g. `git.exe` -> `git`) for spec matching.
/// Matches `removeAnyFileExtension` in `extensions/terminal-suggest/src/fig/figInterface.ts:53-72`.
fn strip_exe_ext(cmd: &str) -> &str {
    let base = cmd.rsplit(['/', '\\']).next().unwrap_or(cmd);
    if let Some((stem, ext)) = base.rsplit_once('.')
        && !stem.is_empty()
        && matches!(
            ext.to_ascii_lowercase().as_str(),
            "exe" | "bat" | "cmd" | "com" | "sh"
        )
    {
        return stem;
    }
    base
}

fn push_flags(
    flags: &[FlagSpec],
    used_args: &[&str],
    replacement_start: usize,
    replacement_len: usize,
    out: &mut Vec<Completion>,
) {
    for flag in flags {
        if flag.names.iter().any(|n| used_args.contains(n)) {
            continue;
        }
        let kind = if flag.arg_name.is_some() {
            CompletionKind::Option
        } else {
            CompletionKind::Flag
        };
        let detail = flag
            .arg_name
            .map(|a| format!(" <{a}>"))
            .or_else(|| Some(flag.description.to_string()));
        for &name in flag.names {
            out.push(Completion {
                label: name.to_string(),
                detail: detail.clone(),
                documentation: Some(flag.description.to_string()),
                kind,
                replacement_start,
                replacement_len,
            });
        }
    }
}

/// Locates the `.git` directory by walking up from `cwd` (supports worktree `.git` files).
fn find_git_dir(cwd: &Path) -> Option<PathBuf> {
    let mut cur = Some(cwd);
    while let Some(dir) = cur {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            return Some(dot_git);
        }
        if dot_git.is_file()
            && let Ok(content) = fs::read_to_string(&dot_git)
            && let Some(raw) = content
                .lines()
                .next()
                .and_then(|l| l.strip_prefix("gitdir:"))
        {
            let target = PathBuf::from(raw.trim());
            let resolved = if target.is_absolute() {
                target
            } else {
                dir.join(target)
            };
            if resolved.is_dir() {
                return Some(resolved);
            }
        }
        cur = dir.parent();
    }
    None
}

fn collect_refs_heads(dir: &Path, prefix: &str, out: &mut BTreeSet<String>) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let full = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if path.is_dir() {
            collect_refs_heads(&path, &full, out);
        } else if path.is_file() {
            out.insert(full);
        }
    }
}

/// Reads local branch names from `.git/refs/heads` and `.git/packed-refs` without running `git`.
pub fn read_local_git_branches(cwd: &Path) -> Vec<String> {
    let Some(git_dir) = find_git_dir(cwd) else {
        return Vec::new();
    };
    let mut branches = BTreeSet::new();

    // Support worktrees whose `commondir` points to the main `.git` directory.
    let common_dir = fs::read_to_string(git_dir.join("commondir"))
        .ok()
        .map(|s| {
            let p = PathBuf::from(s.trim());
            if p.is_absolute() { p } else { git_dir.join(p) }
        });
    let search_dirs: Vec<PathBuf> = match common_dir {
        Some(common) if common != git_dir => vec![git_dir, common],
        _ => vec![git_dir],
    };

    for root in search_dirs {
        let heads = root.join("refs").join("heads");
        if heads.is_dir() {
            collect_refs_heads(&heads, "", &mut branches);
        }
        if let Ok(packed) = fs::read_to_string(root.join("packed-refs")) {
            for line in packed.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') || line.starts_with('^') {
                    continue;
                }
                if let Some((_oid, refname)) = line.split_once(char::is_whitespace)
                    && let Some(branch) = refname.trim().strip_prefix("refs/heads/")
                {
                    branches.insert(branch.to_string());
                }
            }
        }
    }

    branches.into_iter().collect()
}

/// Static value suggestion for an option or argument.
#[derive(Clone, Copy)]
pub(super) struct SuggestionSpec {
    pub name: &'static str,
    pub description: &'static str,
}

/// Filesystem path template requested by a subcommand or option argument.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PathTemplate {
    None,
    Files,
    Folders,
}

/// Declarative option/flag specification for `npm` and `cargo` specs.
#[derive(Clone, Copy)]
pub(super) struct OptSpec {
    pub names: &'static [&'static str],
    pub description: &'static str,
    pub arg_name: Option<&'static str>,
    pub repeatable: bool,
    pub values: &'static [SuggestionSpec],
    pub template: PathTemplate,
}

/// Declarative subcommand specification (supports nested subcommands).
#[derive(Clone, Copy)]
pub(super) struct SubcmdSpec {
    pub names: &'static [&'static str],
    pub description: &'static str,
    pub subcommands: &'static [SubcmdSpec],
    pub options: &'static [&'static OptSpec],
    pub template: PathTemplate,
}

/// Walks `parsed.args` down a `SubcmdSpec` tree, returning the matched path of
/// canonical subcommand names, the active subcommands/options/template, and
/// whether the immediately preceding arg expects an option value.
pub(super) struct ResolvedSpec<'a> {
    pub subcommand_path: Vec<&'static str>,
    pub subcommands: &'a [SubcmdSpec],
    pub options: &'a [&'static OptSpec],
    pub template: PathTemplate,
    pub pending_option: Option<&'static OptSpec>,
}

pub(super) fn resolve_spec_tree<'a>(
    top_subcommands: &'a [SubcmdSpec],
    top_options: &'a [&'static OptSpec],
    args: &[&str],
) -> ResolvedSpec<'a> {
    let mut subcommand_path = Vec::new();
    let mut subcommands = top_subcommands;
    let mut options = top_options;
    let mut template = PathTemplate::None;
    let mut pending_option: Option<&'static OptSpec> = None;

    for &arg in args {
        if let Some(opt) = pending_option.take() {
            // Current `arg` is the value for `opt`, unless it looks like another flag.
            if !arg.starts_with('-') {
                continue;
            }
            // Fall through to process `arg` as a flag.
            let _ = opt;
        }
        if arg == "--" {
            // Stop option/subcommand resolution after `--`.
            pending_option = None;
            break;
        }
        if arg.starts_with('-') {
            if let Some(opt) = options.iter().copied().find(|o| o.names.contains(&arg))
                && opt.arg_name.is_some()
            {
                pending_option = Some(opt);
            }
            continue;
        }
        if let Some(sub) = subcommands.iter().find(|s| s.names.contains(&arg)) {
            subcommand_path.push(sub.names[0]);
            subcommands = sub.subcommands;
            options = sub.options;
            template = sub.template;
        }
    }

    ResolvedSpec {
        subcommand_path,
        subcommands,
        options,
        template,
        pending_option,
    }
}

pub(super) fn push_opt_specs(
    options: &[&OptSpec],
    used_args: &[&str],
    replacement_start: usize,
    replacement_len: usize,
    out: &mut Vec<Completion>,
) {
    for &opt in options {
        if !opt.repeatable && opt.names.iter().any(|n| used_args.contains(n)) {
            continue;
        }
        let kind = if opt.arg_name.is_some() {
            CompletionKind::Option
        } else {
            CompletionKind::Flag
        };
        let doc = (!opt.description.is_empty()).then(|| opt.description.to_string());
        let detail = opt
            .arg_name
            .map(|a| format!(" <{a}>"))
            .or_else(|| doc.clone());
        for &name in opt.names {
            out.push(Completion {
                label: name.to_string(),
                detail: detail.clone(),
                documentation: doc.clone(),
                kind,
                replacement_start,
                replacement_len,
            });
        }
    }
}

pub(super) fn push_subcmd_specs(
    subcommands: &[SubcmdSpec],
    replacement_start: usize,
    replacement_len: usize,
    out: &mut Vec<Completion>,
) {
    for sub in subcommands {
        let doc = (!sub.description.is_empty()).then(|| sub.description.to_string());
        for &name in sub.names {
            out.push(Completion {
                label: name.to_string(),
                detail: doc.clone(),
                documentation: doc.clone(),
                kind: CompletionKind::Method,
                replacement_start,
                replacement_len,
            });
        }
    }
}

pub(super) fn push_suggestions(
    suggestions: &[SuggestionSpec],
    kind: CompletionKind,
    replacement_start: usize,
    replacement_len: usize,
    out: &mut Vec<Completion>,
) {
    for s in suggestions {
        let doc = (!s.description.is_empty()).then(|| s.description.to_string());
        out.push(Completion {
            label: s.name.to_string(),
            detail: doc.clone(),
            documentation: doc,
            kind,
            replacement_start,
            replacement_len,
        });
    }
}

/// Evaluates declarative command specs (`cd`, `git`, `npm`, `cargo`) for argument position.
pub fn complete_spec(parsed: &ParsedLine<'_>, cwd: Option<&Path>) -> Option<SpecResult> {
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
        "git" => Some(complete_git(parsed, cwd)),
        "npm" => Some(super::spec_npm::complete_npm(parsed, cwd)),
        "cargo" => Some(super::spec_cargo::complete_cargo(parsed, cwd)),
        _ => None,
    }
}

fn complete_git(parsed: &ParsedLine<'_>, cwd: Option<&Path>) -> SpecResult {
    let subcommand = parsed.args.iter().copied().find(|a| !a.starts_with('-'));

    let Some(sub) = subcommand else {
        let items = GIT_SUBCOMMANDS
            .iter()
            .map(|&(name, desc)| Completion {
                label: name.to_string(),
                detail: Some(desc.to_string()),
                documentation: Some(desc.to_string()),
                kind: CompletionKind::Method,
                replacement_start: parsed.replacement_start,
                replacement_len: parsed.replacement_len,
            })
            .collect();
        return SpecResult {
            items,
            show_files: false,
            show_directories: false,
            is_cd_command: false,
        };
    };

    let mut items = Vec::new();
    let flags: &[FlagSpec] = match sub {
        "checkout" => GIT_CHECKOUT_FLAGS,
        "switch" => GIT_SWITCH_FLAGS,
        "commit" => GIT_COMMIT_FLAGS,
        "push" => GIT_PUSH_FLAGS,
        "pull" => GIT_PULL_FLAGS,
        "branch" => GIT_BRANCH_FLAGS,
        _ => &[],
    };

    let wants_branches = matches!(
        sub,
        "checkout" | "switch" | "branch" | "merge" | "rebase" | "push" | "pull"
    );
    let wants_files = matches!(
        sub,
        "add" | "checkout" | "commit" | "diff" | "mv" | "restore" | "rm"
    );

    if parsed.current_token.starts_with('-') {
        push_flags(
            flags,
            &parsed.args,
            parsed.replacement_start,
            parsed.replacement_len,
            &mut items,
        );
        return SpecResult {
            items,
            show_files: false,
            show_directories: false,
            is_cd_command: false,
        };
    }

    if wants_branches && let Some(cwd) = cwd {
        for branch in read_local_git_branches(cwd) {
            items.push(Completion {
                label: branch,
                detail: None,
                documentation: None,
                kind: CompletionKind::Branch,
                replacement_start: parsed.replacement_start,
                replacement_len: parsed.replacement_len,
            });
        }
    }

    push_flags(
        flags,
        &parsed.args,
        parsed.replacement_start,
        parsed.replacement_len,
        &mut items,
    );

    SpecResult {
        items,
        show_files: wants_files,
        show_directories: wants_files,
        is_cd_command: false,
    }
}
