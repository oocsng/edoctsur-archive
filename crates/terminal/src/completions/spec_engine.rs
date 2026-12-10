//! Generic JSON-driven command spec loader and completion engine for Code-OSS
//! `terminal-suggest` Fig specs (`assets/terminal/specs/*.json`).
//!
//! Ported behaviour from Code-OSS:
//! - Spec registration & lookup: `extensions/terminal-suggest/src/terminalSuggestMain.ts:58-74`
//!   and `extensions/terminal-suggest/src/upstreamSpecs.ts:7-107`
//! - Subcommand/option/arg completion kinds, `<arg>` / `[<arg>]` detail formatting,
//!   and template -> `show_files` / `show_directories` mapping:
//!   `extensions/terminal-suggest/src/fig/figInterface.ts:259-325`
//! - Local-file `package.json` generators (no subprocesses, no network):
//!   - `npmScriptsGenerator` (`npm.ts:206-252`)
//!   - `dependenciesGenerator` local branch (`npm.ts:161-191`, `yarn.ts:140-175`)
//!   - `workspaceGenerator` (`npm.ts:123-158`)

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use serde::Deserialize;

use super::generators::{
    GeneratorContext, GeneratorSpec, push_generator_suggestions, run_alias_hook,
    run_generate_spec, run_generator,
};
use super::specs::{SpecResult, strip_exe_ext};
use super::tokens::ParsedLine;
use super::{Completion, CompletionKind};

/// A Fig command or subcommand specification loaded from `assets/terminal/specs/<name>.json`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpecNode {
    #[serde(default)]
    pub name: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub subcommands: Vec<SpecNode>,
    #[serde(default)]
    pub options: Vec<OptionSpec>,
    #[serde(default)]
    pub args: Vec<ArgSpec>,
    #[serde(default)]
    pub additional_suggestions: Vec<SuggestionItem>,
    #[serde(default)]
    pub load_spec: Option<String>,
    #[serde(default)]
    pub has_generate_spec: bool,
}

/// A Fig option or flag specification.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OptionSpec {
    #[serde(default)]
    pub name: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub args: Vec<ArgSpec>,
    #[serde(default)]
    pub is_repeatable: bool,
    #[serde(default)]
    pub is_persistent: bool,
    #[serde(default)]
    pub exclusive_on: Vec<String>,
    #[serde(default)]
    pub hidden: bool,
}

/// A Fig positional or option argument specification.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ArgSpec {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub suggestions: Vec<SuggestionItem>,
    #[serde(default)]
    pub template: Vec<String>,
    #[serde(default)]
    pub generators: Vec<GeneratorSpec>,
    #[serde(default)]
    pub is_optional: bool,
    #[serde(default)]
    pub is_variadic: bool,
    #[serde(default)]
    pub is_command: bool,
    #[serde(default)]
    pub load_spec: Option<String>,
    #[serde(default)]
    pub parser_directives: Option<ParserDirectives>,
}

/// `Fig.Arg.parserDirectives`: a literal alias value, or the id of a Rust alias hook.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ParserDirectives {
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub alias_fn: Option<String>,
}

/// A static suggestion entry from a Fig spec.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SuggestionItem {
    #[serde(default)]
    pub name: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub hidden: bool,
}

/// Resolves the `assets/terminal/specs` directory using the same precedence as
/// `crates/workbench/src/resources.rs:8-27` (`EDOCTSUR_RESOURCES` -> `<exe>/resources`
/// -> repo `assets/`).
pub(super) fn specs_dir() -> PathBuf {
    let base = if let Some(dir) = std::env::var_os("EDOCTSUR_RESOURCES")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        dir
    } else if let Some(exe_resources) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("resources")))
        .filter(|p| p.is_dir())
    {
        exe_resources
    } else {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets")
    };
    base.join("terminal").join("specs")
}

fn spec_index() -> &'static HashMap<String, String> {
    static INDEX: OnceLock<HashMap<String, String>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let path = specs_dir().join("index.json");
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<HashMap<String, String>>(&raw).ok())
            .unwrap_or_default()
    })
}

pub(super) fn load_spec(name: &str) -> Option<Arc<SpecNode>> {
    let key = name.to_ascii_lowercase();
    let stem = spec_index().get(&key)?;

    static CACHE: OnceLock<RwLock<HashMap<String, Option<Arc<SpecNode>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));

    if let Ok(guard) = cache.read()
        && let Some(cached) = guard.get(stem)
    {
        return cached.clone();
    }

    let path = specs_dir().join(format!("{stem}.json"));
    let loaded = fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<SpecNode>(&raw).ok())
        .map(Arc::new);

    if let Ok(mut guard) = cache.write() {
        guard.insert(stem.clone(), loaded.clone());
    }
    loaded
}

