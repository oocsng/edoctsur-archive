use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("edoctsur_term_comp_{prefix}_{pid}_{id}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn req<'a>(value: &'a str, cwd: Option<&'a Path>) -> CompletionRequest<'a> {
    CompletionRequest {
        value,
        cursor: value.chars().count(),
        cwd,
        path_env: None,
        home: None,
        explicit: true,
    }
}

fn req_with_path<'a>(
    value: &'a str,
    cwd: Option<&'a Path>,
    path_env: &'a str,
) -> CompletionRequest<'a> {
    CompletionRequest {
        value,
        cursor: value.chars().count(),
        cwd,
        path_env: Some(path_env),
        home: None,
        explicit: true,
    }
}

fn fake_path_dir(prefix: &str, executables: &[&str]) -> (TempDir, String) {
    let dir = TempDir::new(prefix);
    for exe in executables {
        fs::write(dir.path().join(exe), b"").unwrap();
    }
    let path_str = dir.path().to_string_lossy().into_owned();
    (dir, path_str)
}

#[test]
fn command_position_after_reset_operators() {
    let dir = TempDir::new("reset_ops");
    let bin = dir.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("grep.exe"), b"").unwrap();
    let path_str = bin.to_string_lossy().to_string();

    for cmd in [
        "echo hi | gr",
        "true && gr",
        "false || gr",
        "echo a; gr",
        "echo a > out && gr",
    ] {
        let r = CompletionRequest {
            value: cmd,
            cursor: cmd.chars().count(),
            cwd: Some(dir.path()),
            path_env: Some(&path_str),
            home: None,
            explicit: true,
        };
        let items = complete(&r);
        let grep = items
            .iter()
            .find(|c| c.label == "grep.exe")
            .unwrap_or_else(|| panic!("expected grep.exe for `{cmd}`"));
        assert_eq!(grep.kind, CompletionKind::Method);
        assert_eq!(grep.replacement_start, cmd.chars().count() - 2);
        assert_eq!(grep.replacement_len, 2);
    }
}

#[test]
fn replacement_range_tracks_token_under_cursor_including_unicode() {
    let dir = TempDir::new("repl_range");
    fs::create_dir_all(dir.path().join("alpha")).unwrap();

    // Non-ASCII prefix before space ensures char indices (not byte indices) are used.
    let value = "cd café al";
    let r = req(value, Some(dir.path()));
    let items = complete(&r);
    let alpha = items
        .iter()
        .find(|c| c.label == "./alpha/")
        .expect("expected ./alpha/");
    // "cd café " is 8 chars (c, d, ' ', c, a, f, é, ' '); "al" is 2 chars.
    assert_eq!(alpha.replacement_start, 8);
    assert_eq!(alpha.replacement_len, 2);
}

#[test]
fn relative_nested_parent_and_tilde_filesystem_completions() {
    let dir = TempDir::new("fs_rel");
    fs::create_dir_all(dir.path().join("src").join("nested")).unwrap();
    fs::write(dir.path().join("src").join("main.rs"), b"").unwrap();
    fs::write(dir.path().join("readme.md"), b"").unwrap();

    // Root relative in argument position: `.`, `./src/`, `./readme.md`, `../`, `~`
    let items = complete(&req("cat ", Some(dir.path())));
    let labels: Vec<&str> = items.iter().map(|c| c.label.as_str()).collect();
    assert!(labels.contains(&"."), "missing `.` in {labels:?}");
    assert!(labels.contains(&"./src/"), "missing `./src/` in {labels:?}");
    assert!(
        labels.contains(&"./readme.md"),
        "missing `./readme.md` in {labels:?}"
    );
    assert!(labels.contains(&"../"), "missing `../` in {labels:?}");
    assert!(labels.contains(&"~"), "missing `~` in {labels:?}");

    // Nested `./src/`
    let nested = complete(&req("cat ./src/", Some(dir.path())));
    let nested_labels: Vec<&str> = nested.iter().map(|c| c.label.as_str()).collect();
    assert!(
        nested_labels.contains(&"./src/nested/"),
        "missing `./src/nested/` in {nested_labels:?}"
    );
    assert!(
        nested_labels.contains(&"./src/main.rs"),
        "missing `./src/main.rs` in {nested_labels:?}"
    );
    assert!(
        nested_labels.contains(&"./src/../"),
        "missing `./src/../` in {nested_labels:?}"
    );
    assert!(
        !nested_labels.contains(&"~"),
        "`~` should not appear once slash is typed: {nested_labels:?}"
    );
}

