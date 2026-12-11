//! Auto-detected workspace tasks (npm, typescript, gulp, grunt, jake) and Configure Tasks templates.
//! Ported from Code-OSS:
//! - `extensions/npm/src/tasks.ts:94-365`
//! - `extensions/typescript-language-features/src/task/taskProvider.ts:200-280`
//! - `extensions/gulp/src/main.ts:89-260`
//! - `extensions/grunt/src/main.ts:32-215`
//! - `extensions/jake/src/main.ts:130-190`
//! - `src/vs/workbench/contrib/tasks/common/taskTemplates.ts:16-144`

use crate::tasks::config::{
    CommandOptions, CommandString, DependsOrder, PresentationOptions, ProblemMatcherSpec, RunOptions, TaskDef,
    TaskGroup, TaskGroupKind, TaskSource, TaskType,
};
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TscAutoDetect {
    On,
    Off,
    Build,
    Watch,
}

/// Auto-detection settings for built-in task providers (`gulp.autoDetect`, `grunt.autoDetect`,
/// `jake.autoDetect`, `npm.autoDetect`, `typescript.tsc.autoDetect`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskAutoDetectSettings {
    pub npm: bool,
    pub tsc: TscAutoDetect,
    pub gulp: bool,
    pub grunt: bool,
    pub jake: bool,
}

impl Default for TaskAutoDetectSettings {
    fn default() -> Self {
        Self {
            npm: true,
            tsc: TscAutoDetect::On,
            gulp: true,
            grunt: true,
            jake: true,
        }
    }
}

impl TaskAutoDetectSettings {
    pub fn apply_json(&mut self, json: &Value) {
        let Some(obj) = json.as_object() else { return };
        if let Some(s) = obj.get("npm.autoDetect").and_then(Value::as_str) {
            self.npm = s != "off";
        }
        if let Some(s) = obj.get("typescript.tsc.autoDetect").and_then(Value::as_str) {
            self.tsc = match s {
                "off" => TscAutoDetect::Off,
                "build" => TscAutoDetect::Build,
                "watch" => TscAutoDetect::Watch,
                _ => TscAutoDetect::On,
            };
        }
        if let Some(s) = obj.get("gulp.autoDetect").and_then(Value::as_str) {
            self.gulp = s == "on";
        }
        if let Some(s) = obj.get("grunt.autoDetect").and_then(Value::as_str) {
            self.grunt = s == "on";
        }
        if let Some(s) = obj.get("jake.autoDetect").and_then(Value::as_str) {
            self.jake = s == "on";
        }
    }
}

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

/// Detects all built-in extension tasks (npm, typescript, gulp, grunt, jake) with default settings.
pub fn detect_workspace_tasks(folder: &Path) -> Vec<TaskDef> {
    detect_workspace_tasks_with_settings(folder, &TaskAutoDetectSettings::default())
}

