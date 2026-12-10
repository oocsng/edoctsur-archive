use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use super::generators::{
    CacheStrategy, ExecError, GeneratorCache, GeneratorContext, GeneratorScript, GeneratorSpec,
    GeneratorTrigger, TriggerRule, clear_cache, execute_command, run_generator, should_trigger,
};
use super::*;

static GEN_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = GEN_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("edoctsur_gen_test_{prefix}_{pid}_{id}"));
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

/// Writes a fake executable on `dir` (`<name>.cmd` on Windows, executable `<name>` on Unix).
fn write_fake_cmd(dir: &Path, name: &str, win_body: &str, unix_body: &str) {
    #[cfg(windows)]
    {
        let _ = unix_body;
        let path = dir.join(format!("{name}.cmd"));
        let content = format!("@echo off\r\n{win_body}\r\n");
        fs::write(&path, content).expect("write fake cmd");
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = win_body;
        let path = dir.join(name);
        let content = format!("#!/bin/sh\n{unix_body}\n");
        fs::write(&path, content).expect("write fake sh");
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms).unwrap();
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

#[test]
fn generic_script_split_on_generator_yields_items() {
    let dir = TempDir::new("go_tool");
    write_fake_cmd(
        dir.path(),
        "go",
        "echo asm\r\necho cgo\r\necho compile\r\necho vet",
        "printf 'asm\\ncgo\\ncompile\\nvet\\n'",
    );
    let path_str = dir.path().to_string_lossy().into_owned();

    // `go tool` in `assets/terminal/specs/go.json` uses a generic `script: ["go", "tool"]` + `splitOn: "\n"`.
    let items = complete(&req_with_path("go tool ", Some(dir.path()), &path_str));
    let labels: Vec<&str> = items.iter().map(|c| c.label.as_str()).collect();
    assert!(labels.contains(&"asm"), "missing asm in {labels:?}");
    assert!(labels.contains(&"cgo"), "missing cgo in {labels:?}");
    assert!(labels.contains(&"compile"), "missing compile in {labels:?}");
    assert!(labels.contains(&"vet"), "missing vet in {labels:?}");
}

#[test]
fn docker_post_process_generators_parse_fixture_output() {
    let dir = TempDir::new("docker_pp");
    let ps_json = r#"{"ID":"con1","Names":"web-app","Image":"nginx:latest"}"#;
    let img_json = r#"{"ID":"sha256abc","Repository":"nginx","Tag":"latest"}"#;
    let net_json = r#"{"ID":"net123","Name":"app-net"}"#;
    let vol_json = r#"{"Name":"pg-data"}"#;
    let ctx_json = r#"{"Name":"desktop-linux","Description":"Docker Desktop"}"#;
    let search_json = r#"{"Name":"nginx"}"#;

    fs::write(dir.path().join("ps.jsonl"), format!("{ps_json}\n")).unwrap();
    fs::write(dir.path().join("img.jsonl"), format!("{img_json}\n")).unwrap();
    fs::write(dir.path().join("net.jsonl"), format!("{net_json}\n")).unwrap();
    fs::write(dir.path().join("vol.jsonl"), format!("{vol_json}\n")).unwrap();
    fs::write(dir.path().join("ctx.jsonl"), format!("{ctx_json}\n")).unwrap();
    fs::write(dir.path().join("search.jsonl"), format!("{search_json}\n")).unwrap();
    fs::write(
        dir.path().join("run_imgs.txt"),
        "nginx 187MB latest img1\n",
    )
    .unwrap();

    let win_script = r#"
if "%1"=="ps" (type "%~dp0ps.jsonl" & exit /b 0)
if "%1"=="image" (type "%~dp0img.jsonl" & exit /b 0)
if "%1"=="network" (type "%~dp0net.jsonl" & exit /b 0)
if "%1"=="volume" (type "%~dp0vol.jsonl" & exit /b 0)
if "%1"=="context" (type "%~dp0ctx.jsonl" & exit /b 0)
if "%1"=="search" (type "%~dp0search.jsonl" & exit /b 0)
if "%1"=="images" (
  if "%2"=="-a" (type "%~dp0img.jsonl" & exit /b 0)
  type "%~dp0run_imgs.txt" & exit /b 0
)
"#;
    let unix_script = r#"
dir=$(dirname "$0")
case "$1" in
  ps) cat "$dir/ps.jsonl" ;;
  image) cat "$dir/img.jsonl" ;;
  network) cat "$dir/net.jsonl" ;;
  volume) cat "$dir/vol.jsonl" ;;
  context) cat "$dir/ctx.jsonl" ;;
  search) cat "$dir/search.jsonl" ;;
  images) if [ "$2" = "-a" ]; then cat "$dir/img.jsonl"; else cat "$dir/run_imgs.txt"; fi ;;
