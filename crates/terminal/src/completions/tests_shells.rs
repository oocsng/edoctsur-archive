//! Tests for shell globals (bash/zsh/fish aliases, pwsh commands/aliases, caching),
//! shell-specific completion behavior, and Windows hidden+system file filtering.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use super::shell_globals::{
    CACHE_MAX_AGE, ShellGlobal, SuggestShell, cached_shell_globals_with, clear_cached_globals,
    parse_bash_aliases, parse_fish_aliases, parse_pwsh_aliases, parse_pwsh_commands,
    parse_zsh_aliases,
};
use super::tokens::{TokenType, parse_line_for_shell};
use super::{CompletionKind, CompletionRequest, complete_for_shell};

#[test]
fn parses_bash_aliases_fixture() {
    let fixture = "alias ll='ls -l'\r\nalias gs='git status --short'\nalias k.dev='kubectl -n dev'\nnot an alias\nalias bad name='x'\nalias empty=''\n";
    let parsed = parse_bash_aliases(fixture);
    assert_eq!(
        parsed,
        vec![
            ShellGlobal {
                label: "ll".to_string(),
                detail: Some("ls -l".to_string()),
                kind: CompletionKind::Alias,
            },
            ShellGlobal {
                label: "gs".to_string(),
                detail: Some("git status --short".to_string()),
                kind: CompletionKind::Alias,
            },
            ShellGlobal {
                label: "k.dev".to_string(),
                detail: Some("kubectl -n dev".to_string()),
                kind: CompletionKind::Alias,
            },
        ]
    );
}

#[test]
fn parses_zsh_and_fish_aliases_fixtures() {
    let zsh_fixture = "ll='ls -la'\ngit_st=\"git status\"\nbare=echo\ninvalid line\n";
    let zsh = parse_zsh_aliases(zsh_fixture);
    assert_eq!(zsh.len(), 3);
    assert_eq!(zsh[0].label, "ll");
    assert_eq!(zsh[0].detail.as_deref(), Some("ls -la"));
    assert_eq!(zsh[0].kind, CompletionKind::Alias);
    assert_eq!(zsh[1].label, "git_st");
    assert_eq!(zsh[1].detail.as_deref(), Some("git status"));
    assert_eq!(zsh[2].label, "bare");
    assert_eq!(zsh[2].detail.as_deref(), Some("echo"));

    let fish_fixture = "alias ll ls -lh\nalias g:s git status\nignored\n";
    let fish = parse_fish_aliases(fish_fixture);
    assert_eq!(fish.len(), 2);
    assert_eq!(fish[0].label, "ll");
    assert_eq!(fish[0].detail.as_deref(), Some("ls -lh"));
    assert_eq!(fish[1].label, "g:s");
    assert_eq!(fish[1].detail.as_deref(), Some("git status"));
}

#[test]
fn parses_pwsh_aliases_and_commands_fixtures() {
    let alias_json = r#"[
        {
            "Name": "cd",
            "CommandType": 1,
            "Definition": "Set-Location",
            "DisplayName": "cd -> Set-Location",
            "ModuleName": "Microsoft.PowerShell.Management",
            "Version": "7.0.0.0"
        },
        {
            "Name": "same",
            "CommandType": 1,
            "Definition": "same",
            "DisplayName": "same",
            "ModuleName": "",
            "Version": null
        }
    ]"#;
    let aliases = parse_pwsh_aliases(alias_json);
    assert_eq!(aliases.len(), 2);
    assert_eq!(aliases[0].label, "cd");
    assert_eq!(aliases[0].kind, CompletionKind::Alias);
    assert_eq!(
        aliases[0].detail.as_deref(),
        Some("Set-Location\n\nMicrosoft.PowerShell.Management v7.0.0.0")
    );
    // Code-OSS `pwsh.ts:75-76`: Name == DisplayName -> Method.
    assert_eq!(aliases[1].label, "same");
    assert_eq!(aliases[1].kind, CompletionKind::Method);
    assert_eq!(aliases[1].detail.as_deref(), Some("same"));

    let cmd_json = r#"[
        {
            "Name": "cd",
            "CommandType": 1,
            "Definition": "Set-Location",
            "ModuleName": "",
            "Version": null
        },
        {
            "Name": "Get-ChildItem",
            "CommandType": 8,
            "Definition": "  Get-ChildItem [[-Path] <string[]>]  ",
            "ModuleName": "Microsoft.PowerShell.Management",
            "Version": "7.0.0.0"
        },
        {
            "Name": "MyConfig",
            "CommandType": 256,
            "Definition": "cfg",
            "ModuleName": null,
            "Version": null
        }
    ]"#;
    let cmds = parse_pwsh_commands(cmd_json);
    assert_eq!(cmds.len(), 2, "CommandType 1 (Alias) must be filtered out");
    assert_eq!(cmds[0].label, "Get-ChildItem");
    assert_eq!(cmds[0].kind, CompletionKind::Method);
    assert_eq!(
        cmds[0].detail.as_deref(),
        Some("Get-ChildItem [[-Path] <string[]>]\n\nMicrosoft.PowerShell.Management v7.0.0.0")
    );
    assert_eq!(cmds[1].label, "MyConfig");
    assert_eq!(cmds[1].kind, CompletionKind::Argument);
}