#[test]
fn tilde_home_resolution() {
    let home = TempDir::new("home");
    let cwd = TempDir::new("cwd");
    fs::create_dir_all(home.path().join("projects")).unwrap();
    fs::write(home.path().join(".bashrc"), b"").unwrap();

    let r = CompletionRequest {
        value: "cat ~/",
        cursor: 6,
        cwd: Some(cwd.path()),
        path_env: None,
        home: Some(home.path()),
        explicit: true,
    };
    let items = complete(&r);
    let labels: Vec<&str> = items.iter().map(|c| c.label.as_str()).collect();
    assert!(
        labels.contains(&"~/projects/"),
        "missing ~/projects/ in {labels:?}"
    );
    assert!(
        labels.contains(&"~/.bashrc"),
        "missing ~/.bashrc in {labels:?}"
    );
}

#[test]
fn git_bash_absolute_path_and_windows_drive_path() {
    let dir = TempDir::new("abs_path");
    fs::create_dir_all(dir.path().join("sub")).unwrap();
    fs::write(dir.path().join("file.txt"), b"").unwrap();

    let win_str = dir.path().to_string_lossy().replace('\\', "/");
    // Convert e.g. C:/Users/... -> /c/Users/...
    let mut chars = win_str.chars();
    let drive = chars.next().unwrap().to_ascii_lowercase();
    assert_eq!(chars.next(), Some(':'));
    let rest: String = chars.collect();
    let git_bash_path = format!("/{drive}{rest}/");

    let value_gb = format!("cat {git_bash_path}");
    let items_gb = complete(&req(&value_gb, Some(dir.path())));
    let labels_gb: Vec<&str> = items_gb.iter().map(|c| c.label.as_str()).collect();
    assert!(
        labels_gb.contains(&format!("{git_bash_path}sub/").as_str()),
        "missing Git Bash abs folder in {labels_gb:?}"
    );
    assert!(
        labels_gb.contains(&format!("{git_bash_path}file.txt").as_str()),
        "missing Git Bash abs file in {labels_gb:?}"
    );

    let value_win = format!("cat {win_str}/");
    let items_win = complete(&req(&value_win, Some(dir.path())));
    let labels_win: Vec<&str> = items_win.iter().map(|c| c.label.as_str()).collect();
    assert!(
        labels_win.contains(&format!("{win_str}/sub/").as_str()),
        "missing C:/ abs folder in {labels_win:?}"
    );
}

#[test]
fn bash_metacharacter_escaping_in_file_labels() {
    let dir = TempDir::new("escape");
    fs::write(dir.path().join("a[1](2).txt"), b"").unwrap();

    let items = complete(&req("cat ", Some(dir.path())));
    let labels: Vec<&str> = items.iter().map(|c| c.label.as_str()).collect();
    assert!(
        labels.contains(&r"./a\[1\]\(2\).txt"),
        "expected escaped label in {labels:?}"
    );
}

#[test]
fn path_executables_filter_13_windows_extensions() {
    let dir = TempDir::new("path_ext");
    for name in [
        "tool.exe",
        "run.bat",
        "go.cmd",
        "old.com",
        "inst.msi",
        "scr.ps1",
        "vb.vbs",
        "app.js",
        "lib.jar",
        "py.py",
        "rb.rb",
        "pl.pl",
        "sh.sh",
        // Non-executables that must be excluded:
        "notes.txt",
        "lib.dll",
        "main.rs",
    ] {
        fs::write(dir.path().join(name), b"").unwrap();
    }

    let path_str = dir.path().to_string_lossy().to_string();
    let r = CompletionRequest {
        value: "",
        cursor: 0,
        cwd: None,
        path_env: Some(&path_str),
        home: None,
        explicit: true,
    };
    let items = complete(&r);
    let labels: Vec<&str> = items.iter().map(|c| c.label.as_str()).collect();

    for expected in [
        "tool.exe", "run.bat", "go.cmd", "old.com", "inst.msi", "scr.ps1", "vb.vbs", "app.js",
        "lib.jar", "py.py", "rb.rb", "pl.pl", "sh.sh",
    ] {
        assert!(labels.contains(&expected), "missing {expected} in {labels:?}");
    }
    for excluded in ["notes.txt", "lib.dll", "main.rs"] {
        assert!(
            !labels.contains(&excluded),
            "should exclude {excluded} in {labels:?}"
        );
    }
}

