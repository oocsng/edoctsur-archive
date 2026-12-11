//! Auto-detected workspace tasks (npm, typescript, gulp, grunt, jake) and Configure Tasks templates.
//! Ported from Code-OSS:
//! - `extensions/npm/src/tasks.ts:94-365`
//! - `extensions/typescript-language-features/src/task/taskProvider.ts:200-280`
//! - `extensions/gulp/src/main.ts:165-235`
//! - `extensions/grunt/src/main.ts:32-200`
//! - `extensions/jake/src/main.ts:140-180`
//! - `src/vs/workbench/contrib/tasks/common/taskTemplates.ts:16-144`

use crate::tasks::config::{
    CommandOptions, CommandString, DependsOrder, PresentationOptions, ProblemMatcherSpec, RunOptions, TaskDef,
    TaskGroup, TaskGroupKind, TaskSource, TaskType,
};
use regex::Regex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Clone, Copy, Debug)]
pub struct TaskTemplate {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub content: &'static str,
}

/// Templates shown by `Configure Tasks...` when `.vscode/tasks.json` does not exist.
/// Source: Code-OSS `src/vs/workbench/contrib/tasks/common/taskTemplates.ts:16-144`.
pub const TASK_TEMPLATES: &[TaskTemplate] = &[
    TaskTemplate {
        id: "msbuild",
        label: "MSBuild",
        description: "Executes the build target",
        content: "{\n\t// See https://go.microsoft.com/fwlink/?LinkId=733558\n\t// for the documentation about the tasks.json format\n\t\"version\": \"2.0.0\",\n\t\"tasks\": [\n\t\t{\n\t\t\t\"label\": \"build\",\n\t\t\t\"type\": \"shell\",\n\t\t\t\"command\": \"msbuild\",\n\t\t\t\"args\": [\n\t\t\t\t// Ask msbuild to generate full paths for file names.\n\t\t\t\t\"/property:GenerateFullPaths=true\",\n\t\t\t\t\"/t:build\",\n\t\t\t\t// Do not generate summary otherwise it leads to duplicate errors in Problems panel\n\t\t\t\t\"/consoleloggerparameters:NoSummary\"\n\t\t\t],\n\t\t\t\"group\": \"build\",\n\t\t\t\"presentation\": {\n\t\t\t\t// Reveal the output only if unrecognized errors occur.\n\t\t\t\t\"reveal\": \"silent\"\n\t\t\t},\n\t\t\t// Use the standard MS compiler pattern to detect errors, warnings and infos\n\t\t\t\"problemMatcher\": \"$msCompile\"\n\t\t}\n\t]\n}\n",
    },
    TaskTemplate {
        id: "maven",
        label: "maven",
        description: "Executes common maven commands",
        content: "{\n\t// See https://go.microsoft.com/fwlink/?LinkId=733558\n\t// for the documentation about the tasks.json format\n\t\"version\": \"2.0.0\",\n\t\"tasks\": [\n\t\t{\n\t\t\t\"label\": \"verify\",\n\t\t\t\"type\": \"shell\",\n\t\t\t\"command\": \"mvn -B verify\",\n\t\t\t\"group\": \"build\"\n\t\t},\n\t\t{\n\t\t\t\"label\": \"test\",\n\t\t\t\"type\": \"shell\",\n\t\t\t\"command\": \"mvn -B test\",\n\t\t\t\"group\": \"test\"\n\t\t}\n\t]\n}\n",
    },
    TaskTemplate {
        id: "dotnetCore",
        label: ".NET Core",
        description: "Executes .NET Core build command",
        content: "{\n\t// See https://go.microsoft.com/fwlink/?LinkId=733558\n\t// for the documentation about the tasks.json format\n\t\"version\": \"2.0.0\",\n\t\"tasks\": [\n\t\t{\n\t\t\t\"label\": \"build\",\n\t\t\t\"command\": \"dotnet\",\n\t\t\t\"type\": \"shell\",\n\t\t\t\"args\": [\n\t\t\t\t\"build\",\n\t\t\t\t// Ask dotnet build to generate full paths for file names.\n\t\t\t\t\"/property:GenerateFullPaths=true\",\n\t\t\t\t// Do not generate summary otherwise it leads to duplicate errors in Problems panel\n\t\t\t\t\"/consoleloggerparameters:NoSummary\"\n\t\t\t],\n\t\t\t\"group\": \"build\",\n\t\t\t\"presentation\": {\n\t\t\t\t\"reveal\": \"silent\"\n\t\t\t},\n\t\t\t\"problemMatcher\": \"$msCompile\"\n\t\t}\n\t]\n}\n",
    },
    TaskTemplate {
        id: "externalCommand",
        label: "Others",
        description: "Example to run an arbitrary external command",
        content: "{\n\t// See https://go.microsoft.com/fwlink/?LinkId=733558\n\t// for the documentation about the tasks.json format\n\t\"version\": \"2.0.0\",\n\t\"tasks\": [\n\t\t{\n\t\t\t\"label\": \"echo\",\n\t\t\t\"type\": \"shell\",\n\t\t\t\"command\": \"echo Hello\"\n\t\t}\n\t]\n}\n",
    },
];

