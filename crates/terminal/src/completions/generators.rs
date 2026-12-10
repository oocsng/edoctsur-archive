//! Subprocess generator engine, caching, trigger evaluation, and hook registry
//! for Code-OSS `terminal-suggest` Fig specs.
//!
//! Ported behaviour from Code-OSS:
//! - Command execution & output cleaning: `extensions/terminal-suggest/src/fig/execute.ts:10-54`
//!   and `extensions/terminal-suggest/src/shell/common.ts:36-56`
//! - Script generator (`script` + `splitOn` / `postProcess`):
//!   `extensions/terminal-suggest/src/fig/autocomplete/generators/scriptSuggestionsGenerator.ts:14-100`
//! - Custom generator (`custom`):
//!   `extensions/terminal-suggest/src/fig/autocomplete/generators/customSuggestionsGenerator.ts:14-59`
//! - Generator caching (`max-age`, `stale-while-revalidate`, `cacheByDirectory`, `cacheKey`):
//!   `extensions/terminal-suggest/src/fig/autocomplete/generators/cache.ts:6-92`
//!   and `extensions/terminal-suggest/src/fig/autocomplete/generators/helpers.ts:31-58`
//! - Trigger rules: `extensions/terminal-suggest/src/fig/autocomplete/state/generators.ts:134-180`
//! - Suggestion -> `Completion` mapping: `extensions/terminal-suggest/src/fig/figInterface.ts:240-258`

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::git_generators;
use super::{
    generators_apt, generators_azd, generators_brew, generators_bundle, generators_cargo,
    generators_chown, generators_code, generators_dd, generators_docker, generators_docker_compose,
    generators_echo, generators_env, generators_gh, generators_id, generators_kill,
    generators_killall, generators_lsof, generators_mount, generators_npm, generators_npx,
    generators_pnpm, generators_ssh, generators_which, generators_yarn, generators_yo,
};
use super::tokens::ParsedLine;
use super::{Completion, CompletionKind};

/// Default subprocess timeout matching `execute.ts:23` (`osIsWindows() ? 20000 : 5000`).
pub(super) const DEFAULT_EXEC_TIMEOUT_MS: u64 = if cfg!(windows) { 20_000 } else { 5_000 };

/// Default script generator timeout matching `scriptSuggestionsGenerator.ts:17`.
pub(super) const DEFAULT_SCRIPT_TIMEOUT_MS: u64 = 5_000;

/// Serialized Fig generator metadata emitted by `tools/terminal-specs/convert.mjs`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeneratorSpec {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub script: Option<GeneratorScript>,
    #[serde(default)]
    pub script_fn: Option<String>,
    #[serde(default)]
    pub script_timeout: Option<u64>,
    #[serde(default)]
    pub split_on: Option<String>,
    #[serde(default)]
    pub post_process: Option<String>,
    #[serde(default)]
    pub custom: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub trigger: Option<GeneratorTrigger>,
    #[serde(default)]
    #[allow(dead_code)]
    pub get_query_term: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub get_query_term_fn: bool,
    #[serde(default)]
    pub cache: Option<GeneratorCache>,
    #[serde(default)]
    #[allow(dead_code)]
    pub template: Vec<String>,
}

/// Static `script` field of a Fig generator (`string[]`, shell `string`, or `{ command, args, timeout }`).
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum GeneratorScript {
    Argv(Vec<String>),
    Shell(String),
    Command {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        timeout: Option<u64>,
    },
}

/// Trigger rule serialized from `Fig.Trigger` (`index.d.ts:324-346`).
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum GeneratorTrigger {
    Delimiter(String),
    Rule(TriggerRule),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "on", rename_all = "camelCase")]
pub(super) enum TriggerRule {
    Change,
    Threshold { length: usize },
    Match { string: Vec<String> },
    Fn,
}

/// Cache configuration serialized from `Fig.Cache` (`index.d.ts:300-322`).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeneratorCache {
    #[serde(default)]
    pub ttl: Option<u64>,
    #[serde(default)]
    pub strategy: Option<CacheStrategy>,
    #[serde(default)]
    pub cache_by_directory: bool,
    #[serde(default)]
    pub cache_key: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub(super) enum CacheStrategy {
    #[serde(rename = "max-age")]
    MaxAge,
    #[serde(rename = "stale-while-revalidate")]
    StaleWhileRevalidate,
}