/// Evaluates a JSON-backed command spec for `cmd` (already stripped of exe extension & lowercased).
pub(super) fn complete_json_spec_with_env(
    cmd: &str,
    parsed: &ParsedLine<'_>,
    cwd: Option<&Path>,
    path_env: Option<&str>,
) -> Option<SpecResult> {
    let root = load_spec(cmd)?;
    let stem = spec_index()
        .get(&cmd.to_ascii_lowercase())
        .map(String::as_str)
        .unwrap_or(cmd);
    Some(eval_node(
        &root,
        stem,
        &parsed.args,
        Vec::new(),
        parsed,
        cwd,
        path_env,
        0,
    ))
}

const MAX_SPEC_DEPTH: usize = 4;

#[allow(clippy::too_many_arguments)]
fn eval_node(
    root: &SpecNode,
    spec_stem: &str,
    args: &[&str],
    mut persistent_opts: Vec<OptionSpec>,
    parsed: &ParsedLine<'_>,
    cwd: Option<&Path>,
    path_env: Option<&str>,
    depth: usize,
) -> SpecResult {
    let mut node = root;
    let mut pending_opt: Option<(OptionSpec, usize)> = None;
    let mut positional_idx: usize = 0;
    let mut after_double_dash = false;
    let mut used_flags: Vec<&str> = Vec::new();

    for (i, &arg) in args.iter().enumerate() {
        if let Some((opt, arg_idx)) = pending_opt.take()
            && !arg.starts_with('-')
        {
            let next_idx = arg_idx + 1;
            if next_idx < opt.args.len() {
                pending_opt = Some((opt, next_idx));
            }
            continue;
        }

        if arg == "--" {
            after_double_dash = true;
            break;
        }

        if arg.starts_with('-') {
            used_flags.push(arg);
            let matched = node
                .options
                .iter()
                .chain(persistent_opts.iter())
                .find(|o| o.name.iter().any(|n| n == arg));
            if let Some(opt) = matched
                && !opt.args.is_empty()
            {
                pending_opt = Some((opt.clone(), 0));
            }
            continue;
        }

        // Check for a matching subcommand on the active node.
        if let Some(sub) = node
            .subcommands
            .iter()
            .find(|s| s.name.iter().any(|n| n == arg))
        {
            collect_persistent(&node.options, &mut persistent_opts);
            used_flags.clear();
            positional_idx = 0;

            if depth < MAX_SPEC_DEPTH
                && let Some(target) = sub.load_spec.as_deref()
                && let Some(loaded) = load_spec(target)
            {
                collect_persistent(&sub.options, &mut persistent_opts);
                return eval_node(
                    &loaded,
                    target,
                    &args[i + 1..],
                    persistent_opts,
                    parsed,
                    cwd,
                    path_env,
                    depth + 1,
                );
            }
            node = sub;
            continue;
        }

        // Alias expansion (`parseArguments.ts:967-995`): replace the token with the alias
        // value and re-parse from the same state. `depth` bounds alias cycles.
        if depth < MAX_SPEC_DEPTH
            && let Some(dir) = cwd
            && let Some(directives) = active_positional_arg(&node.args, positional_idx)
                .and_then(|a| a.parser_directives.as_ref())
            && let Some(value) = directives.alias.clone().or_else(|| {
                let ctx = GeneratorContext::from_parsed(parsed, dir, path_env);
                run_alias_hook(directives.alias_fn.as_deref()?, arg, &ctx)
            })
        {
            let words = split_alias(&value);
            // `args` is always a suffix of `parsed.args`; generators must see the expanded line.
            let at = parsed.args.len() - args.len() + i;
            let mut expanded = parsed.clone();
            let mut full: Vec<&str> = parsed.args.clone();
            full.splice(at..=at, words.iter().map(String::as_str));
            expanded.args = full;
            return eval_node(
                node,
                spec_stem,
                &expanded.args[at..],
                persistent_opts,
                &expanded,
                cwd,
                path_env,
                depth + 1,
            );
        }

        // Handle `isCommand: true` wrapper args (e.g. `sudo <cmd> ...`) or arg-level `loadSpec`.
        if depth < MAX_SPEC_DEPTH
            && let Some(active_arg) = active_positional_arg(&node.args, positional_idx)
        {
            let delegated = if let Some(target) = active_arg.load_spec.as_deref() {
                load_spec(target)
            } else if active_arg.is_command {
                load_spec(&strip_exe_ext(arg).to_ascii_lowercase())
            } else {
                None
            };
            if let Some(loaded) = delegated {
                let next_stem = active_arg
                    .load_spec
                    .as_deref()
                    .unwrap_or_else(|| strip_exe_ext(arg));
                return eval_node(
                    &loaded,
                    next_stem,
                    &args[i + 1..],
                    Vec::new(),
                    parsed,
                    cwd,
                    path_env,
                    depth + 1,
                );
            }
        }

        positional_idx += 1;
    }

    let mut items = Vec::new();
    let active_options = collect_active_options(&node.options, &persistent_opts);

    // 1. Completing the value of a preceding option (`--omit `, `--color `, `-w `, ...).
    if let Some((opt, arg_idx)) = pending_opt
        && !parsed.current_token.starts_with('-')
    {
        let mut show_files = false;
        let mut show_directories = false;
        if let Some(arg_spec) = active_positional_arg(&opt.args, arg_idx) {
            push_suggestions(
                &arg_spec.suggestions,
                CompletionKind::OptionValue,
                parsed,
                &mut items,
            );
            run_arg_generators(
                &arg_spec.generators,
                &arg_spec.suggestions,
                CompletionKind::OptionValue,
                parsed,
                cwd,
                path_env,
                &mut items,
            );
            apply_templates(&arg_spec.template, &mut show_files, &mut show_directories);
        }
        return SpecResult {
            items,
            show_files,
            show_directories,
            is_cd_command: false,
        };
    }

    // 2. Completing a flag/option (`--`, `-`).
    if parsed.current_token.starts_with('-') && !after_double_dash {
        push_options(&active_options, &used_flags, parsed, &mut items);
        return SpecResult {
            items,
            show_files: false,
            show_directories: false,
            is_cd_command: false,
        };
    }

    // 3. Normal argument position: subcommands, positional arg suggestions/generators, options.
    push_subcommands(&node.subcommands, parsed, &mut items);
    push_suggestions(
        &node.additional_suggestions,
        CompletionKind::Argument,
        parsed,
        &mut items,
    );

    let mut show_files = false;
    let mut show_directories = false;
    if let Some(arg_spec) = active_positional_arg(&node.args, positional_idx) {
        push_suggestions(
            &arg_spec.suggestions,
            CompletionKind::Argument,
            parsed,
            &mut items,
        );
        run_arg_generators(
            &arg_spec.generators,
            &arg_spec.suggestions,
            CompletionKind::Argument,
            parsed,
            cwd,
            path_env,
            &mut items,
        );
        apply_templates(&arg_spec.template, &mut show_files, &mut show_directories);
    }

    if node.has_generate_spec
        && let Some(dir) = cwd
    {
        let ctx = GeneratorContext::from_parsed(parsed, dir, path_env);
        let existing: HashSet<String> = items.iter().map(|i| i.label.clone()).collect();
        let dyn_items: Vec<_> = run_generate_spec(spec_stem, &ctx)
            .into_iter()
            .filter(|s| !existing.contains(&s.name))
            .collect();
        push_generator_suggestions(dyn_items, CompletionKind::Argument, parsed, &mut items);
    }

    if !after_double_dash {
        push_options(&active_options, &used_flags, parsed, &mut items);
    }

    SpecResult {
        items,
        show_files,
        show_directories,
        is_cd_command: false,
    }
}