esac
"#;
    write_fake_cmd(dir.path(), "docker", win_script, unix_script);
    let path_str = dir.path().to_string_lossy().into_owned();

    // 1. `docker stop ` -> runningDockerContainers
    let stop_items = complete(&req_with_path("docker stop ", Some(dir.path()), &path_str));
    let web = stop_items
        .iter()
        .find(|c| c.label == "web-app")
        .unwrap_or_else(|| panic!("expected web-app in {stop_items:?}"));
    assert_eq!(web.detail.as_deref(), Some("web-app (nginx:latest)"));

    // 2. `docker rmi ` -> allLocalImages
    let rmi_items = complete(&req_with_path("docker rmi ", Some(dir.path()), &path_str));
    let img = rmi_items
        .iter()
        .find(|c| c.label == "sha256abc")
        .unwrap_or_else(|| panic!("expected sha256abc in {rmi_items:?}"));
    assert_eq!(img.detail.as_deref(), Some("nginx - sha256abc"));

    // 3. `docker network rm ` -> listDockerNetworks
    let net_items = complete(&req_with_path("docker network rm ", Some(dir.path()), &path_str));
    let net = net_items
        .iter()
        .find(|c| c.label == "app-net")
        .unwrap_or_else(|| panic!("expected app-net in {net_items:?}"));
    assert_eq!(net.documentation.as_deref(), Some("net123"));

    // 4. `docker volume rm ` -> listDockerVolumes
    let vol_items = complete(&req_with_path("docker volume rm ", Some(dir.path()), &path_str));
    assert!(
        vol_items.iter().any(|c| c.label == "pg-data"),
        "expected pg-data in {vol_items:?}"
    );

    // 5. `docker context use ` -> allDockerContexts
    let ctx_items = complete(&req_with_path("docker context use ", Some(dir.path()), &path_str));
    let dctx = ctx_items
        .iter()
        .find(|c| c.label == "desktop-linux")
        .unwrap_or_else(|| panic!("expected desktop-linux in {ctx_items:?}"));
    assert_eq!(dctx.documentation.as_deref(), Some("Docker Desktop"));

    // 6. `docker inspect ` -> 3 inline generators (container, image, volume)
    let insp_items = complete(&req_with_path("docker inspect ", Some(dir.path()), &path_str));
    assert!(
        insp_items
            .iter()
            .any(|c| c.label == "con1" && c.detail.as_deref() == Some("[con] con1 (nginx:latest)")),
        "expected [con] item in {insp_items:?}"
    );
    assert!(
        insp_items
            .iter()
            .any(|c| c.label == "sha256abc" && c.detail.as_deref() == Some("[img] nginx:latest")),
        "expected [img] item in {insp_items:?}"
    );
    assert!(
        insp_items
            .iter()
            .any(|c| c.label == "pg-data" && c.detail.as_deref() == Some("[vol] pg-data")),
        "expected [vol] item in {insp_items:?}"
    );

    // 7. `docker run ` -> formatted image list
    let run_items = complete(&req_with_path("docker run ", Some(dir.path()), &path_str));
    let run_img = run_items
        .iter()
        .find(|c| c.label == "nginx")
        .unwrap_or_else(|| panic!("expected nginx in {run_items:?}"));
    assert_eq!(run_img.documentation.as_deref(), Some("img1@latest - 187MB"));

    // 8. `docker pull ng` -> dynamic `scriptFn` `dockerHubSearch`
    let search_items = complete(&req_with_path("docker pull ng", Some(dir.path()), &path_str));
    assert!(
        search_items.iter().any(|c| c.label == "nginx"),
        "expected nginx in {search_items:?}"
    );
}

#[test]
fn docker_build_target_uses_dockerfile_flag_and_parses_stages() {
    let dir = TempDir::new("docker_target");
    fs::write(
        dir.path().join("grep_out.txt"),
        "FROM rust:1.80 AS builder\nFROM debian:slim as runtime\n",
    )
    .unwrap();
    write_fake_cmd(dir.path(), "docker", "exit /b 0", "exit 0");
    write_fake_cmd(
        dir.path(),
        "grep",
        "if \"%3\"==\"Custom.Dockerfile\" type \"%~dp0grep_out.txt\"",
        "dir=$(dirname \"$0\"); [ \"$3\" = \"Custom.Dockerfile\" ] && cat \"$dir/grep_out.txt\"",
    );
    let path_str = dir.path().to_string_lossy().into_owned();

    let items = complete(&req_with_path(
        "docker build -f Custom.Dockerfile --target ",
        Some(dir.path()),
        &path_str,
    ));
    let labels: Vec<&str> = items.iter().map(|c| c.label.as_str()).collect();
    assert!(labels.contains(&"builder"), "missing builder in {labels:?}");
    assert!(labels.contains(&"runtime"), "missing runtime in {labels:?}");
}