#[test]
fn bash_builtins_present_with_descriptions_and_before_path() {
    let dir = TempDir::new("builtins");
    fs::write(dir.path().join("zzz_custom.exe"), b"").unwrap();
    let path_str = dir.path().to_string_lossy().to_string();

    let r = CompletionRequest {
        value: "",
        cursor: 0,
        cwd: None,
        path_env: Some(&path_str),
        home: None,
        explicit: true,
    };
    let items = complete(&r);

    let cd_idx = items
        .iter()
        .position(|c| c.label == "cd" && c.kind == CompletionKind::Method)
        .expect("missing builtin `cd`");
    assert!(
        items[cd_idx].detail.is_some() || items[cd_idx].documentation.is_some(),
        "builtin `cd` must have description"
    );
    let dot = items
        .iter()
        .find(|c| c.label == "." && c.kind == CompletionKind::Method)
        .expect("missing builtin `.`");
    assert!(dot.detail.is_some());

    let path_idx = items
        .iter()
        .position(|c| c.label == "zzz_custom.exe")
        .expect("missing PATH executable");
    assert!(
        cd_idx < path_idx,
        "builtins should be ordered before PATH executables"
    );
}

#[test]
fn cd_spec_suggests_folders_only() {
    let dir = TempDir::new("cd_folders");
    fs::create_dir_all(dir.path().join("folder_a")).unwrap();
    fs::write(dir.path().join("file_b.txt"), b"").unwrap();

    let items = complete(&req("cd ", Some(dir.path())));
    let labels: Vec<&str> = items.iter().map(|c| c.label.as_str()).collect();
    assert!(
        labels.contains(&"./folder_a/"),
        "missing ./folder_a/ in {labels:?}"
    );
    assert!(
        !labels.contains(&"./file_b.txt"),
        "cd must not suggest files: {labels:?}"
    );
    let dash = items
        .iter()
        .find(|c| c.label == "-")
        .expect("cd must suggest `-` previous-directory entry");
    assert_eq!(dash.kind, CompletionKind::Argument);
    assert_eq!(dash.detail.as_deref(), Some("Switch to the last used folder"));
    assert_eq!(
        dash.documentation.as_deref(),
        Some("Switch to the last used folder")
    );
    assert!(items.iter().all(|c| !matches!(
        c.kind,
        CompletionKind::File | CompletionKind::SymbolicLinkFile
    )));
}

#[test]
fn git_subcommands_flags_and_branches_from_temp_repo() {
    // Generators run `git` from the request's PATH, so it must be the real one.
    let path_str = std::env::var("PATH").unwrap();
    let dir = TempDir::new("git_repo");
    let run = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.com")
            .output()
            .expect("git must be installed");
        assert!(status.status.success(), "git {args:?} failed");
    };
    run(&["init", "-b", "main"]);
    fs::write(dir.path().join("README.md"), "hello\n").unwrap();
    run(&["add", "README.md"]);
    run(&["commit", "-m", "init"]);
    run(&["branch", "feat/login"]);
    run(&["branch", "release/1.0"]);
    run(&["tag", "v1.0.0"]);

    let sub = dir.path().join("subdir");
    fs::create_dir_all(&sub).unwrap();

    // 1. Subcommands (`git ch`)
    let subs = complete(&req_with_path("git ch", Some(dir.path()), &path_str));
    let checkout = subs
        .iter()
        .find(|c| c.label == "checkout")
        .expect("missing git checkout");
    assert_eq!(checkout.kind, CompletionKind::Method);
    assert!(checkout.documentation.is_some() || checkout.detail.is_some());
    assert_eq!(checkout.replacement_start, 4);
    assert_eq!(checkout.replacement_len, 2);
    assert!(subs.iter().any(|c| c.label == "cherry-pick"));

    // 2. Flags (`git checkout -`, `git switch -`, `git commit -`, `git push -`, `git pull -`, `git branch -`)
    let co_flags = complete(&req_with_path("git checkout -", Some(dir.path()), &path_str));
    assert!(
        co_flags.iter().any(|c| c.label == "-b"),
        "missing -b in git checkout flags"
    );
    assert!(
        co_flags
            .iter()
            .any(|c| c.label == "-q" || c.label == "--quiet"),
        "missing quiet flag in git checkout"
    );

    for (cmd, expected_flag) in [
        ("git switch -", "-c"),
        ("git commit -", "-m"),
        ("git push -", "--force"),
        ("git pull -", "--rebase"),
        ("git branch -", "-d"),
    ] {
        let flags = complete(&req_with_path(cmd, Some(dir.path()), &path_str));
        assert!(
            flags.iter().any(|c| c.label == expected_flag),
            "missing {expected_flag} for `{cmd}`"
        );
    }

    // 3. Branches read from `.git/refs/heads` + `.git/packed-refs` (even from a nested subdir!)
    let branches = complete(&req_with_path("git checkout ", Some(&sub), &path_str));
    let branch_labels: Vec<&str> = branches
        .iter()
        .filter(|c| c.kind == CompletionKind::Branch)
        .map(|c| c.label.as_str())
        .collect();
    assert!(branch_labels.contains(&"main"), "missing main in {branch_labels:?}");
    assert!(
        branch_labels.contains(&"feat/login"),
        "missing feat/login in {branch_labels:?}"
    );
    assert!(
        branch_labels.contains(&"release/1.0"),
        "missing packed-refs branch release/1.0 in {branch_labels:?}"
    );
    assert!(
        !branch_labels.contains(&"v1.0.0"),
        "tags must not be listed as branches: {branch_labels:?}"
    );

    // 4. Already-used flags are excluded
    let co_used = complete(&req_with_path(
        "git checkout -b new -",
        Some(dir.path()),
        &path_str,
    ));
    assert!(
        !co_used.iter().any(|c| c.label == "-b"),
        "-b was already passed and should not be suggested again"
    );
}