/// Splits an alias value into words, keeping quoted spaces together.
fn split_alias(value: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    for c in value.chars() {
        match quote {
            None if c.is_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                continue;
            }
            None if c == '"' || c == '\'' => quote = Some(c),
            Some(q) if c == q => quote = None,
            _ => {}
        }
        word.push(c);
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

fn collect_persistent(options: &[OptionSpec], out: &mut Vec<OptionSpec>) {
    for opt in options {
        if opt.is_persistent
            && let Some(first) = opt.name.first()
            && !out.iter().any(|e| e.name.contains(first))
        {
            out.push(opt.clone());
        }
    }
}

fn collect_active_options<'a>(
    local: &'a [OptionSpec],
    persistent: &'a [OptionSpec],
) -> Vec<&'a OptionSpec> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out = Vec::with_capacity(local.len() + persistent.len());
    for opt in local.iter().chain(persistent.iter()) {
        if opt.hidden {
            continue;
        }
        if let Some(first) = opt.name.first()
            && seen.insert(first.as_str())
        {
            out.push(opt);
        }
    }
    out
}

fn active_positional_arg(args: &[ArgSpec], index: usize) -> Option<&ArgSpec> {
    if index < args.len() {
        Some(&args[index])
    } else {
        args.last().filter(|a| a.is_variadic)
    }
}