/// Runtime context passed to generators (`fig/autocomplete/generators/helpers.ts:11-16`).
pub(super) struct GeneratorContext<'a> {
    pub cwd: &'a Path,
    pub path_env: Option<&'a str>,
    /// Full token array starting with the command name, ending with the current token being typed
    /// (matching `tokenArray` in `state/generators.ts:31`).
    pub tokens: Vec<String>,
    /// Names of the arg's static suggestions (`git config` keys de-duplicate against them).
    pub existing_suggestions: Vec<String>,
}

impl<'a> GeneratorContext<'a> {
    pub(super) fn from_parsed(
        parsed: &ParsedLine<'_>,
        cwd: &'a Path,
        path_env: Option<&'a str>,
    ) -> Self {
        let mut tokens = Vec::with_capacity(parsed.args.len() + 2);
        tokens.push(parsed.command.to_string());
        for arg in &parsed.args {
            tokens.push((*arg).to_string());
        }
        tokens.push(parsed.current_token.to_string());
        Self {
            cwd,
            path_env,
            tokens,
            existing_suggestions: Vec::new(),
        }
    }

    pub(super) fn execute(&self, command: &str, args: &[&str]) -> Option<CommandOutput> {
        execute_command(command, args, self.cwd, self.path_env, None).ok()
    }

    /// `Fig.ShellContext.environmentVariables`: our environment with the terminal's `PATH`.
    pub(super) fn env_vars(&self) -> Vec<(String, String)> {
        let mut vars: Vec<(String, String)> = std::env::vars_os()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned()))
            .collect();
        if let Some(path) = self.path_env
            && let Some((_, v)) = vars.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        {
            *v = path.to_string();
        }
        vars
    }
}

/// Output of a generator hook before mapping to `Completion`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct GeneratorSuggestion {
    pub name: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub kind: Option<CompletionKind>,
    pub hidden: bool,
}

impl GeneratorSuggestion {
    pub(super) fn simple(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    pub(super) fn described(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            description: Some(description.into()),
            ..Self::simple(name)
        }
    }
}

/// Output of running a subprocess command (`fig/execute.ts:45-49`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CommandOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ExecError {
    Spawn(String),
    Timeout,
}

/// Cleans subprocess stdout/stderr matching Code-OSS `execute.ts:10-15`.
pub(super) fn clean_output(output: &str) -> String {
    let normalized = output.replace("\r\n", "\n").replace("\x1b[?25h", "");
    normalized.trim_matches('\n').to_string()
}

/// Resolves `command` against an explicit `PATH` override so tests and custom environments
/// find `.exe`/`.cmd`/`.bat` executables without mutating process-global `PATH`.
fn resolve_command_on_path(command: &str, path_env: Option<&str>) -> PathBuf {
    let raw = Path::new(command);
    if raw.components().count() > 1 || raw.is_absolute() {
        return raw.to_path_buf();
    }
    let Some(path_str) = path_env else {
        return raw.to_path_buf();
    };
    #[cfg(windows)]
    let exts: &[&str] = if raw.extension().is_some() {
        &[""]
    } else {
        // The bare name last: `npm`, `yarn` and `code` ship an extensionless shell script
        // next to their `.cmd`, which Windows cannot execute.
        &[".exe", ".cmd", ".bat", ".com", ""]
    };
    #[cfg(not(windows))]
    let exts: &[&str] = &[""];

    for dir in std::env::split_paths(path_str) {
        for ext in exts {
            let candidate = if ext.is_empty() {
                dir.join(command)
            } else {
                dir.join(format!("{command}{ext}"))
            };
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    raw.to_path_buf()
}

/// Spawns `command` with `args`, `cwd`, optional `PATH` override, and timeout.
/// Matches Code-OSS `executeCommandTimeout` (`execute.ts:17-54`) and `spawnHelper2` (`shell/common.ts:36-56`).
pub(super) fn execute_command(
    command: &str,
    args: &[&str],
    cwd: &Path,
    path_env: Option<&str>,
    timeout_ms: Option<u64>,
) -> Result<CommandOutput, ExecError> {
    let resolved = resolve_command_on_path(command, path_env);
    let mut cmd = Command::new(&resolved);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(p) = path_env {
        cmd.env("PATH", p);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| ExecError::Spawn(format!("{command}: {e}")))?;

    // Drain stdout and stderr on dedicated threads so large outputs never deadlock the pipe.
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let stderr_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let effective_ms = timeout_ms.unwrap_or(DEFAULT_EXEC_TIMEOUT_MS);
    let deadline = Instant::now() + Duration::from_millis(effective_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    // Detach reader threads on timeout so grandchildren holding handles cannot hang us.
                    return Err(ExecError::Timeout);
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(ExecError::Spawn(e.to_string()));
            }
        }
    };

    let raw_stdout = stdout_handle.join().unwrap_or_default();
    let raw_stderr = stderr_handle.join().unwrap_or_default();

    Ok(CommandOutput {
        status: status.code().unwrap_or(-1),
        stdout: clean_output(&raw_stdout),
        stderr: clean_output(&raw_stderr),
    })
}