#[test]
fn cdpath_suggests_git_bash_absolute_folders_for_cd() {
    let cwd = TempDir::new("cdpath_cwd");
    let cdroot = TempDir::new("cdpath_root");
    fs::create_dir_all(cdroot.path().join("my_project")).unwrap();
    fs::write(cdroot.path().join("not_a_dir.txt"), b"").unwrap();

    let cdroot_gb = super::fs::windows_to_git_bash_path(&cdroot.path().to_string_lossy());
    let items = super::fs::resolve_resources(
        super::fs::ResourceOptions {
            cwd: Some(cwd.path()),
            home: None,
            cdpath: Some(&cdroot_gb),
            show_files: false,
            show_directories: true,
            is_cd_command: true,
        },
        "",
        3,
        0,
    );
    let expected_label = format!("{cdroot_gb}/my_project/");
    let found = items
        .iter()
        .find(|c| c.label == expected_label)
        .unwrap_or_else(|| panic!("expected CDPATH entry `{expected_label}` in {items:?}"));
    assert_eq!(found.kind, CompletionKind::Folder);
    assert_eq!(found.detail.as_deref(), Some("CDPATH"));
    assert!(
        !items.iter().any(|c| c.label.contains("not_a_dir.txt")),
        "CDPATH must only suggest directories"
    );
}

#[test]
fn git_bash_path_conversion_helpers() {
    assert_eq!(super::fs::git_bash_to_windows_path("/", Some("C:")), r"C:\");
    assert_eq!(
        super::fs::git_bash_to_windows_path("/c/", Some("C:")),
        r"C:\"
    );
    assert_eq!(
        super::fs::git_bash_to_windows_path("/d/work/repo", Some("C:")),
        r"D:\work\repo"
    );
    assert_eq!(
        super::fs::windows_to_git_bash_path(r"C:\Users\dev\repo"),
        "/c/Users/dev/repo"
    );
}

#[test]
fn path_extension_overrides_and_directory_cache() {
    use std::collections::HashMap;

    let mut overrides = HashMap::new();
    overrides.insert("exe".to_string(), false);
    overrides.insert(".custom".to_string(), true);

    assert!(!path_exec::is_windows_executable("a.exe", Some(&overrides)));
    assert!(path_exec::is_windows_executable(
        "a.custom",
        Some(&overrides)
    ));
    assert!(path_exec::is_windows_executable("a.cmd", Some(&overrides)));

    // Verify cached PATH scan returns executables consistently
    let dir = TempDir::new("path_cache");
    fs::write(dir.path().join("first.exe"), b"").unwrap();
    let path_str = dir.path().to_string_lossy().to_string();
    let r = CompletionRequest {
        value: "",
        cursor: 0,
        cwd: None,
        path_env: Some(&path_str),
        home: None,
        explicit: true,
    };
    let first = complete(&r);
    let second = complete(&r);
    assert!(first.iter().any(|c| c.label == "first.exe"));
    assert_eq!(first, second);
}

#[test]
fn git_worktree_resolves_branches() {
    let path_str = std::env::var("PATH").unwrap();
    let root = TempDir::new("git_wt");
    let main_repo = root.path().join("main");
    fs::create_dir_all(&main_repo).unwrap();
    let run = |dir: &Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.com")
            .output()
            .expect("git must be installed");
        assert!(out.status.success(), "git {args:?} failed");
    };
    run(&main_repo, &["init", "-b", "main"]);
    fs::write(main_repo.join("a.txt"), "a\n").unwrap();
    run(&main_repo, &["add", "a.txt"]);
    run(&main_repo, &["commit", "-m", "init"]);
    let wt_dir = root.path().join("wt1");
    run(&main_repo, &["worktree", "add", "-b", "develop", wt_dir.to_str().unwrap()]);

    let items = complete(&req_with_path("git checkout ", Some(&wt_dir), &path_str));
    let branches: Vec<&str> = items
        .iter()
        .filter(|c| c.kind == CompletionKind::Branch)
        .map(|c| c.label.as_str())
        .collect();
    assert!(branches.contains(&"develop"), "missing develop in {branches:?}");
    assert!(branches.contains(&"main"), "missing main in {branches:?}");
}