fn guess_group(name: &str) -> Option<TaskGroup> {
    let lower = name.to_ascii_lowercase();
    if ["build", "compile", "watch"].iter().any(|k| lower.contains(k)) {
        Some(TaskGroup { kind: TaskGroupKind::Build, is_default: false })
    } else if lower == "test" {
        Some(TaskGroup { kind: TaskGroupKind::Test, is_default: false })
    } else {
        None
    }
}

/// Detects all built-in extension tasks (npm, typescript, gulp, grunt, jake) in `folder`.
pub fn detect_workspace_tasks(folder: &Path) -> Vec<TaskDef> {
    let mut tasks = Vec::new();
    detect_npm_tasks(folder, &mut tasks);
    detect_typescript_tasks(folder, &mut tasks);
    detect_gulp_tasks(folder, &mut tasks);
    detect_grunt_tasks(folder, &mut tasks);
    detect_jake_tasks(folder, &mut tasks);
    tasks
}

fn detect_package_manager(folder: &Path, pkg: &serde_json::Map<String, Value>) -> &'static str {
    if let Some(pm) = pkg.get("packageManager").and_then(Value::as_str) {
        if pm.starts_with("pnpm") {
            return "pnpm";
        }
        if pm.starts_with("yarn") {
            return "yarn";
        }
        if pm.starts_with("bun") {
            return "bun";
        }
    }
    if folder.join("pnpm-lock.yaml").is_file() {
        "pnpm"
    } else if folder.join("yarn.lock").is_file() {
        "yarn"
    } else if folder.join("bun.lockb").is_file() || folder.join("bun.lock").is_file() {
        "bun"
    } else {
        "npm"
    }
}

/// Port of `extensions/npm/src/tasks.ts:94-365`.
fn detect_npm_tasks(folder: &Path, out: &mut Vec<TaskDef>) {
    let pkg_path = folder.join("package.json");
    let Ok(text) = std::fs::read_to_string(&pkg_path) else { return };
    let Ok(Value::Object(pkg)) = serde_json::from_str::<Value>(&text) else { return };
    let Some(scripts) = pkg.get("scripts").and_then(Value::as_object) else { return };
    let pm = detect_package_manager(folder, &pkg);

    for (script, val) in scripts {
        let Some(script_cmd) = val.as_str() else { continue };
        let mut fields = HashMap::new();
        fields.insert("script".to_string(), script.clone());
        out.push(TaskDef {
            label: format!("npm: {script}"),
            task_type: TaskType::Custom("npm".into()),
            source: TaskSource::Detected,
            source_name: "npm".into(),
            detail: Some(script_cmd.to_string()),
            command: Some(CommandString::Plain(pm.to_string())),
            args: vec![CommandString::Plain("run".into()), CommandString::Plain(script.clone())],
            options: CommandOptions {
                cwd: Some(folder.to_string_lossy().into_owned()),
                ..Default::default()
            },
            group: guess_group(script),
            depends_on: Vec::new(),
            depends_order: DependsOrder::Parallel,
            presentation: PresentationOptions::default(),
            run_options: RunOptions::default(),
            is_background: false,
            problem_matchers: Vec::new(),
            icon: None,
            definition_fields: fields,
        });
    }
}

