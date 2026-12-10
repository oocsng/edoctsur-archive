//! Tests for full Code-OSS `git` completion spec and dynamic git generators.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use super::git_generators::post_process_branches;
use super::{Completion, CompletionKind, CompletionRequest, complete};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "edoctsur_git_compl_{prefix}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git_cmd(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "Alice Dev")
        .env("GIT_AUTHOR_EMAIL", "alice@example.com")
        .env("GIT_COMMITTER_NAME", "Alice Dev")
        .env("GIT_COMMITTER_EMAIL", "alice@example.com")
        .output()
        .expect("git must be installed");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Generators run `git` from the request's PATH, so it must be the real one.
fn system_path() -> String {
    std::env::var("PATH").unwrap()
}

fn complete_git(line: &str, cwd: &Path, path_env: &str) -> Vec<Completion> {
    complete(&CompletionRequest {
        value: line,
        cursor: line.chars().count(),
        cwd: Some(cwd),
        path_env: Some(path_env),
        home: None,
        explicit: true,
    })
}

/// Builds a temp git repo exercising branches, remote-tracking refs, tags, stashes,
/// commits, aliases, remotes, config keys, staged, modified, and untracked files.
fn build_fixture_repo() -> TempDir {
    let root = TempDir::new("fixture");
    let bare = root.path().join("origin.git");
    let repo = root.path().join("repo");
    fs::create_dir_all(&bare).unwrap();
    fs::create_dir_all(&repo).unwrap();

    git_cmd(&bare, &["init", "--bare", "-b", "main"]);
    git_cmd(&repo, &["init", "-b", "main"]);
    git_cmd(&repo, &["config", "alias.co", "checkout"]);
    git_cmd(&repo, &["config", "alias.st", "status -sb"]);
    git_cmd(&repo, &["config", "custom.mykey", "myval"]);
    git_cmd(
        &repo,
        &["remote", "add", "origin", bare.to_str().unwrap()],
    );

    // First commit
    fs::write(repo.join("tracked.txt"), "v1\n").unwrap();
    fs::write(repo.join("staged.txt"), "s1\n").unwrap();
    git_cmd(&repo, &["add", "tracked.txt", "staged.txt"]);
    git_cmd(&repo, &["commit", "-m", "initial commit"]);

    // Second commit + branch + tag + push to origin
    git_cmd(&repo, &["checkout", "-b", "feature/ui"]);
    fs::write(repo.join("tracked.txt"), "v2\n").unwrap();
    git_cmd(&repo, &["add", "tracked.txt"]);
    git_cmd(&repo, &["commit", "-m", "add ui feature"]);
    git_cmd(&repo, &["tag", "v0.1.0"]);
    git_cmd(&repo, &["push", "origin", "main", "feature/ui"]);

    // Remote-only branch (`origin/remote-only`)
    git_cmd(&repo, &["checkout", "-b", "remote-only"]);
    git_cmd(&repo, &["push", "origin", "remote-only"]);
    git_cmd(&repo, &["checkout", "main"]);
    git_cmd(&repo, &["branch", "-D", "remote-only"]);

    // Stash entry
    fs::write(repo.join("tracked.txt"), "stashed change\n").unwrap();
    git_cmd(&repo, &["stash", "push", "-m", "wip-stash"]);

    // Working tree state: one staged, one modified unstaged, one untracked
    fs::write(repo.join("staged.txt"), "s2\n").unwrap();
    git_cmd(&repo, &["add", "staged.txt"]);
    fs::write(repo.join("tracked.txt"), "unstaged change\n").unwrap();
    fs::write(repo.join("untracked.txt"), "new file\n").unwrap();

    root
}