/// Evaluates whether a generator should re-run on a token change, matching
/// Code-OSS `autocomplete/state/generators.ts:134-180`.
#[allow(dead_code)]
pub(super) fn should_trigger(
    trigger: Option<&GeneratorTrigger>,
    generator_id: &str,
    new_token: &str,
    old_token: &str,
) -> bool {
    match trigger {
        None => false,
        Some(GeneratorTrigger::Delimiter(delim)) => {
            new_token.rfind(delim.as_str()) != old_token.rfind(delim.as_str())
        }
        Some(GeneratorTrigger::Rule(TriggerRule::Change)) => new_token != old_token,
        Some(GeneratorTrigger::Rule(TriggerRule::Threshold { length })) => {
            new_token.len() > *length && old_token.len() <= *length
        }
        Some(GeneratorTrigger::Rule(TriggerRule::Match { string })) => {
            let new_idx = string.iter().position(|s| s == new_token);
            let old_idx = string.iter().position(|s| s == old_token);
            new_idx != old_idx
        }
        Some(GeneratorTrigger::Rule(TriggerRule::Fn)) => match generator_id {
            // `apt.ts:5-6`
            "apt:packages" => {
                new_token.is_empty() || (old_token.is_empty() && !new_token.is_empty())
            }
            // `npm.ts:104-115`
            "npm:npmSearchGenerator" | "yarn:npmSearchGenerator" | "pnpm:npmSearchGenerator" => {
                if old_token.starts_with('@') {
                    !(old_token.matches('@').count() > 1 && new_token.matches('@').count() > 1)
                } else {
                    !(old_token.contains('@') && new_token.contains('@'))
                }
            }
            // `npm.ts:162`
            "npm:dependenciesGenerator" => new_token == "-g" || new_token == "--global",
            "cargo:searchGenerator" => {
                // `cargo.ts:340-346`
                let at_old = old_token.find('@');
                let at_new = new_token.find('@');
                (at_old.is_none() && at_new.is_none()) || at_old != at_new
            }
            "docker:dockerHubSearch"
            | "docker:build:--target"
            | "docker:builder:build:--target"
            | "docker:image:build:--target" => true,
            _ => new_token != old_token,
        },
    }
}

// --- Generator result cache (`cache.ts:6-92`, `helpers.ts:31-58`) ---

struct CacheEntry {
    value: Vec<GeneratorSuggestion>,
    fetched_at: Instant,
    refreshing: bool,
}

fn generator_cache() -> &'static Mutex<HashMap<String, CacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(test)]
pub(super) fn clear_cache() {
    if let Ok(mut guard) = generator_cache().lock() {
        guard.clear();
    }
}

fn build_cache_key(
    cache: &GeneratorCache,
    default_key: &str,
    cwd: &Path,
) -> String {
    let dir_part = if cache.cache_by_directory {
        cwd.to_string_lossy()
    } else {
        std::borrow::Cow::Borrowed("")
    };
    let key_part = cache.cache_key.as_deref().unwrap_or(default_key);
    format!("{dir_part},{key_part}")
}