#[cfg(windows)]
#[test]
fn symlink_detail_shows_target_when_symlinks_allowed() {
    let dir = TempDir::new("symlink");
    let target = dir.path().join("real.txt");
    fs::write(&target, b"hello").unwrap();
    let link = dir.path().join("link.txt");
    if std::os::windows::fs::symlink_file(&target, &link).is_err() {
        // Unprivileged Windows without Developer Mode cannot create symlinks.
        return;
    }

    let items = complete(&req("cat ", Some(dir.path())));
    let sym = items
        .iter()
        .find(|c| c.label == "./link.txt")
        .expect("missing symlink ./link.txt");
    assert_eq!(sym.kind, CompletionKind::SymbolicLinkFile);
    let detail = sym.detail.as_deref().unwrap_or("");
    assert!(
        detail.contains(" -> "),
        "expected `path -> target` in symlink detail, got `{detail}`"
    );
}

#[test]
fn npm_spec_subcommands_scripts_flags_and_cmd_ext() {
    let (_bin, path_str) = fake_path_dir("npm_bin", &["npm.cmd"]);
    let dir = TempDir::new("npm_spec");
    fs::write(
        dir.path().join("package.json"),
        r#"{
  "name": "demo",
  "scripts": {
    "build": "tsc -b",
    "dev": "vite",
    "lint": "eslint ."
  },
  "fig": {
    "dev": { "description": "Start dev server" }
  },
  "dependencies": {
    "react": "^18.0.0"
  },
  "devDependencies": {
    "vitest": "^1.0.0"
  },
  "workspaces": ["packages/web", "packages/cli"]
}"#,
    )
    .unwrap();
    let sub = dir.path().join("packages").join("web");
    fs::create_dir_all(&sub).unwrap();

    // 1. Top-level subcommands include install / run / test with Code-OSS descriptions.
    let top = complete(&req_with_path("npm ", Some(dir.path()), &path_str));
    for (label, expected_desc) in [
        ("install", "Install a package and its dependencies"),
        ("run", "Run arbitrary package scripts"),
        ("test", "Test a package"),
    ] {
        let item = top
            .iter()
            .find(|c| c.label == label)
            .unwrap_or_else(|| panic!("missing npm subcommand `{label}`"));
        assert_eq!(item.kind, CompletionKind::Method);
        assert_eq!(item.detail.as_deref(), Some(expected_desc));
        assert_eq!(item.documentation.as_deref(), Some(expected_desc));
    }

    // 2. `npm run ` lists package.json scripts from cwd and nested subdirs, plus `npm.cmd`.
    for cmd in ["npm run ", "npm.cmd run "] {
        let scripts = complete(&req_with_path(cmd, Some(&sub), &path_str));
        let build = scripts
            .iter()
            .find(|c| c.label == "build")
            .unwrap_or_else(|| panic!("missing script `build` for `{cmd}`"));
        assert_eq!(build.kind, CompletionKind::Argument);
        assert_eq!(build.detail.as_deref(), Some("tsc -b"));

        let dev = scripts
            .iter()
            .find(|c| c.label == "dev")
            .expect("missing script `dev`");
        assert_eq!(dev.detail.as_deref(), Some("Start dev server"));
        assert!(scripts.iter().any(|c| c.label == "lint"));
    }

    // 3. `npm install --` lists flags and excludes already-used flags.
    let flags = complete(&req_with_path("npm install --", Some(dir.path()), &path_str));
    let save_dev = flags
        .iter()
        .find(|c| c.label == "--save-dev")
        .expect("missing --save-dev in `npm install --`");
    assert_eq!(save_dev.kind, CompletionKind::Flag);
    assert_eq!(
        save_dev.documentation.as_deref(),
        Some("Package will appear in your `devDependencies`")
    );
    let registry = flags
        .iter()
        .find(|c| c.label == "--registry")
        .expect("missing --registry in `npm install --`");
    assert_eq!(registry.kind, CompletionKind::Option);
    assert_eq!(registry.detail.as_deref(), Some(" <registry>"));

    let used = complete(&req_with_path(
        "npm install --save-dev --",
        Some(dir.path()),
        &path_str,
    ));
    assert!(!used.iter().any(|c| c.label == "--save-dev" || c.label == "-D"));

    // 4. Option values (`--omit`), workspaces (`-w`), local deps (`uninstall`), nested (`config`).
    let omit_vals = complete(&req_with_path(
        "npm install --omit ",
        Some(dir.path()),
        &path_str,
    ));
    assert!(omit_vals.iter().any(|c| c.label == "dev" && c.kind == CompletionKind::OptionValue));
    assert!(omit_vals.iter().any(|c| c.label == "optional"));
    assert!(omit_vals.iter().any(|c| c.label == "peer"));

    let ws_vals = complete(&req_with_path("npm run -w ", Some(dir.path()), &path_str));
    assert!(ws_vals.iter().any(|c| c.label == "packages/web" && c.kind == CompletionKind::OptionValue));

    let deps = complete(&req_with_path(
        "npm uninstall ",
        Some(dir.path()),
        &path_str,
    ));
    assert!(deps.iter().any(|c| c.label == "react" && c.detail.as_deref() == Some("dependency")));
    // Upstream merges every group into `dependencies` before labelling (`npm.ts:176-186`).
    assert!(deps.iter().any(|c| c.label == "vitest" && c.detail.as_deref() == Some("dependency")));

    let cfg_subs = complete(&req_with_path("npm config ", Some(dir.path()), &path_str));
    assert!(cfg_subs.iter().any(|c| c.label == "list" && c.kind == CompletionKind::Method));
    assert!(cfg_subs.iter().any(|c| c.label == "set" && c.kind == CompletionKind::Method));
}