#[test]
fn cargo_generators_and_crates_io_search_port_code_oss() {
    let dir = TempDir::new("cargo_gen");
    let metadata_json = r#"{
      "workspace_root": "/ws",
      "packages": [
        {
          "name": "my-crate",
          "version": "0.2.0",
          "description": "Demo crate",
          "source": null,
          "targets": [
            { "name": "app-bin", "src_path": "/ws/src/main.rs", "kind": ["bin"] },
            { "name": "app-lib", "src_path": "/ws/src/lib.rs", "kind": ["lib"] },
            { "name": "bench-one", "src_path": "/ws/benches/one.rs", "kind": ["bench"] }
          ],
          "dependencies": [
            { "name": "serde", "req": "^1.0" }
          ]
        }
      ]
    }"#;
    let manifest_json = r#"{
      "features": {
        "default": ["serde"],
        "serde": ["dep:serde"]
      }
    }"#;
    let cargo_list = "Installed Commands:\n    build    Compile\n    clippy   Lint code\n";
    let rustup_list = "stable-x86_64-pc-windows-msvc (default)\nnightly-x86_64-pc-windows-msvc\n";
    let targets_list = "x86_64-pc-windows-msvc\naarch64-unknown-linux-gnu\n";
    let crates_search = r#"{
      "crates": [
        { "name": "serde_json", "newest_version": "1.0.120", "recent_downloads": 500000, "description": "JSON" },
        { "name": "serde", "newest_version": "1.0.210", "recent_downloads": 2500000, "description": "Serialization" }
      ]
    }"#;
    let crate_versions = r#"{
      "versions": [
        { "num": "1.0.210", "downloads": 123456, "created_at": "2026-01-15T12:00:00Z", "yanked": false },
        { "num": "1.0.0", "downloads": 99, "created_at": "2017-04-20T00:00:00Z", "yanked": true }
      ]
    }"#;

    fs::write(dir.path().join("meta.json"), metadata_json).unwrap();
    fs::write(dir.path().join("manifest.json"), manifest_json).unwrap();
    fs::write(dir.path().join("list.txt"), cargo_list).unwrap();
    fs::write(dir.path().join("toolchains.txt"), rustup_list).unwrap();
    fs::write(dir.path().join("triples.txt"), targets_list).unwrap();
    fs::write(dir.path().join("search.json"), crates_search).unwrap();
    fs::write(dir.path().join("versions.json"), crate_versions).unwrap();

    let cargo_win = r#"
if "%1"=="metadata" (type "%~dp0meta.json" & exit /b 0)
if "%1"=="read-manifest" (type "%~dp0manifest.json" & exit /b 0)
if "%1"=="--list" (type "%~dp0list.txt" & exit /b 0)
"#;
    let cargo_unix = r#"
dir=$(dirname "$0")
case "$1" in
  metadata) cat "$dir/meta.json" ;;
  read-manifest) cat "$dir/manifest.json" ;;
  --list) cat "$dir/list.txt" ;;
esac
"#;
    write_fake_cmd(dir.path(), "cargo", cargo_win, cargo_unix);
    write_fake_cmd(
        dir.path(),
        "rustup",
        "type \"%~dp0toolchains.txt\"",
        "cat \"$(dirname \"$0\")/toolchains.txt\"",
    );
    write_fake_cmd(
        dir.path(),
        "rustc",
        "type \"%~dp0triples.txt\"",
        "cat \"$(dirname \"$0\")/triples.txt\"",
    );
    let curl_win = r#"
set "URL=%~2"
if not "%URL:/versions=%"=="%URL%" (type "%~dp0versions.json" & exit /b 0)
type "%~dp0search.json"
"#;
    let curl_unix = r#"
dir=$(dirname "$0")
case "$2" in
  */versions*) cat "$dir/versions.json" ;;
  *) cat "$dir/search.json" ;;