/// Port of `extensions/typescript-language-features/src/task/taskProvider.ts:200-280`.
fn detect_typescript_tasks(folder: &Path, out: &mut Vec<TaskDef>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut configs: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            lower == "tsconfig.json" || (lower.starts_with("tsconfig.") && lower.ends_with(".json"))
        })
        .collect();
    configs.sort();

    let local_tsc = if cfg!(windows) {
        folder.join("node_modules").join(".bin").join("tsc.cmd")
    } else {
        folder.join("node_modules").join(".bin").join("tsc")
    };
    let tsc_cmd = if local_tsc.is_file() {
        local_tsc.to_string_lossy().into_owned()
    } else {
        "tsc".to_string()
    };

    for name in configs {
        let full = folder.join(&name);
        let has_references = std::fs::read_to_string(&full)
            .ok()
            .and_then(|t| jsonc_parser::parse_to_serde_value(&t, &Default::default()).ok().flatten())
            .and_then(|v: Value| v.as_object().map(|o| o.contains_key("references")))
            .unwrap_or(false);
        let flag = if has_references { "-b" } else { "-p" };
        let base_args = vec![CommandString::Plain(flag.into()), CommandString::Plain(name.clone())];

        let mut build_fields = HashMap::new();
        build_fields.insert("tsconfig".into(), name.clone());
        out.push(TaskDef {
            label: format!("tsc: build - {name}"),
            task_type: TaskType::Custom("typescript".into()),
            source: TaskSource::Detected,
            source_name: "tsc".into(),
            detail: Some(format!("{tsc_cmd} {flag} {name}")),
            command: Some(CommandString::Plain(tsc_cmd.clone())),
            args: base_args.clone(),
            options: CommandOptions {
                cwd: Some(folder.to_string_lossy().into_owned()),
                ..Default::default()
            },
            group: Some(TaskGroup { kind: TaskGroupKind::Build, is_default: false }),
            depends_on: Vec::new(),
            depends_order: DependsOrder::Parallel,
            presentation: PresentationOptions::default(),
            run_options: RunOptions::default(),
            is_background: false,
            problem_matchers: vec![ProblemMatcherSpec::Named("$tsc".into())],
            icon: None,
            definition_fields: build_fields,
        });

        let mut watch_args = base_args;
        watch_args.push(CommandString::Plain("--watch".into()));
        let mut watch_fields = HashMap::new();
        watch_fields.insert("tsconfig".into(), name.clone());
        watch_fields.insert("option".into(), "watch".into());
        out.push(TaskDef {
            label: format!("tsc: watch - {name}"),
            task_type: TaskType::Custom("typescript".into()),
            source: TaskSource::Detected,
            source_name: "tsc".into(),
            detail: Some(format!("{tsc_cmd} {flag} {name} --watch")),
            command: Some(CommandString::Plain(tsc_cmd.clone())),
            args: watch_args,
            options: CommandOptions {
                cwd: Some(folder.to_string_lossy().into_owned()),
                ..Default::default()
            },
            group: Some(TaskGroup { kind: TaskGroupKind::Build, is_default: false }),
            depends_on: Vec::new(),
            depends_order: DependsOrder::Parallel,
            presentation: PresentationOptions::default(),
            run_options: RunOptions::default(),
            is_background: true,
            problem_matchers: vec![ProblemMatcherSpec::Named("$tsc-watch".into())],
            icon: None,
            definition_fields: watch_fields,
        });
    }
}

fn find_first_file(folder: &Path, candidates: &[&str]) -> Option<std::path::PathBuf> {
    candidates.iter().map(|c| folder.join(c)).find(|p| p.is_file())
}

fn extract_unique_matches(text: &str, patterns: &[&str]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for pat in patterns {
        let Ok(re) = Regex::new(pat) else { continue };
        for caps in re.captures_iter(text) {
            if let Some(m) = caps.get(1) {
                let s = m.as_str().to_string();
                if seen.insert(s.clone()) {
                    names.push(s);
                }
            }
        }
    }
    names
}