#[test]
fn cargo_spec_subcommands_flags_values_and_exe_ext() {
    let (_bin, path_str) = fake_path_dir("cargo_bin", &["cargo.exe"]);
    // 1. Top-level subcommands include build / run / test / check with Code-OSS descriptions.
    let top = complete(&req_with_path("cargo ", None, &path_str));
    for (label, expected_desc) in [
        ("build", "Compile a local package and all of its dependencies"),
        ("run", "Run a binary or example of the local package"),
        (
            "test",
            "Execute all unit and integration tests and build examples of a local package",
        ),
        (
            "check",
            "Check a local package and all of its dependencies for errors",
        ),
    ] {
        let item = top
            .iter()
            .find(|c| c.label == label)
            .unwrap_or_else(|| panic!("missing cargo subcommand `{label}`"));
        assert_eq!(item.kind, CompletionKind::Method);
        assert_eq!(item.detail.as_deref(), Some(expected_desc));
        assert_eq!(item.documentation.as_deref(), Some(expected_desc));
    }

    // 2. `cargo build --`, alias `cargo b --`, and `cargo.exe build --` list `--release`.
    for cmd in ["cargo build --", "cargo b --", "cargo.exe build --"] {
        let flags = complete(&req_with_path(cmd, None, &path_str));
        let release = flags
            .iter()
            .find(|c| c.label == "--release")
            .unwrap_or_else(|| panic!("missing --release for `{cmd}`"));
        assert_eq!(release.kind, CompletionKind::Flag);
        assert_eq!(
            release.documentation.as_deref(),
            Some("Build artifacts in release mode, with optimizations")
        );
        let target = flags
            .iter()
            .find(|c| c.label == "--target")
            .expect("missing --target");
        assert_eq!(target.kind, CompletionKind::Option);
        assert_eq!(target.detail.as_deref(), Some(" <target>"));
    }

    // 3. Non-repeatable flags are excluded after use, repeatable flags stay available.
    let used = complete(&req_with_path("cargo build --release -v --", None, &path_str));
    assert!(!used.iter().any(|c| c.label == "--release" || c.label == "-r"));
    assert!(used.iter().any(|c| c.label == "--verbose"));

    // 4. Option values (`--color`, `--edition`, `--config`) and top-level options (`cargo -`).
    let colors = complete(&req_with_path("cargo build --color ", None, &path_str));
    assert!(colors.iter().any(|c| c.label == "always" && c.kind == CompletionKind::OptionValue));
    assert!(colors.iter().any(|c| c.label == "auto"));
    assert!(colors.iter().any(|c| c.label == "never"));

    let editions = complete(&req_with_path("cargo init --edition ", None, &path_str));
    let e2021 = editions
        .iter()
        .find(|c| c.label == "2021")
        .expect("missing 2021 edition");
    assert_eq!(e2021.kind, CompletionKind::OptionValue);
    assert_eq!(e2021.detail.as_deref(), Some("2021 edition"));

    let cfg = complete(&req_with_path("cargo build --config ", None, &path_str));
    assert!(cfg.iter().any(|c| c.label == "build.jobs" && c.kind == CompletionKind::OptionValue));

    let top_flags = complete(&req_with_path("cargo -", None, &path_str));
    assert!(top_flags.iter().any(|c| c.label == "--version" && c.kind == CompletionKind::Flag));
    assert!(top_flags.iter().any(|c| c.label == "--list" && c.kind == CompletionKind::Flag));
}