esac
"#;
    write_fake_cmd(dir.path(), "curl", curl_win, curl_unix);

    let path_str = dir.path().to_string_lossy().into_owned();

    // 1. `cargo build -p ` -> packageGenerator
    let pkg_items = complete(&req_with_path("cargo build -p ", Some(dir.path()), &path_str));
    let pkg = pkg_items
        .iter()
        .find(|c| c.label == "my-crate")
        .unwrap_or_else(|| panic!("expected my-crate in {pkg_items:?}"));
    assert_eq!(pkg.documentation.as_deref(), Some("0.2.0 - Demo crate"));

    // 2. `cargo build --bin ` -> targetGenerator:bin (only bin targets)
    let bin_items = complete(&req_with_path("cargo build --bin ", Some(dir.path()), &path_str));
    assert!(bin_items.iter().any(|c| c.label == "app-bin"));
    assert!(!bin_items.iter().any(|c| c.label == "app-lib"));
    assert!(!bin_items.iter().any(|c| c.label == "bench-one"));

    // 3. `cargo build --features ` -> featuresGenerator
    let feat_items = complete(&req_with_path(
        "cargo build --features ",
        Some(dir.path()),
        &path_str,
    ));
    let serde_feat = feat_items
        .iter()
        .find(|c| c.label == "serde")
        .unwrap_or_else(|| panic!("expected serde feature in {feat_items:?}"));
    assert_eq!(
        serde_feat.documentation.as_deref(),
        Some("Features: [dep:serde]")
    );

    // 4. `cargo build --target ` -> tripleGenerator
    let triple_items = complete(&req_with_path(
        "cargo build --target ",
        Some(dir.path()),
        &path_str,
    ));
    assert!(
        triple_items
            .iter()
            .any(|c| c.label == "x86_64-pc-windows-msvc")
    );

    // 5. `cargo add ser` -> searchGenerator (crates.io sorted by recent_downloads + local crate)
    let add_items = complete(&req_with_path("cargo add ser", Some(dir.path()), &path_str));
    let serde_pos = add_items
        .iter()
        .position(|c| c.label == "serde")
        .expect("expected serde");
    let json_pos = add_items
        .iter()
        .position(|c| c.label == "serde_json")
        .expect("expected serde_json");
    assert!(
        serde_pos < json_pos,
        "serde (2.5M) must rank before serde_json (500K)"
    );
    assert_eq!(add_items[serde_pos].detail.as_deref(), Some("serde@1.0.210"));
    assert_eq!(
        add_items[serde_pos].documentation.as_deref(),
        Some("2.5M - Serialization")
    );
    assert!(
        add_items
            .iter()
            .any(|c| c.label == "my-crate"
                && c.documentation.as_deref() == Some("Local Crate 0.2.0 - Demo crate")),
        "expected local crate in {add_items:?}"
    );

    // 6. `cargo add serde@` -> searchGenerator version lookup (yanked versions filtered)
    let ver_items = complete(&req_with_path(
        "cargo add serde@",
        Some(dir.path()),
        &path_str,
    ));
    let v210 = ver_items
        .iter()
        .find(|c| c.label == "serde@1.0.210")
        .unwrap_or_else(|| panic!("expected serde@1.0.210 in {ver_items:?}"));
    assert_eq!(
        v210.documentation.as_deref(),
        Some("123K downloads - 2026-01-15")
    );
    assert!(
        !ver_items.iter().any(|c| c.label == "serde@1.0.0"),
        "yanked version should be hidden"
    );

    // 7. `cargo ` -> generateSpec (rustup toolchains + installed subcommands)
    let root_items = complete(&req_with_path("cargo ", Some(dir.path()), &path_str));
    assert!(
        root_items.iter().any(|c| c.label == "+stable"),
        "expected +stable toolchain"
    );
    assert!(
        root_items.iter().any(|c| c.label == "+nightly"),
        "expected +nightly toolchain"
    );
    assert!(
        root_items.iter().any(|c| c.label == "clippy"),
        "expected clippy plugin subcommand"
    );
}

#[test]
fn generator_timeout_kills_process_without_hanging() {
    let dir = TempDir::new("timeout");
    write_fake_cmd(
        dir.path(),
        "slowcmd",
        // `ping -n 11` waits ~10s on Windows without needing interactive stdin.
        "\"%SystemRoot%\\System32\\ping.exe\" -n 11 127.0.0.1 >nul",
        "sleep 10",
    );
    let path_str = dir.path().to_string_lossy().into_owned();

    let start = Instant::now();
    let res = execute_command("slowcmd", &[], dir.path(), Some(&path_str), Some(150));
    let elapsed = start.elapsed();

    assert_eq!(res, Err(ExecError::Timeout));
    assert!(
        elapsed.as_millis() < 3_000,
        "timed-out generator should not hang (took {elapsed:?})"
    );
}