fn apply_templates(templates: &[String], show_files: &mut bool, show_directories: &mut bool) {
    for tmpl in templates {
        match tmpl.as_str() {
            "filepaths" => {
                *show_files = true;
                *show_directories = true;
            }
            "folders" => {
                *show_directories = true;
            }
            _ => {}
        }
    }
}

fn push_subcommands(
    subcommands: &[SpecNode],
    parsed: &ParsedLine<'_>,
    out: &mut Vec<Completion>,
) {
    for sub in subcommands {
        let doc = (!sub.description.is_empty()).then(|| sub.description.clone());
        for name in &sub.name {
            out.push(Completion {
                label: name.clone(),
                detail: doc.clone(),
                documentation: doc.clone(),
                kind: CompletionKind::Method,
                replacement_start: parsed.replacement_start,
                replacement_len: parsed.replacement_len,
            });
        }
    }
}

fn parse_suggestion_kind(raw: Option<&str>) -> Option<CompletionKind> {
    match raw? {
        "commit" => Some(CompletionKind::Commit),
        "branch" => Some(CompletionKind::Branch),
        "tag" => Some(CompletionKind::Tag),
        "stash" => Some(CompletionKind::Stash),
        "remote" => Some(CompletionKind::Remote),
        "pullRequest" => Some(CompletionKind::PullRequest),
        "pullRequestDone" => Some(CompletionKind::PullRequestDone),
        _ => None,
    }
}

fn push_suggestions(
    suggestions: &[SuggestionItem],
    kind: CompletionKind,
    parsed: &ParsedLine<'_>,
    out: &mut Vec<Completion>,
) {
    for item in suggestions {
        if item.hidden {
            continue;
        }
        let doc = (!item.description.is_empty()).then(|| item.description.clone());
        let item_kind = parse_suggestion_kind(item.kind.as_deref()).unwrap_or(kind);
        for name in &item.name {
            out.push(Completion {
                label: name.clone(),
                detail: doc.clone(),
                documentation: doc.clone(),
                kind: item_kind,
                replacement_start: parsed.replacement_start,
                replacement_len: parsed.replacement_len,
            });
        }
    }
}

/// Formats option items matching Code-OSS `figInterface.ts:279-325`.
fn push_options(
    options: &[&OptionSpec],
    used_flags: &[&str],
    parsed: &ParsedLine<'_>,
    out: &mut Vec<Completion>,
) {
    for &opt in options {
        if !opt.is_repeatable && opt.name.iter().any(|n| used_flags.contains(&n.as_str())) {
            continue;
        }
        if opt
            .exclusive_on
            .iter()
            .any(|ex| used_flags.contains(&ex.as_str()))
        {
            continue;
        }
        let kind = if opt.args.is_empty() {
            CompletionKind::Flag
        } else {
            CompletionKind::Option
        };
        let doc = (!opt.description.is_empty()).then(|| opt.description.clone());
        let arg_detail = format_option_args(&opt.args);
        let detail = arg_detail.or_else(|| doc.clone());

        for name in &opt.name {
            out.push(Completion {
                label: name.clone(),
                detail: detail.clone(),
                documentation: doc.clone(),
                kind,
                replacement_start: parsed.replacement_start,
                replacement_len: parsed.replacement_len,
            });
        }
    }
}

/// Matches `figInterface.ts:296-310`: `' ' + args.map(e => optional ? `[<${name}>]` : `<${name}>`).join(' ')`.
fn format_option_args(args: &[ArgSpec]) -> Option<String> {
    if args.is_empty() || args.iter().any(|a| a.name.is_empty()) {
        return None;
    }
    let parts: Vec<String> = args
        .iter()
        .map(|a| {
            if a.is_optional {
                format!("[<{}>]", a.name)
            } else {
                format!("<{}>", a.name)
            }
        })
        .collect();
    Some(format!(" {}", parts.join(" ")))
}

// --- Local-file generator hooks (no subprocesses, no network) ---