fn run_with_cache<F>(
    spec: &GeneratorSpec,
    ctx: &GeneratorContext<'_>,
    default_key: &str,
    run: F,
) -> Vec<GeneratorSuggestion>
where
    F: FnOnce() -> Vec<GeneratorSuggestion>,
{
    let Some(cache) = spec.cache.as_ref() else {
        return run();
    };
    let ttl = Duration::from_millis(cache.ttl.unwrap_or(0));
    let strategy = cache
        .strategy
        .unwrap_or(CacheStrategy::StaleWhileRevalidate);
    let key = build_cache_key(cache, default_key, ctx.cwd);

    if let Ok(mut guard) = generator_cache().lock()
        && let Some(entry) = guard.get_mut(&key)
    {
        let fresh = entry.fetched_at.elapsed() <= ttl;
        if fresh {
            return entry.value.clone();
        }
        if strategy == CacheStrategy::StaleWhileRevalidate && entry.refreshing {
            return entry.value.clone();
        }
        if strategy == CacheStrategy::StaleWhileRevalidate {
            entry.refreshing = true;
        }
    }

    let result = run();
    if let Ok(mut guard) = generator_cache().lock() {
        guard.insert(
            key,
            CacheEntry {
                value: result.clone(),
                fetched_at: Instant::now(),
                refreshing: false,
            },
        );
    }
    result
}

// --- Execution & hook dispatch ---

/// Resolves the command + args + timeout to run for a script-based generator.
fn resolve_script_command(
    spec: &GeneratorSpec,
    ctx: &GeneratorContext<'_>,
) -> Option<(String, Vec<String>, u64)> {
    // Matches `scriptSuggestionsGenerator.ts:17,59-63`: `Math.max(defaultTimeout, scriptTimeout ?? 0, input.timeout ?? 0)`.
    let base_timeout = DEFAULT_SCRIPT_TIMEOUT_MS.max(spec.script_timeout.unwrap_or(0));

    if let Some(script) = &spec.script {
        return match script {
            GeneratorScript::Argv(argv) => {
                let first = argv.first()?.clone();
                let rest = argv[1..].to_vec();
                Some((first, rest, base_timeout))
            }
            GeneratorScript::Shell(cmd_str) => {
                // Run string scripts through `sh -c` (or `bash -c`).
                let shell = if cfg!(windows) { "bash" } else { "sh" };
                Some((shell.to_string(), vec!["-c".to_string(), cmd_str.clone()], base_timeout))
            }
            GeneratorScript::Command {
                command,
                args,
                timeout,
            } => {
                let t = base_timeout.max(timeout.unwrap_or(0));
                Some((command.clone(), args.clone(), t))
            }
        };
    }

    if spec.script_fn.is_some() {
        let argv = resolve_dynamic_script_hook(&spec.id, ctx)?;
        let first = argv.first()?.clone();
        let rest = argv[1..].to_vec();
        return Some((first, rest, base_timeout));
    }

    None
}

/// Runs a single generator spec and returns its suggestions.
/// Returns `None` if the generator has no consumer for its output.
pub(super) fn run_generator(
    spec: &GeneratorSpec,
    ctx: &GeneratorContext<'_>,
) -> Option<Vec<GeneratorSuggestion>> {
    // 1. Custom generator hooks (`customSuggestionsGenerator.ts:14-59`).
    if spec.custom.is_some() {
        if !has_custom_hook(&spec.id) {
            return None;
        }
        let default_key = format!("{}::{}", spec.id, ctx.tokens.join(" "));
        let suggestions = run_with_cache(spec, ctx, &default_key, || {
            run_custom_hook(&spec.id, ctx).unwrap_or_default()
        });
        return Some(suggestions);
    }

    // 2. Script generators (`scriptSuggestionsGenerator.ts:14-100`).
    if spec.script.is_some() || spec.script_fn.is_some() {
        // Only spawn if we actually have a consumer (`splitOn` or a registered `postProcess` hook).
        let has_split = spec.split_on.as_deref().is_some_and(|s| !s.is_empty());
        let has_pp = spec.post_process.is_some() && has_post_process_hook(&spec.id);
        if !has_split && !has_pp {
            return None;
        }

        let Some((command, args, timeout_ms)) = resolve_script_command(spec, ctx) else {
            return Some(Vec::new());
        };
        let default_key = format!("{command} {}", args.join(" "));
        let suggestions = run_with_cache(spec, ctx, &default_key, || {
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let output = match generators_npm::package_json_script_output(&args, ctx.cwd) {
                Some(stdout) => CommandOutput {
                    status: 0,
                    stdout,
                    stderr: String::new(),
                },
                None => {
                    let Ok(output) = execute_command(&command, &arg_refs, ctx.cwd, ctx.path_env, Some(timeout_ms)) else {
                        return Vec::new();
                    };
                    output
                }
            };
            if let Some(delim) = spec.split_on.as_deref().filter(|s| !s.is_empty()) {
                // Matches `scriptSuggestionsGenerator.ts:77-78`.
                let trimmed = output.stdout.trim();
                if trimmed.is_empty() {
                    Vec::new()
                } else {
                    trimmed
                        .split(delim)
                        .filter(|s| !s.is_empty())
                        .map(GeneratorSuggestion::simple)
                        .collect()
                }
            } else {
                run_post_process_hook(&spec.id, &output.stdout, ctx).unwrap_or_default()
            }
        });
        return Some(suggestions);
    }

    None
}