#[test]
fn git_all_generators_against_temp_repo() {
    let path_env = system_path();
    let fixture = build_fixture_repo();
    let repo = fixture.path().join("repo");

    // 1. Aliases (`gitGenerators.aliases`) on root `git `
    let root_items = complete_git("git ", &repo, &path_env);
    let co_alias = root_items
        .iter()
        .find(|c| c.label == "co")
        .expect("missing git alias `co`");
    assert_eq!(co_alias.detail.as_deref(), Some("Alias for 'checkout'"));
    assert!(root_items.iter().any(|c| c.label == "st"));

    // 2. Branches (`gitGenerators.remoteLocalBranches`) + tags (`gitGenerators.tags`) + `-` (`ScmBranch`) on `git checkout `
    let checkout_items = complete_git("git checkout ", &repo, &path_env);
    let main_branch = checkout_items
        .iter()
        .find(|c| c.label == "main" && c.kind == CompletionKind::Branch)
        .expect("missing main branch");
    assert!(
        main_branch
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("Alice Dev") && d.contains("initial commit")),
        "expected for-each-ref commit detail, got {:?}",
        main_branch.detail
    );
    assert!(
        checkout_items
            .iter()
            .any(|c| c.label == "feature/ui" && c.kind == CompletionKind::Branch)
    );
    assert!(
        checkout_items
            .iter()
            .any(|c| c.label == "origin/remote-only" && c.kind == CompletionKind::Branch),
        "missing remote-tracking branch in checkout"
    );
    assert!(
        checkout_items
            .iter()
            .any(|c| c.label == "-" && c.kind == CompletionKind::Branch),
        "missing `-` branch suggestion with ScmBranch kind"
    );
    assert!(
        checkout_items
            .iter()
            .any(|c| c.label == "v0.1.0" && c.kind == CompletionKind::Tag),
        "missing tag v0.1.0 with ScmTag kind"
    );

    // 3. Local branches (`gitGenerators.localBranches`) on `git switch `
    let switch_items = complete_git("git switch ", &repo, &path_env);
    assert!(
        switch_items
            .iter()
            .any(|c| c.label == "feature/ui" && c.kind == CompletionKind::Branch)
    );
    assert!(
        !switch_items
            .iter()
            .any(|c| c.label == "origin/remote-only"),
        "git switch uses localBranches, not remote-only"
    );

    // 4. Local or remote branches (`gitGenerators.localOrRemoteBranches`) on `git branch -d ` and `git branch -r -d `
    let del_local = complete_git("git branch -d ", &repo, &path_env);
    assert!(
        del_local
            .iter()
            .any(|c| c.label == "main" && c.kind == CompletionKind::Branch)
    );
    let del_remote = complete_git("git branch -r -d ", &repo, &path_env);
    assert!(
        del_remote
            .iter()
            .any(|c| c.label == "origin/remote-only" && c.kind == CompletionKind::Branch),
        "expected remote branch with -r, got {:?}",
        del_remote.iter().map(|c| &c.label).collect::<Vec<_>>()
    );

    // 5. Remotes (`gitGenerators.remotes`) on `git push ` and localBranches on `git push origin `
    let push_items = complete_git("git push ", &repo, &path_env);
    let origin = push_items
        .iter()
        .find(|c| c.label == "origin" && c.kind == CompletionKind::Remote)
        .expect("missing origin remote");
    assert_eq!(origin.detail.as_deref(), Some("Remote"));

    let push_branch = complete_git("git push origin ", &repo, &path_env);
    assert!(
        push_branch
            .iter()
            .any(|c| c.label == "feature/ui" && c.kind == CompletionKind::Branch)
    );

    // 6. Commits (`gitGenerators.commits`) on `git cherry-pick `
    let cp_items = complete_git("git cherry-pick ", &repo, &path_env);
    let commit = cp_items
        .iter()
        .find(|c| c.kind == CompletionKind::Commit)
        .expect("missing commit completion");
    assert!(
        commit.label.len() >= 7 && commit.label.chars().all(|ch| ch.is_ascii_hexdigit()),
        "expected commit hash label, got {:?}",
        commit.label
    );
    assert_eq!(commit.detail.as_deref(), Some("initial commit"));

    // 7. Revs (`gitGenerators.revs`) on `git bisect bad `
    let rev_items = complete_git("git bisect bad ", &repo, &path_env);
    assert!(
        rev_items.iter().any(|c| c.kind == CompletionKind::Commit),
        "missing rev commit items"
    );

    // 8. Stashes (`gitGenerators.stashes`) on `git stash pop `
    let stash_items = complete_git("git stash pop ", &repo, &path_env);
    let stash = stash_items
        .iter()
        .find(|c| c.kind == CompletionKind::Stash)
        .expect("missing stash completion");
    assert!(
        stash.label.contains("wip-stash"),
        "expected stash message in label, got {:?}",
        stash.label
    );

    // 9. Files for staging (`gitGenerators.files_for_staging`) on `git add `
    let add_items = complete_git("git add ", &repo, &path_env);
    assert!(
        add_items
            .iter()
            .any(|c| c.label == "untracked.txt"
                && c.kind == CompletionKind::File
                && c.detail.as_deref() == Some("Changed file")),
        "missing untracked.txt in git add"
    );
    assert!(
        add_items
            .iter()
            .any(|c| c.label == "tracked.txt" && c.kind == CompletionKind::File)
    );
    // Already-entered file is filtered out (`git.ts:435-445`).
    let add_filtered = complete_git("git add untracked.txt ", &repo, &path_env);
    assert!(
        !add_filtered
            .iter()
            .any(|c| c.label == "untracked.txt" && c.detail.as_deref() == Some("Changed file")),
        "already-entered file should be filtered by files_for_staging"
    );

    // 10. Changed tracked files (`gitGenerators.getChangedTrackedFiles`) on `git diff ` and `git diff --staged `
    let diff_items = complete_git("git diff ", &repo, &path_env);
    assert!(
        diff_items.iter().any(|c| c.label == "tracked.txt"
            && c.kind == CompletionKind::File
            && c.detail.as_deref() == Some("Changed tracked files")),
        "missing tracked.txt in git diff"
    );
    let diff_staged = complete_git("git diff --staged ", &repo, &path_env);
    assert!(
        diff_staged.iter().any(|c| c.label == "staged.txt"
            && c.kind == CompletionKind::File
            && c.detail.as_deref() == Some("Changed tracked files")),
        "missing staged.txt in git diff --staged"
    );

    // 11. Treeish staged files (`gitGenerators.treeish`) on `git reset `
    let reset_items = complete_git("git reset ", &repo, &path_env);
    assert!(
        reset_items.iter().any(|c| c.label == "staged.txt"
            && c.kind == CompletionKind::File
            && c.detail.as_deref() == Some("Staged file")),
        "missing staged.txt from treeish in git reset"
    );

    // 12. Config keys (`gitGenerators.configKeys` + static `configSuggestions`) on `git config `
    let cfg_items = complete_git("git config ", &repo, &path_env);
    assert!(
        cfg_items.iter().any(|c| c.label == "alias.co"),
        "missing dynamic alias.co config key"
    );
    assert!(
        cfg_items.iter().any(|c| c.label == "custom.mykey"),
        "missing dynamic custom.mykey config key"
    );
    assert!(
        cfg_items.iter().any(|c| c.label == "user.name"),
        "missing static config suggestion user.name"
    );
}