fn run_arg_generators(
    generators: &[GeneratorSpec],
    existing_suggestions: &[SuggestionItem],
    kind: CompletionKind,
    parsed: &ParsedLine<'_>,
    cwd: Option<&Path>,
    path_env: Option<&str>,
    out: &mut Vec<Completion>,
) {
    let Some(cwd) = cwd else {
        return;
    };
    let mut ctx = GeneratorContext::from_parsed(parsed, cwd, path_env);
    ctx.existing_suggestions = existing_suggestions
        .iter()
        .flat_map(|s| s.name.iter().cloned())
        .collect();
    for spec in generators {
        if let Some(suggestions) = run_generator(spec, &ctx) {
            push_generator_suggestions(suggestions, kind, parsed, out);
            continue;
        }
        let short_name = spec.id.rsplit(':').next().unwrap_or(&spec.id);
        match short_name {
            "npmScriptsGenerator" => {
                for (name, desc) in read_npm_scripts(cwd) {
                    let doc = (!desc.is_empty()).then_some(desc);
                    out.push(Completion {
                        label: name,
                        detail: doc.clone(),
                        documentation: doc,
                        kind,
                        replacement_start: parsed.replacement_start,
                        replacement_len: parsed.replacement_len,
                    });
                }
            }
            "dependenciesGenerator" => {
                if !parsed.args.contains(&"-g") && !parsed.args.contains(&"--global") {
                    for (name, kind_desc) in read_npm_dependencies(cwd, &parsed.args) {
                        out.push(Completion {
                            label: name,
                            detail: Some(kind_desc.to_string()),
                            documentation: Some(kind_desc.to_string()),
                            kind,
                            replacement_start: parsed.replacement_start,
                            replacement_len: parsed.replacement_len,
                        });
                    }
                }
            }
            "workspaceGenerator" => {
                for ws in read_npm_workspaces(cwd) {
                    out.push(Completion {
                        label: ws,
                        detail: Some("Workspaces".to_string()),
                        documentation: Some("Workspaces".to_string()),
                        kind,
                        replacement_start: parsed.replacement_start,
                        replacement_len: parsed.replacement_len,
                    });
                }
            }
            _ => {}
        }
    }
}

/// Walks up from `cwd` to locate the nearest `package.json`, matching
/// `npmScriptsGenerator` (`extensions/terminal-suggest/src/completions/npm.ts:211-215`).
fn find_package_json(cwd: &Path) -> Option<PathBuf> {
    let mut cur = Some(cwd);
    while let Some(dir) = cur {
        let candidate = dir.join("package.json");
        if candidate.is_file() {
            return Some(candidate);
        }
        cur = dir.parent();
    }
    None
}

fn read_package_json(cwd: &Path) -> Option<serde_json::Value> {
    let path = find_package_json(cwd)?;
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Lists scripts from `package.json` (respecting optional `fig` description overrides),
/// matching `npmScriptsGenerator` (`extensions/terminal-suggest/src/completions/npm.ts:206-252`).
fn read_npm_scripts(cwd: &Path) -> Vec<(String, String)> {
    let Some(pkg) = read_package_json(cwd) else {
        return Vec::new();
    };
    let Some(scripts) = pkg.get("scripts").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    let fig = pkg.get("fig").and_then(|v| v.as_object());
    scripts
        .iter()
        .map(|(name, val)| {
            let default_desc = val.as_str().unwrap_or("");
            let override_desc = fig
                .and_then(|f| f.get(name))
                .and_then(|entry| entry.get("description"))
                .and_then(|d| d.as_str());
            let desc = override_desc.unwrap_or(default_desc).to_string();
            (name.clone(), desc)
        })
        .collect()
}

/// Lists local dependencies from `package.json`, matching the non-global branch of
/// `dependenciesGenerator` (`extensions/terminal-suggest/src/completions/npm.ts:161-191`).
fn read_npm_dependencies(cwd: &Path, used_args: &[&str]) -> Vec<(String, &'static str)> {
    let Some(pkg) = read_package_json(cwd) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (field, label) in [
        ("dependencies", "dependency"),
        ("devDependencies", "devDependency"),
        ("optionalDependencies", "optionalDependency"),
    ] {
        if let Some(obj) = pkg.get(field).and_then(|v| v.as_object()) {
            for name in obj.keys() {
                if !used_args.contains(&name.as_str())
                    && !out.iter().any(|(existing, _)| existing == name)
                {
                    out.push((name.clone(), label));
                }
            }
        }
    }
    out
}

/// Lists configured `workspaces` from `package.json`, matching `workspaceGenerator`
/// (`extensions/terminal-suggest/src/completions/npm.ts:123-158`).
fn read_npm_workspaces(cwd: &Path) -> Vec<String> {
    let Some(pkg) = read_package_json(cwd) else {
        return Vec::new();
    };
    let Some(arr) = pkg.get("workspaces").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}