/// Runs `generateSpec` hooks for specs that declare `hasGenerateSpec: true`.
pub(super) fn run_generate_spec(
    spec_stem: &str,
    ctx: &GeneratorContext<'_>,
) -> Vec<GeneratorSuggestion> {
    match spec_stem {
        "cargo" => generators_cargo::generate_spec(ctx),
        "git" => git_generators::generate_spec(ctx),
        _ => Vec::new(),
    }
}

/// Converts generator suggestions into `Completion` items (`figInterface.ts:240-256`).
pub(super) fn push_generator_suggestions(
    suggestions: Vec<GeneratorSuggestion>,
    default_kind: CompletionKind,
    parsed: &ParsedLine<'_>,
    out: &mut Vec<Completion>,
) {
    for item in suggestions {
        if item.hidden || item.name.is_empty() {
            continue;
        }
        let doc = item.description.filter(|d| !d.is_empty());
        let detail = item
            .display_name
            .filter(|d| !d.is_empty())
            .or_else(|| doc.clone());
        out.push(Completion {
            label: item.name,
            detail,
            documentation: doc,
            kind: item.kind.unwrap_or(default_kind),
            replacement_start: parsed.replacement_start,
            replacement_len: parsed.replacement_len,
        });
    }
}

// --- Hook registry keyed by `"<spec>:<generatorName>"` ---

fn spec_of(id: &str) -> &str {
    id.split_once(':').map_or(id, |(spec, _)| spec)
}

#[cfg(test)]
pub(super) fn has_script_hook(id: &str) -> bool {
    match spec_of(id) {
        "docker" => generators_docker::has_script(id),
        "docker-compose" => generators_docker_compose::has_script(id),
        "yarn" => generators_yarn::has_script(id),
        _ => false,
    }
}