#[test]
fn generator_cache_avoids_reexecution_within_ttl() {
    clear_cache();
    let dir = TempDir::new("cache");
    let count_file = dir.path().join("runs.log");
    write_fake_cmd(
        dir.path(),
        "countcmd",
        "echo x>>\"%~dp0runs.log\"\r\necho cached-item",
        "echo x >> \"$(dirname \"$0\")/runs.log\"\necho cached-item",
    );
    let path_str = dir.path().to_string_lossy().into_owned();
    let spec = GeneratorSpec {
        id: "test:cached".to_string(),
        script: Some(GeneratorScript::Argv(vec!["countcmd".to_string()])),
        split_on: Some("\n".to_string()),
        cache: Some(GeneratorCache {
            ttl: Some(60_000),
            strategy: Some(CacheStrategy::MaxAge),
            cache_by_directory: true,
            cache_key: None,
        }),
        ..GeneratorSpec::default()
    };
    let ctx = GeneratorContext {
        existing_suggestions: Vec::new(),
        cwd: dir.path(),
        path_env: Some(&path_str),
        tokens: vec!["countcmd".to_string(), "".to_string()],
    };

    let first = run_generator(&spec, &ctx).expect("first run");
    let second = run_generator(&spec, &ctx).expect("second run");
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].name, "cached-item");
    assert_eq!(second, first);

    let log = fs::read_to_string(&count_file).expect("read runs.log");
    assert_eq!(
        log.lines().count(),
        1,
        "cached generator should execute only once within TTL"
    );
}

#[test]
fn trigger_rules_match_code_oss() {
    assert!(!should_trigger(None, "x:y", "ab", "a"));
    assert!(should_trigger(
        Some(&GeneratorTrigger::Delimiter("/".to_string())),
        "x:y",
        "dir/",
        "dir"
    ));
    assert!(!should_trigger(
        Some(&GeneratorTrigger::Delimiter("/".to_string())),
        "x:y",
        "dir/ab",
        "dir/a"
    ));
    assert!(should_trigger(
        Some(&GeneratorTrigger::Rule(TriggerRule::Change)),
        "x:y",
        "ab",
        "a"
    ));
    assert!(should_trigger(
        Some(&GeneratorTrigger::Rule(TriggerRule::Threshold { length: 2 })),
        "x:y",
        "abc",
        "ab"
    ));
    assert!(!should_trigger(
        Some(&GeneratorTrigger::Rule(TriggerRule::Threshold { length: 2 })),
        "x:y",
        "abcd",
        "abc"
    ));
    assert!(should_trigger(
        Some(&GeneratorTrigger::Rule(TriggerRule::Match {
            string: vec!["foo".to_string()],
        })),
        "x:y",
        "foo",
        "fo"
    ));
    // `cargo:searchGenerator` (`cargo.ts:340-346`): triggers while typing crate name or when `@` appears,
    // does not re-trigger while typing version after `@`.
    assert!(should_trigger(
        Some(&GeneratorTrigger::Rule(TriggerRule::Fn)),
        "cargo:searchGenerator",
        "ser",
        "se"
    ));
    assert!(should_trigger(
        Some(&GeneratorTrigger::Rule(TriggerRule::Fn)),
        "cargo:searchGenerator",
        "serde@",
        "serde"
    ));
    assert!(!should_trigger(
        Some(&GeneratorTrigger::Rule(TriggerRule::Fn)),
        "cargo:searchGenerator",
        "serde@1.0",
        "serde@1"
    ));
}

#[test]
fn completions_run_on_background_thread_without_ui_thread_coupling() {
    // Structural proof: `complete` takes only plain owned/borrowed data and executes off-thread.
    // In the workbench, `TerminalView::request_completions` (`crates/workbench/src/terminal/view.rs`)
    // spawns `complete(&req)` onto `cx.background_spawn(...)` and delivers results back via
    // `finish_completions` + `cx.notify()`, so generators never block the UI thread.
    let dir = TempDir::new("bg_thread");
    write_fake_cmd(dir.path(), "go", "echo offthread", "echo offthread");
    let cwd = dir.path().to_path_buf();
    let path_str = dir.path().to_string_lossy().into_owned();

    let handle = std::thread::spawn(move || {
        let req = CompletionRequest {
            value: "go tool ",
            cursor: 8,
            cwd: Some(&cwd),
            path_env: Some(&path_str),
            home: None,
            explicit: true,
        };
        complete(&req)
    });
    let items = handle.join().expect("background completion thread");
    assert!(
        items.iter().any(|c| c.label == "offthread"),
        "expected offthread item from background thread"
    );
}