#[test]
fn docker_ls_ssh_and_load_spec_and_aliases() {
    let (_bin, path_str) = fake_path_dir(
        "specs_bin",
        &[
            "docker.exe",
            "ls.exe",
            "ssh.exe",
            "npm.cmd",
            "sudo.exe",
            "pnpm.cmd",
        ],
    );

    // 1. `docker ` top-level subcommands
    let docker_top = complete(&req_with_path("docker ", None, &path_str));
    for sub in ["build", "run", "ps", "compose", "exec"] {
        let item = docker_top
            .iter()
            .find(|c| c.label == sub)
            .unwrap_or_else(|| panic!("missing docker subcommand `{sub}`"));
        assert_eq!(item.kind, CompletionKind::Method);
        assert!(item.detail.is_some());
    }

    // 2. `loadSpec`: `docker compose` delegates to `docker-compose.json`
    let compose_subs = complete(&req_with_path("docker compose ", None, &path_str));
    for sub in ["up", "down", "build", "logs", "ps"] {
        assert!(
            compose_subs
                .iter()
                .any(|c| c.label == sub && c.kind == CompletionKind::Method),
            "missing `docker compose {sub}` via loadSpec"
        );
    }
    let compose_up_flags = complete(&req_with_path("docker compose up --", None, &path_str));
    assert!(
        compose_up_flags
            .iter()
            .any(|c| c.label == "--detach" && c.kind == CompletionKind::Flag),
        "missing `--detach` in `docker compose up --`"
    );

    // 3. `ls -` flags
    let ls_flags = complete(&req_with_path("ls -", None, &path_str));
    assert!(ls_flags.iter().any(|c| c.label == "-a" && c.kind == CompletionKind::Flag));
    assert!(ls_flags.iter().any(|c| c.label == "-l" && c.kind == CompletionKind::Flag));

    // 4. `ssh -` options
    let ssh_opts = complete(&req_with_path("ssh -", None, &path_str));
    let port = ssh_opts
        .iter()
        .find(|c| c.label == "-p")
        .expect("missing `-p` in `ssh -`");
    assert_eq!(port.kind, CompletionKind::Option);
    assert!(ssh_opts.iter().any(|c| c.label == "-i" && c.kind == CompletionKind::Option));
    assert!(ssh_opts.iter().any(|c| c.label == "-v" && c.kind == CompletionKind::Flag));

    // 5. Subcommand alias (`npm i --`) and `isCommand` wrapper (`sudo docker `)
    let npm_i = complete(&req_with_path("npm i --", None, &path_str));
    assert!(npm_i.iter().any(|c| c.label == "--save-dev"));
    let sudo_docker = complete(&req_with_path("sudo docker ", None, &path_str));
    assert!(
        sudo_docker
            .iter()
            .any(|c| c.label == "compose" && c.kind == CompletionKind::Method),
        "expected `sudo docker ` to delegate to docker spec via isCommand"
    );

    // 6. `pnpm run ` reuses `npmScriptsGenerator` hook
    let dir = TempDir::new("pnpm_scripts");
    fs::write(
        dir.path().join("package.json"),
        r#"{ "scripts": { "check": "tsc --noEmit" } }"#,
    )
    .unwrap();
    let pnpm_scripts = complete(&req_with_path("pnpm run ", Some(dir.path()), &path_str));
    let check = pnpm_scripts
        .iter()
        .find(|c| c.label == "check")
        .expect("expected `check` script for `pnpm run `");
    assert_eq!(check.kind, CompletionKind::Argument);
    assert_eq!(check.detail.as_deref(), Some("tsc --noEmit"));
}