fn resolve_dynamic_script_hook(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<String>> {
    match spec_of(id) {
        "docker" => generators_docker::resolve_script(id, ctx),
        "docker-compose" => generators_docker_compose::resolve_script(id, ctx),
        "yarn" => generators_yarn::resolve_script(id, ctx),
        _ => None,
    }
}

#[cfg(test)]
pub(super) fn has_alias_hook(id: &str) -> bool {
    matches!(id, "git:alias" | "gh:alias") || generators_yarn::has_alias(id)
}

/// Runs a `parserDirectives.alias` function hook.
pub(super) fn run_alias_hook(id: &str, token: &str, ctx: &GeneratorContext<'_>) -> Option<String> {
    match id {
        "git:alias" => git_generators::resolve_alias(token, ctx),
        "gh:alias" => generators_gh::resolve_alias(token, ctx),
        _ if generators_yarn::has_alias(id) => generators_yarn::resolve_alias(token, ctx),
        _ => None,
    }
}

pub(super) fn has_post_process_hook(id: &str) -> bool {
    match spec_of(id) {
        "apt" => generators_apt::has_post_process(id),
        "azd" => generators_azd::has_post_process(id),
        "brew" => generators_brew::has_post_process(id),
        "bundle" => generators_bundle::has_post_process(id),
        "cargo" => generators_cargo::has_post_process(id),
        "code" | "code-insiders" | "code-tunnel" | "code-tunnel-insiders" => {
            generators_code::has_post_process(id)
        }
        "docker" => generators_docker::has_post_process(id),
        "gh" => generators_gh::has_post_process(id),
        "git" => git_generators::has_post_process(id),
        "id" => generators_id::has_post_process(id),
        "kill" => generators_kill::has_post_process(id),
        "killall" => generators_killall::has_post_process(id),
        "lsof" => generators_lsof::has_post_process(id),
        "mount" => generators_mount::has_post_process(id),
        "npm" => generators_npm::has_post_process(id),
        "npx" => generators_npx::has_post_process(id),
        "pnpm" => generators_pnpm::has_post_process(id),
        "which" => generators_which::has_post_process(id),
        "yarn" => generators_yarn::has_post_process(id),
        "yo" => generators_yo::has_post_process(id),
        _ => false,
    }
}

pub(super) fn run_post_process_hook(
    id: &str,
    stdout: &str,
    ctx: &GeneratorContext<'_>,
) -> Option<Vec<GeneratorSuggestion>> {
    match spec_of(id) {
        "apt" => generators_apt::post_process(id, stdout),
        "azd" => generators_azd::post_process(id, stdout),
        "brew" => generators_brew::post_process(id, stdout, ctx),
        "bundle" => generators_bundle::post_process(id, stdout),
        "cargo" => generators_cargo::post_process(id, stdout, ctx),
        "code" | "code-insiders" | "code-tunnel" | "code-tunnel-insiders" => {
            generators_code::post_process(id, stdout)
        }
        "docker" => generators_docker::post_process(id, stdout, ctx),
        "gh" => generators_gh::post_process(id, stdout),
        "git" => git_generators::post_process(id, stdout, ctx),
        "id" => generators_id::post_process(id, stdout),
        "kill" => generators_kill::post_process(id, stdout),
        "killall" => generators_killall::post_process(id, stdout),
        "lsof" => generators_lsof::post_process(id, stdout, ctx),
        "mount" => generators_mount::post_process(id, stdout),
        "npm" => generators_npm::post_process(id, stdout),
        "npx" => generators_npx::post_process(id, stdout),
        "pnpm" => generators_pnpm::post_process(id, stdout, ctx),
        "which" => generators_which::post_process(id, stdout),
        "yarn" => generators_yarn::post_process(id, stdout, ctx),
        "yo" => generators_yo::post_process(id, stdout),
        _ => None,
    }
}

pub(super) fn has_custom_hook(id: &str) -> bool {
    match spec_of(id) {
        "apt" => generators_apt::has_custom(id),
        "azd" => generators_azd::has_custom(id),
        "brew" => generators_brew::has_custom(id),
        "cargo" => generators_cargo::has_custom(id),
        "chown" => generators_chown::has_custom(id),
        "dd" => generators_dd::has_custom(id),
        "echo" => generators_echo::has_custom(id),
        "env" => generators_env::has_custom(id),
        "gh" => generators_gh::has_custom(id),
        "git" => git_generators::has_custom(id),
        "npm" => generators_npm::has_custom(id),
        "pnpm" => generators_pnpm::has_custom(id),
        "rsync" | "scp" | "ssh" => generators_ssh::has_custom(id),
        "yarn" => generators_yarn::has_custom(id),
        _ => false,
    }
}

pub(super) fn run_custom_hook(
    id: &str,
    ctx: &GeneratorContext<'_>,
) -> Option<Vec<GeneratorSuggestion>> {
    match spec_of(id) {
        "apt" => generators_apt::custom(id, ctx),
        "azd" => generators_azd::custom(id, ctx),
        "brew" => generators_brew::custom(id, ctx),
        "cargo" => generators_cargo::custom(id, ctx),
        "chown" => generators_chown::custom(id, ctx),
        "dd" => generators_dd::custom(id),
        "echo" => generators_echo::custom(id, ctx),
        "env" => generators_env::custom(id, ctx),
        "gh" => generators_gh::custom(id, ctx),
        "git" => git_generators::custom(id, ctx),
        "npm" => generators_npm::custom(id, ctx),
        "pnpm" => generators_pnpm::custom(id, ctx),
        "rsync" | "scp" | "ssh" => generators_ssh::custom(id, ctx),
        "yarn" => generators_yarn::custom(id, ctx),
        _ => None,
    }
}