/// Port of `extensions/gulp/src/main.ts:165-235` (static gulpfile task detection).
fn detect_gulp_tasks(folder: &Path, out: &mut Vec<TaskDef>) {
    let Some(path) = find_first_file(
        folder,
        &["gulpfile.js", "gulpfile.mjs", "gulpfile.cjs", "gulpfile.ts", "gulpfile.babel.js", "gulpfile.esm.js"],
    ) else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let names = extract_unique_matches(
        &text,
        &[
            r#"gulp\.task\(\s*['"]([^'"]+)['"]"#,
            r"(?m)^\s*exports\.([A-Za-z0-9_$-]+)\s*=",
            r"(?m)^\s*export\s+(?:async\s+)?function\s+([A-Za-z0-9_$]+)",
            r"(?m)^\s*export\s+const\s+([A-Za-z0-9_$]+)\s*=",
        ],
    );
    for name in names {
        let mut fields = HashMap::new();
        fields.insert("task".into(), name.clone());
        out.push(TaskDef {
            label: format!("gulp: {name}"),
            task_type: TaskType::Custom("gulp".into()),
            source: TaskSource::Detected,
            source_name: "gulp".into(),
            detail: Some(format!("gulp {name}")),
            command: Some(CommandString::Plain("gulp".into())),
            args: vec![CommandString::Plain(name.clone())],
            options: CommandOptions {
                cwd: Some(folder.to_string_lossy().into_owned()),
                ..Default::default()
            },
            group: guess_group(&name),
            depends_on: Vec::new(),
            depends_order: DependsOrder::Parallel,
            presentation: PresentationOptions::default(),
            run_options: RunOptions::default(),
            is_background: false,
            problem_matchers: Vec::new(),
            icon: None,
            definition_fields: fields,
        });
    }
}

/// Port of `extensions/grunt/src/main.ts:32-200` (static Gruntfile task detection).
fn detect_grunt_tasks(folder: &Path, out: &mut Vec<TaskDef>) {
    let Some(path) = find_first_file(folder, &["Gruntfile.js", "gruntfile.js", "Gruntfile.coffee", "gruntfile.coffee"]) else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let names = extract_unique_matches(
        &text,
        &[r#"grunt\.register(?:Multi)?Task\(\s*['"]([^'"]+)['"]"#],
    );
    for name in names {
        let mut fields = HashMap::new();
        fields.insert("task".into(), name.clone());
        out.push(TaskDef {
            label: format!("grunt: {name}"),
            task_type: TaskType::Custom("grunt".into()),
            source: TaskSource::Detected,
            source_name: "grunt".into(),
            detail: Some(format!("grunt {name}")),
            command: Some(CommandString::Plain("grunt".into())),
            args: vec![CommandString::Plain(name.clone())],
            options: CommandOptions {
                cwd: Some(folder.to_string_lossy().into_owned()),
                ..Default::default()
            },
            group: guess_group(&name),
            depends_on: Vec::new(),
            depends_order: DependsOrder::Parallel,
            presentation: PresentationOptions::default(),
            run_options: RunOptions::default(),
            is_background: false,
            problem_matchers: Vec::new(),
            icon: None,
            definition_fields: fields,
        });
    }
}

/// Port of `extensions/jake/src/main.ts:140-180` (static Jakefile task detection).
fn detect_jake_tasks(folder: &Path, out: &mut Vec<TaskDef>) {
    let Some(path) = find_first_file(folder, &["Jakefile", "Jakefile.js", "jakefile", "jakefile.js"]) else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let names = extract_unique_matches(
        &text,
        &[r#"(?m)^\s*task\(\s*['"]([^'"]+)['"]"#],
    );
    for name in names {
        let mut fields = HashMap::new();
        fields.insert("task".into(), name.clone());
        out.push(TaskDef {
            label: format!("jake: {name}"),
            task_type: TaskType::Custom("jake".into()),
            source: TaskSource::Detected,
            source_name: "jake".into(),
            detail: Some(format!("jake {name}")),
            command: Some(CommandString::Plain("jake".into())),
            args: vec![CommandString::Plain(name.clone())],
            options: CommandOptions {
                cwd: Some(folder.to_string_lossy().into_owned()),
                ..Default::default()
            },
            group: guess_group(&name),
            depends_on: Vec::new(),
            depends_order: DependsOrder::Parallel,
            presentation: PresentationOptions::default(),
            run_options: RunOptions::default(),
            is_background: false,
            problem_matchers: Vec::new(),
            icon: None,
            definition_fields: fields,
        });
    }
}