/// Detects built-in extension tasks respecting `autoDetect` settings.
pub fn detect_workspace_tasks_with_settings(folder: &Path, settings: &TaskAutoDetectSettings) -> Vec<TaskDef> {
    let mut tasks = Vec::new();
    if settings.npm {
        detect_npm_tasks(folder, &mut tasks);
    }
    if settings.tsc != TscAutoDetect::Off {
        detect_typescript_tasks(folder, settings.tsc, &mut tasks);
    }
    if settings.gulp {
        detect_gulp_tasks(folder, &mut tasks);
    }
    if settings.grunt {
        detect_grunt_tasks(folder, &mut tasks);
    }
    if settings.jake {
        detect_jake_tasks(folder, &mut tasks);
    }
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
fn detect_typescript_tasks(folder: &Path, mode: TscAutoDetect, out: &mut Vec<TaskDef>) {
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

        if matches!(mode, TscAutoDetect::On | TscAutoDetect::Build) {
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
        }

        if matches!(mode, TscAutoDetect::On | TscAutoDetect::Watch) {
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
}

/// Resolves local `node_modules/.bin/<tool>` (`.cmd` on Windows) before falling back to `<tool>` on PATH.
/// Source: Code-OSS `extensions/gulp/src/main.ts:89-107`, `extensions/grunt/src/main.ts:56-75`.
fn resolve_node_tool_command(folder: &Path, tool: &str) -> String {
    let local = if cfg!(windows) {
        folder.join("node_modules").join(".bin").join(format!("{tool}.cmd"))
    } else {
        folder.join("node_modules").join(".bin").join(tool)
    };
    if local.is_file() {
        local.to_string_lossy().into_owned()
    } else {
        tool.to_string()
    }
}

/// Spawns a task runner tool in `folder` and returns its stdout on success.
fn spawn_tool_stdout(folder: &Path, tool_cmd: &str, args: &[&str]) -> Option<String> {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd.exe");
        c.arg("/d").arg("/c").arg(tool_cmd);
        for a in args {
            c.arg(a);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            c.creation_flags(CREATE_NO_WINDOW);
        }
        c
    } else {
        let mut c = Command::new(tool_cmd);
        for a in args {
            c.arg(a);
        }
        c
    };
    let output = cmd
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn has_gulpfile(folder: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else { return false };
    for entry in entries.filter_map(Result::ok) {
        if !entry.path().is_file() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else { continue };
        let lower = name.to_ascii_lowercase();
        let Some((stem, ext)) = lower.rsplit_once('.') else { continue };
        if !matches!(ext, "js" | "mjs" | "cjs" | "ts" | "mts" | "cts") {
            continue;
        }
        if matches!(stem, "gulpfile" | "gulpfile.esm" | "gulpfile.babel") {
            return true;
        }
    }
    false
}

/// Parses `gulp --tasks-simple --no-color` stdout (`extensions/gulp/src/main.ts:227-236`).
pub fn parse_gulp_tasks_output(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

/// Port of `extensions/gulp/src/main.ts:203-260`.
fn detect_gulp_tasks(folder: &Path, out: &mut Vec<TaskDef>) {
    if !has_gulpfile(folder) {
        return;
    }
    let tool_cmd = resolve_node_tool_command(folder, "gulp");
    let Some(stdout) = spawn_tool_stdout(folder, &tool_cmd, &["--tasks-simple", "--no-color"]) else {
        return;
    };
    for name in parse_gulp_tasks_output(&stdout) {
        let mut fields = HashMap::new();
        fields.insert("task".into(), name.clone());
        out.push(TaskDef {
            label: format!("gulp: {name}"),
            task_type: TaskType::Custom("gulp".into()),
            source: TaskSource::Detected,
            source_name: "gulp".into(),
            detail: Some(format!("{tool_cmd} {name}")),
            command: Some(CommandString::Plain(tool_cmd.clone())),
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

/// Parses `grunt --help --no-color` stdout (`extensions/grunt/src/main.ts:167-205`).
pub fn parse_grunt_help_output(stdout: &str) -> Vec<String> {
    let re = Regex::new(r"^\s*(\S.*\S)  \S").unwrap();
    let mut tasks_start = false;
    let mut tasks_end = false;
    let mut names = Vec::new();
    for line in stdout.lines() {
        if line.is_empty() {
            continue;
        }
        if !tasks_start && !tasks_end {
            if line.starts_with("Available tasks") {
                tasks_start = true;
            }
        } else if tasks_start && !tasks_end {
            if line.starts_with("Tasks run in the order specified") {
                tasks_end = true;
            } else if let Some(caps) = re.captures(line)
                && let Some(m) = caps.get(1)
            {
                names.push(m.as_str().to_string());
            }
        }
    }
    names
}

/// Port of `extensions/grunt/src/main.ts:136-215`.
fn detect_grunt_tasks(folder: &Path, out: &mut Vec<TaskDef>) {
    if !folder.join("gruntfile.js").is_file() && !folder.join("Gruntfile.js").is_file() {
        return;
    }
    let tool_cmd = resolve_node_tool_command(folder, "grunt");
    let Some(stdout) = spawn_tool_stdout(folder, &tool_cmd, &["--help", "--no-color"]) else {
        return;
    };
    for name in parse_grunt_help_output(&stdout) {
        let mut fields = HashMap::new();
        fields.insert("task".into(), name.clone());
        out.push(TaskDef {
            label: format!("grunt: {name}"),
            task_type: TaskType::Custom("grunt".into()),
            source: TaskSource::Detected,
            source_name: "grunt".into(),
            detail: Some(format!("{tool_cmd} {name}")),
            command: Some(CommandString::Plain(tool_cmd.clone())),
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

/// Parses `jake --tasks` stdout (`extensions/jake/src/main.ts:156-165`).
pub fn parse_jake_tasks_output(stdout: &str) -> Vec<String> {
    let re = Regex::new(r"^jake\s+([^\s]+)\s").unwrap();
    let mut names = Vec::new();
    for line in stdout.lines() {
        if line.is_empty() {
            continue;
        }
        if let Some(caps) = re.captures(line)
            && let Some(m) = caps.get(1)
        {
            names.push(m.as_str().to_string());
        }
    }
    names
}

/// Port of `extensions/jake/src/main.ts:133-190`.
fn detect_jake_tasks(folder: &Path, out: &mut Vec<TaskDef>) {
    if !folder.join("Jakefile").is_file() && !folder.join("Jakefile.js").is_file() {
        return;
    }
    let tool_cmd = resolve_node_tool_command(folder, "jake");
    let Some(stdout) = spawn_tool_stdout(folder, &tool_cmd, &["--tasks"]) else {
        return;
    };
    for name in parse_jake_tasks_output(&stdout) {
        let mut fields = HashMap::new();
        fields.insert("task".into(), name.clone());
        out.push(TaskDef {
            label: format!("jake: {name}"),
            task_type: TaskType::Custom("jake".into()),
            source: TaskSource::Detected,
            source_name: "jake".into(),
            detail: Some(format!("{tool_cmd} {name}")),
            command: Some(CommandString::Plain(tool_cmd.clone())),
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