#[test]
fn git_subcommand_and_option_coverage_spot_checks() {
    let path_env = system_path();
    let dir = TempDir::new("spot");

    // Full Code-OSS git.ts subcommands (far beyond the old 32-entry hand list).
    let subs = complete_git("git ", dir.path(), &path_env);
    let method_count = subs
        .iter()
        .filter(|c| c.kind == CompletionKind::Method)
        .count();
    assert!(
        method_count >= 39,
        "expected full Code-OSS git subcommand set (>=39), got {method_count}"
    );
    for expected in [
        "add", "apply", "archive", "bisect", "blame", "branch", "checkout", "cherry-pick", "clean",
        "clone", "commit", "config", "daemon", "diff", "fetch", "grep", "init", "log", "ls-remote",
        "merge", "mergetool", "mv", "pull", "push", "rebase", "reflog", "remote", "reset",
        "restore", "revert", "rm", "show", "stage", "stash", "status", "submodule", "switch",
        "tag", "worktree",
    ] {
        assert!(
            subs.iter().any(|c| c.label == expected && c.kind == CompletionKind::Method),
            "missing git subcommand `{expected}`"
        );
    }

    // Nested subcommands (e.g. `git stash `, `git remote `, `git worktree `, `git submodule `)
    let stash_subs = complete_git("git stash ", dir.path(), &path_env);
    for sub in ["push", "pop", "apply", "drop", "list", "show", "clear", "branch"] {
        assert!(
            stash_subs.iter().any(|c| c.label == sub && c.kind == CompletionKind::Method),
            "missing `git stash {sub}`"
        );
    }

    let remote_subs = complete_git("git remote ", dir.path(), &path_env);
    for sub in ["add", "rename", "remove", "set-url", "prune", "show"] {
        assert!(
            remote_subs.iter().any(|c| c.label == sub && c.kind == CompletionKind::Method),
            "missing `git remote {sub}`"
        );
    }

    // Option coverage & formatting (`<arg>` detail, `Option` vs `Flag` kind)
    let log_opts = complete_git("git log -", dir.path(), &path_env);
    let follow = log_opts
        .iter()
        .find(|c| c.label == "--follow")
        .expect("missing git log --follow");
    assert_eq!(follow.kind, CompletionKind::Option);
    assert_eq!(follow.detail.as_deref(), Some(" <file>"));

    let oneline = log_opts
        .iter()
        .find(|c| c.label == "--oneline")
        .expect("missing git log --oneline");
    assert_eq!(oneline.kind, CompletionKind::Flag);
}