#[test]
fn every_json_spec_in_assets_parses() {
    use std::collections::HashMap;

    let dir = super::spec_engine::specs_dir();
    assert!(
        dir.is_dir(),
        "expected specs directory to exist at {}",
        dir.display()
    );

    let index_raw = fs::read_to_string(dir.join("index.json")).expect("read index.json");
    let index: HashMap<String, String> =
        serde_json::from_str(&index_raw).expect("parse index.json");
    assert!(
        index.len() >= 100,
        "expected >=100 specs in index.json, got {}",
        index.len()
    );

    let mut parsed_count = 0usize;
    for entry in fs::read_dir(&dir).expect("read specs dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if path.file_name().and_then(|n| n.to_str()) == Some("index.json") {
            continue;
        }
        let raw = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let spec: super::spec_engine::SpecNode = serde_json::from_str(&raw)
            .unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
        assert!(
            !spec.name.is_empty(),
            "spec {} must declare at least one name",
            path.display()
        );
        parsed_count += 1;
    }

    assert_eq!(parsed_count, index.len());
    for stem in index.values() {
        assert!(
            super::spec_engine::load_spec(stem).is_some(),
            "failed to load spec `{stem}` via engine cache"
        );
    }
}

#[test]
fn spec_gating_requires_command_in_path_or_builtins() {
    let cwd = TempDir::new("spec_gate_cwd");
    fs::write(cwd.path().join("notes.txt"), b"").unwrap();
    fs::create_dir_all(cwd.path().join("src")).unwrap();

    // Empty PATH (no docker, no git): `docker ` and `git ` fall back to cwd files/folders.
    let (_empty_bin, empty_path) = fake_path_dir("spec_gate_empty", &[]);
    let docker_missing = complete(&req_with_path("docker ", Some(cwd.path()), &empty_path));
    assert!(
        !docker_missing
            .iter()
            .any(|c| c.kind == CompletionKind::Method && (c.label == "build" || c.label == "attach")),
        "docker spec must not apply when docker is absent from PATH"
    );
    assert!(docker_missing.iter().any(|c| c.label == "./notes.txt"));
    assert!(docker_missing.iter().any(|c| c.label == "./src/"));

    let git_missing = complete(&req_with_path("git ", Some(cwd.path()), &empty_path));
    assert!(
        !git_missing
            .iter()
            .any(|c| c.kind == CompletionKind::Method && c.label == "checkout"),
        "git spec must not apply when git is absent from PATH"
    );
    assert!(git_missing.iter().any(|c| c.label == "./notes.txt"));

    // Builtin `cd` always applies even with an empty PATH.
    let cd_items = complete(&req_with_path("cd ", Some(cwd.path()), &empty_path));
    assert!(cd_items.iter().any(|c| c.label == "-" && c.kind == CompletionKind::Argument));
    assert!(cd_items.iter().any(|c| c.label == "./src/" && c.kind == CompletionKind::Folder));
    assert!(!cd_items.iter().any(|c| c.label == "./notes.txt"));

    // With fake `docker.exe`, `npm.cmd`, and `GIT.EXE` in PATH: specs apply (with or without ext).
    let (_full_bin, full_path) = fake_path_dir(
        "spec_gate_full",
        &["docker.exe", "npm.cmd", "GIT.EXE"],
    );
    for cmd in ["docker ", "docker.exe "] {
        let items = complete(&req_with_path(cmd, Some(cwd.path()), &full_path));
        assert!(
            items
                .iter()
                .any(|c| c.label == "build" && c.kind == CompletionKind::Method),
            "expected docker subcommands for `{cmd}` when docker.exe is in PATH"
        );
    }
    for cmd in ["npm ", "npm.cmd "] {
        let items = complete(&req_with_path(cmd, Some(cwd.path()), &full_path));
        assert!(
            items
                .iter()
                .any(|c| c.label == "install" && c.kind == CompletionKind::Method),
            "expected npm subcommands for `{cmd}` when npm.cmd is in PATH"
        );
    }
    let git_present = complete(&req_with_path("git ", Some(cwd.path()), &full_path));
    assert!(
        git_present
            .iter()
            .any(|c| c.label == "checkout" && c.kind == CompletionKind::Method),
        "expected git subcommands when GIT.EXE is in PATH"
    );
}

#[test]
fn command_position_offers_cwd_files_and_folders() {
    let cwd = TempDir::new("cmd_pos_cwd");
    fs::write(cwd.path().join(".node_repl_history"), b"").unwrap();
    fs::create_dir_all(cwd.path().join("notes")).unwrap();

    let items = complete(&req("not", Some(cwd.path())));
    assert!(
        items
            .iter()
            .any(|c| c.label == "./.node_repl_history" && c.kind == CompletionKind::File),
        "expected cwd files at command position"
    );
    assert!(
        items
            .iter()
            .any(|c| c.label == "./notes/" && c.kind == CompletionKind::Folder),
        "expected cwd folders at command position"
    );
}