#[test]
fn globals_cache_respects_ttl_and_path_changes() {
    clear_cached_globals();
    let calls = AtomicUsize::new(0);
    let exe = Path::new("test-cache-bash.exe");
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let fetcher = |_s: SuggestShell, _p: &Path| {
        let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
        vec![ShellGlobal {
            label: format!("a{n}"),
            detail: Some("echo hi".to_string()),
            kind: CompletionKind::Alias,
        }]
    };

    // Miss -> fetch #1.
    let r1 = cached_shell_globals_with(SuggestShell::GitBash, exe, Some("C:\\bin"), t0, fetcher);
    assert_eq!(r1[0].label, "a1");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Hit within 7 days with same PATH -> no fetch.
    let r2 = cached_shell_globals_with(
        SuggestShell::GitBash,
        exe,
        Some("C:\\bin"),
        t0 + Duration::from_secs(3600),
        fetcher,
    );
    assert_eq!(r2[0].label, "a1");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // PATH changed -> refresh (fetch #2).
    let r3 = cached_shell_globals_with(
        SuggestShell::GitBash,
        exe,
        Some("C:\\bin;C:\\extra"),
        t0 + Duration::from_secs(3600),
        fetcher,
    );
    assert_eq!(r3[0].label, "a2");
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    // Expired (> 7 days) -> evict and refresh (fetch #3).
    let r4 = cached_shell_globals_with(
        SuggestShell::GitBash,
        exe,
        Some("C:\\bin;C:\\extra"),
        t0 + Duration::from_secs(3600) + CACHE_MAX_AGE + Duration::from_secs(1),
        fetcher,
    );
    assert_eq!(r4[0].label, "a3");
    assert_eq!(calls.load(Ordering::SeqCst), 3);

    clear_cached_globals();
}

#[test]
fn shell_detection_and_unsupported_cmd_returns_empty() {
    assert_eq!(
        SuggestShell::from_executable(Path::new(r"C:\Git\bin\bash.exe")),
        Some(SuggestShell::GitBash)
    );
    assert_eq!(
        SuggestShell::from_executable(Path::new(r"C:\Program Files\PowerShell\7\pwsh.exe")),
        Some(SuggestShell::PowerShell)
    );
    assert_eq!(
        SuggestShell::from_executable(Path::new(
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"
        )),
        Some(SuggestShell::WindowsPowerShell)
    );
    assert_eq!(
        SuggestShell::from_executable(Path::new(r"C:\msys64\usr\bin\zsh.exe")),
        Some(SuggestShell::Zsh)
    );
    assert_eq!(
        SuggestShell::from_executable(Path::new(r"C:\msys64\usr\bin\fish.exe")),
        Some(SuggestShell::Fish)
    );
    assert_eq!(
        SuggestShell::from_executable(Path::new(r"C:\Windows\System32\cmd.exe")),
        None
    );

    let req = CompletionRequest {
        value: "cd ",
        cursor: 3,
        cwd: None,
        path_env: None,
        home: None,
        explicit: true,
    };
    assert!(complete_for_shell(&req, None, None).is_empty());
}

#[test]
fn pwsh_reset_operators_and_windows_paths() {
    let parsed = parse_line_for_shell("Get-ChildItem -and G", 20, SuggestShell::PowerShell);
    assert_eq!(parsed.token_type, TokenType::Command);
    assert_eq!(parsed.current_token, "G");

    let tmp = std::env::temp_dir().join(format!("edoctsur-pwsh-fs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("sub")).unwrap();
    fs::write(tmp.join("file[1].txt"), b"ok").unwrap();

    let req = CompletionRequest {
        value: "unknowncmd ",
        cursor: 11,
        cwd: Some(&tmp),
        path_env: None,
        home: None,
        explicit: true,
    };
    let items = complete_for_shell(&req, Some(SuggestShell::PowerShell), None);
    let labels: Vec<&str> = items.iter().map(|c| c.label.as_str()).collect();
    assert!(labels.contains(&r".\sub\"), "expected Windows backslash dir label, got {labels:?}");
    assert!(
        labels.contains(&r".\file[1].txt"),
        "PowerShell must not bash-escape brackets, got {labels:?}"
    );
    assert!(labels.contains(&r"..\"), "expected Windows parent dir label, got {labels:?}");

    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(windows)]
#[test]
fn lists_windows_hidden_system_files_like_code_oss() {
    use std::process::Command;

    let tmp = std::env::temp_dir().join(format!("edoctsur-hidden-sys-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    let normal = tmp.join("readme.txt");
    let dotfile = tmp.join(".env");
    let hidden_sys = tmp.join(".849C9593-D756-4E56-8D6E-42412F2A707B");

    fs::write(&normal, b"a").unwrap();
    fs::write(&dotfile, b"b").unwrap();
    fs::write(&hidden_sys, b"d").unwrap();

    let status_hs = Command::new("attrib")
        .args(["+h", "+s", &hidden_sys.to_string_lossy()])
        .status()
        .expect("attrib +h +s");
    assert!(status_hs.success());

    let req = CompletionRequest {
        value: "cat ./.8",
        cursor: 8,
        cwd: Some(&tmp),
        path_env: None,
        home: None,
        explicit: true,
    };
    let items = complete_for_shell(&req, Some(SuggestShell::GitBash), None);
    let labels: Vec<&str> = items.iter().map(|c| c.label.as_str()).collect();

    assert!(labels.contains(&"./readme.txt"), "normal file missing: {labels:?}");
    assert!(labels.contains(&"./.env"), "dotfile missing: {labels:?}");
    assert!(
        labels.contains(&"./.849C9593-D756-4E56-8D6E-42412F2A707B"),
        "hidden+system file must be listed like Code-OSS: {labels:?}"
    );

    // Clear attributes before cleanup so remove_dir_all succeeds cleanly.
    let _ = Command::new("attrib")
        .args(["-h", "-s", &hidden_sys.to_string_lossy()])
        .status();
    let _ = fs::remove_dir_all(&tmp);
}