#[test]
fn git_alias_completes_inside_expanded_subcommand() {
    let path_env = system_path();
    let fixture = build_fixture_repo();
    let repo = fixture.path().join("repo");
    git_cmd(&repo, &["config", "alias.again", "co"]);
    git_cmd(&repo, &["config", "alias.ds", "diff --staged"]);
    git_cmd(&repo, &["config", "alias.lg", "log --pretty='%h %s'"]);
    let has = |line: &str, label: &str| {
        complete_git(line, &repo, &path_env)
            .iter()
            .any(|c| c.label == label)
    };

    assert!(has("git co ", "feature/ui"));
    assert!(has("git again ", "feature/ui"), "alias of an alias");
    assert!(has("git st -", "--porcelain"), "options of `status`");
    // Generators see the expanded line: `--staged` comes from the alias.
    assert!(has("git ds ", "staged.txt"));
    assert!(!has("git ds ", "tracked.txt"));
    assert!(has("git lg --", "--oneline"), "quoted alias value");
    // Not an alias: nothing is expanded.
    assert!(!has("git nope ", "feature/ui"));
}

/// Unit tests ported directly from Code-OSS `git-branch.test.ts:11-89`.
#[test]
fn post_process_branches_matches_code_oss() {
    let input = "main|John Doe|abc1234|Fix response codeblock in debug view|2 days ago\n\
                 feature/test|Jane Smith|def5678|Add new feature|1 week ago";
    let res = post_process_branches(input, true);
    assert_eq!(res.len(), 2);
    assert_eq!(res[0].0, "main");
    assert_eq!(
        res[0].1,
        "2 days ago \u{2022} John Doe \u{2022} abc1234 \u{2022} Fix response codeblock in debug view"
    );
    assert_eq!(res[1].0, "feature/test");

    let remote_input = "remotes/origin/main|John Doe|abc1234|Fix bug|2 days ago\n\
                        remotes/origin/feature|Jane Smith|def5678|Add feature|1 week ago";
    let remote_res = post_process_branches(remote_input, true);
    assert_eq!(remote_res[0].0, "main");
    assert_eq!(remote_res[1].0, "feature");

    let head_input = "main|John Doe|abc1234|Fix bug|2 days ago\n\
                      HEAD -> main|John Doe|abc1234|Fix bug|2 days ago";
    assert_eq!(post_process_branches(head_input, true).len(), 1);

    assert!(post_process_branches("", true).is_empty());
    assert!(post_process_branches("fatal: not a git repository", true).is_empty());

    let dup_input = "main|John Doe|abc1234|Fix bug|2 days ago\n\
                     main|John Doe|abc1234|Fix bug|2 days ago";
    assert_eq!(post_process_branches(dup_input, true).len(), 1);
}
