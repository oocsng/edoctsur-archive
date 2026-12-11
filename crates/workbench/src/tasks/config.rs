//! `.vscode/tasks.json` v2.0.0 (JSONC) parser, platform overrides, and shell quoting.
//! Ported from Code-OSS:
//! - `src/vs/workbench/contrib/tasks/common/taskConfiguration.ts`
//! - `src/vs/workbench/contrib/tasks/common/tasks.ts`
//! - `src/vs/workbench/contrib/tasks/browser/terminalTaskSystem.ts:1636-1750`

use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Linux,
    Osx,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Osx
        } else {
            Self::Linux
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Osx => "osx",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskType {
    Shell,
    Process,
    Custom(String),
}

impl TaskType {
    pub fn parse(s: &str) -> Self {
        match s {
            "shell" => Self::Shell,
            "process" => Self::Process,
            other => Self::Custom(other.to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Shell => "shell",
            Self::Process => "process",
            Self::Custom(s) => s.as_str(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellQuoting {
    Escape,
    Strong,
    Weak,
}

impl ShellQuoting {
    fn parse(s: &str) -> Self {
        match s {
            "escape" => Self::Escape,
            "weak" => Self::Weak,
            _ => Self::Strong,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandString {
    Plain(String),
    Quoted { value: String, quoting: ShellQuoting },
}

impl CommandString {
    pub fn value(&self) -> &str {
        match self {
            Self::Plain(s) | Self::Quoted { value: s, .. } => s,
        }
    }

    pub fn map_value(&self, f: impl FnOnce(&str) -> String) -> Self {
        match self {
            Self::Plain(s) => Self::Plain(f(s)),
            Self::Quoted { value, quoting } => Self::Quoted { value: f(value), quoting: *quoting },
        }
    }

    fn from_json(v: &Value) -> Option<Self> {
        if let Some(s) = v.as_str() {
            return Some(Self::Plain(s.to_string()));
        }
        let obj = v.as_object()?;
        let value = obj.get("value")?.as_str()?.to_string();
        let quoting = obj.get("quoting").and_then(Value::as_str).map(ShellQuoting::parse).unwrap_or(ShellQuoting::Strong);
        Some(Self::Quoted { value, quoting })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellConfig {
    pub executable: Option<String>,
    pub args: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandOptions {
    pub cwd: Option<String>,
    pub env: HashMap<String, String>,
    pub shell: Option<ShellConfig>,
}

impl CommandOptions {
    fn merge_from(&mut self, other: &Self) {
        if other.cwd.is_some() {
            self.cwd = other.cwd.clone();
        }
        for (k, v) in &other.env {
            self.env.insert(k.clone(), v.clone());
        }
        if let Some(sh) = &other.shell {
            let dst = self.shell.get_or_insert_with(ShellConfig::default);
            if sh.executable.is_some() {
                dst.executable = sh.executable.clone();
            }
            if sh.args.is_some() {
                dst.args = sh.args.clone();
            }
        }
    }

    fn from_json(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let cwd = obj.get("cwd").and_then(Value::as_str).map(String::from);
        let mut env = HashMap::new();
        if let Some(map) = obj.get("env").and_then(Value::as_object) {
            for (k, val) in map {
                if let Some(s) = val.as_str() {
                    env.insert(k.clone(), s.to_string());
                } else if !val.is_null() {
                    env.insert(k.clone(), val.to_string());
                }
            }
        }
        let shell = obj.get("shell").and_then(Value::as_object).map(|sh| ShellConfig {
            executable: sh.get("executable").and_then(Value::as_str).map(String::from),
            args: sh.get("args").and_then(Value::as_array).map(|arr| {
                arr.iter().filter_map(Value::as_str).map(String::from).collect()
            }),
        });
        Some(Self { cwd, env, shell })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskGroupKind {
    Build,
    Test,
    Clean,
    Rebuild,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskGroup {
    pub kind: TaskGroupKind,
    pub is_default: bool,
}

impl TaskGroup {
    fn from_json(v: &Value) -> Option<Self> {
        if let Some(s) = v.as_str() {
            let kind = match s {
                "build" => TaskGroupKind::Build,
                "test" => TaskGroupKind::Test,
                "clean" => TaskGroupKind::Clean,
                "rebuild" => TaskGroupKind::Rebuild,
                "none" => TaskGroupKind::None,
                _ => return None,
            };
            return Some(Self { kind, is_default: false });
        }
        let obj = v.as_object()?;
        let kind = match obj.get("kind").and_then(Value::as_str)? {
            "build" => TaskGroupKind::Build,
            "test" => TaskGroupKind::Test,
            "clean" => TaskGroupKind::Clean,
            "rebuild" => TaskGroupKind::Rebuild,
            "none" => TaskGroupKind::None,
            _ => return None,
        };
        let is_default = obj.get("isDefault").and_then(Value::as_bool).unwrap_or(false);
        Some(Self { kind, is_default })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevealKind {
    Always,
    Silent,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevealProblemKind {
    Always,
    OnProblem,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelKind {
    Shared,
    Dedicated,
    New,
}

/// Presentation options (`src/vs/workbench/contrib/tasks/common/tasks.ts:242-304`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentationOptions {
    pub reveal: RevealKind,
    pub reveal_problems: RevealProblemKind,
    pub echo: bool,
    pub focus: bool,
    pub panel: PanelKind,
    pub show_reuse_message: bool,
    pub clear: bool,
    pub close: Option<bool>,
    pub group: Option<String>,
}

impl Default for PresentationOptions {
    fn default() -> Self {
        Self {
            reveal: RevealKind::Always,
            reveal_problems: RevealProblemKind::Never,
            echo: true,
            focus: false,
            panel: PanelKind::Shared,
            show_reuse_message: true,
            clear: false,
            close: None,
            group: None,
        }
    }
}

impl PresentationOptions {
    fn apply_json(&mut self, v: &Value) {
        let Some(obj) = v.as_object() else { return };
        if let Some(s) = obj.get("reveal").and_then(Value::as_str) {
            self.reveal = match s {
                "silent" => RevealKind::Silent,
                "never" => RevealKind::Never,
                _ => RevealKind::Always,
            };
        }
        if let Some(s) = obj.get("revealProblems").and_then(Value::as_str) {
            self.reveal_problems = match s {
                "always" => RevealProblemKind::Always,
                "onProblem" => RevealProblemKind::OnProblem,
                _ => RevealProblemKind::Never,
            };
        }
        if let Some(b) = obj.get("echo").and_then(Value::as_bool) {
            self.echo = b;
        }
        if let Some(b) = obj.get("focus").and_then(Value::as_bool) {
            self.focus = b;
        }
        if let Some(s) = obj.get("panel").and_then(Value::as_str) {
            self.panel = match s {
                "dedicated" => PanelKind::Dedicated,
                "new" => PanelKind::New,
                _ => PanelKind::Shared,
            };
        }
        if let Some(b) = obj.get("showReuseMessage").and_then(Value::as_bool) {
            self.show_reuse_message = b;
        }
        if let Some(b) = obj.get("clear").and_then(Value::as_bool) {
            self.clear = b;
        }
        if let Some(b) = obj.get("close").and_then(Value::as_bool) {
            self.close = Some(b);
        }
        if let Some(s) = obj.get("group").and_then(Value::as_str) {
            self.group = Some(s.to_string());
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunOnOptions {
    Default,
    FolderOpen,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunOptions {
    pub reevaluate_on_rerun: bool,
    pub run_on: RunOnOptions,
    pub instance_limit: usize,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            reevaluate_on_rerun: true,
            run_on: RunOnOptions::Default,
            instance_limit: 1,
        }
    }
}

impl RunOptions {
    fn from_json(v: &Value) -> Self {
        let mut out = Self::default();
        let Some(obj) = v.as_object() else { return out };
        if let Some(b) = obj.get("reevaluateOnRerun").and_then(Value::as_bool) {
            out.reevaluate_on_rerun = b;
        }
        if let Some(s) = obj.get("runOn").and_then(Value::as_str) {
            out.run_on = if s == "folderOpen" { RunOnOptions::FolderOpen } else { RunOnOptions::Default };
        }
        if let Some(n) = obj.get("instanceLimit").and_then(Value::as_u64) {
            out.instance_limit = (n as usize).max(1);
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DependsOrder {
    Parallel,
    Sequence,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputDef {
    PromptString {
        id: String,
        description: String,
        default: Option<String>,
        password: bool,
    },
    PickString {
        id: String,
        description: String,
        options: Vec<PickOption>,
        default: Option<String>,
    },
    Command {
        id: String,
        command: String,
        args: Option<Value>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickOption {
    pub label: String,
    pub value: String,
}

impl InputDef {
    pub fn id(&self) -> &str {
        match self {
            Self::PromptString { id, .. } | Self::PickString { id, .. } | Self::Command { id, .. } => id,
        }
    }

    fn from_json(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let id = obj.get("id")?.as_str()?.to_string();
        let ty = obj.get("type")?.as_str()?;
        match ty {
            "promptString" => Some(Self::PromptString {
                id,
                description: obj.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
                default: obj.get("default").and_then(Value::as_str).map(String::from),
                password: obj.get("password").and_then(Value::as_bool).unwrap_or(false),
            }),
            "pickString" => {
                let options = obj
                    .get("options")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|o| {
                                if let Some(s) = o.as_str() {
                                    Some(PickOption { label: s.to_string(), value: s.to_string() })
                                } else {
                                    let oo = o.as_object()?;
                                    let value = oo.get("value")?.as_str()?.to_string();
                                    let label = oo
                                        .get("label")
                                        .and_then(Value::as_str)
                                        .map(String::from)
                                        .unwrap_or_else(|| value.clone());
                                    Some(PickOption { label, value })
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Some(Self::PickString {
                    id,
                    description: obj.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
                    options,
                    default: obj.get("default").and_then(Value::as_str).map(String::from),
                })
            }
            "command" => Some(Self::Command {
                id,
                command: obj.get("command")?.as_str()?.to_string(),
                args: obj.get("args").cloned(),
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProblemMatcherSpec {
    Named(String),
    Inline(Value),
}

impl ProblemMatcherSpec {
    fn parse_field(v: &Value) -> Vec<Self> {
        match v {
            Value::String(s) => vec![Self::Named(s.clone())],
            Value::Object(_) => vec![Self::Inline(v.clone())],
            Value::Array(arr) => arr
                .iter()
                .filter_map(|item| match item {
                    Value::String(s) => Some(Self::Named(s.clone())),
                    Value::Object(_) => Some(Self::Inline(item.clone())),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskSource {
    Configured,
    Detected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskDef {
    pub label: String,
    pub task_type: TaskType,
    pub source: TaskSource,
    /// Optional provider name (e.g. `"npm"`, `"tsc"`, `"gulp"`, `"grunt"`, `"jake"`).
    pub source_name: String,
    pub detail: Option<String>,
    pub command: Option<CommandString>,
    pub args: Vec<CommandString>,
    pub options: CommandOptions,
    pub group: Option<TaskGroup>,
    pub depends_on: Vec<String>,
    pub depends_order: DependsOrder,
    pub presentation: PresentationOptions,
    pub run_options: RunOptions,
    pub is_background: bool,
    pub problem_matchers: Vec<ProblemMatcherSpec>,
    pub icon: Option<String>,
    /// Extra fields for custom task definitions (e.g. `script`, `tsconfig`, `path`).
    pub definition_fields: HashMap<String, String>,
}

impl TaskDef {
    /// Stable key used for recently-used tracking and dedicated terminal reuse.
    pub fn key(&self) -> String {
        format!("{}:{}", self.source_name, self.label)
    }

    pub fn display_terminal_name(&self) -> String {
        if self.source == TaskSource::Detected && !self.label.starts_with(&format!("{}: ", self.source_name)) {
            format!("{} - {}", self.source_name, self.label)
        } else {
            self.label.clone()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TasksConfig {
    pub version: String,
    pub tasks: Vec<TaskDef>,
    pub inputs: Vec<InputDef>,
}

/// Parses `.vscode/tasks.json` (JSONC) for the given platform.
/// Source: Code-OSS `src/vs/workbench/contrib/tasks/common/taskConfiguration.ts`.
pub fn parse_tasks_json(text: &str, platform: Platform) -> Result<TasksConfig, String> {
    let parsed = jsonc_parser::parse_to_serde_value(text, &Default::default())
        .map_err(|e| format!("Invalid tasks.json: {e}"))?;
    let Some(Value::Object(root)) = parsed else {
        return Ok(TasksConfig::default());
    };

    let version = root
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("2.0.0")
        .to_string();

    // Top-level defaults + platform override (`taskConfiguration.ts:1540-1590`).
    let top_os = root.get(platform.key()).and_then(Value::as_object);
    let top_type = top_os
        .and_then(|o| o.get("type"))
        .or_else(|| root.get("type"))
        .and_then(Value::as_str)
        .map(TaskType::parse)
        .unwrap_or(TaskType::Shell);
    let top_command = top_os
        .and_then(|o| o.get("command"))
        .or_else(|| root.get("command"))
        .and_then(CommandString::from_json);
    let top_args = top_os
        .and_then(|o| o.get("args"))
        .or_else(|| root.get("args"))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(CommandString::from_json).collect::<Vec<_>>())
        .unwrap_or_default();
    let mut top_options = root
        .get("options")
        .and_then(CommandOptions::from_json)
        .unwrap_or_default();
    if let Some(os_opts) = top_os.and_then(|o| o.get("options")).and_then(CommandOptions::from_json) {
        top_options.merge_from(&os_opts);
    }
    let mut top_presentation = PresentationOptions::default();
    if let Some(p) = root.get("presentation") {
        top_presentation.apply_json(p);
    }
    if let Some(p) = top_os.and_then(|o| o.get("presentation")) {
        top_presentation.apply_json(p);
    }

    let inputs = root
        .get("inputs")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(InputDef::from_json).collect())
        .unwrap_or_default();

    let mut tasks = Vec::new();
    if let Some(arr) = root.get("tasks").and_then(Value::as_array) {
        for raw in arr {
            if let Some(task) = parse_single_task(
                raw,
                platform,
                &top_type,
                top_command.as_ref(),
                &top_args,
                &top_options,
                &top_presentation,
            ) {
                tasks.push(task);
            }
        }
    }

    Ok(TasksConfig { version, tasks, inputs })
}

fn parse_single_task(
    raw: &Value,
    platform: Platform,
    top_type: &TaskType,
    top_command: Option<&CommandString>,
    top_args: &[CommandString],
    top_options: &CommandOptions,
    top_presentation: &PresentationOptions,
) -> Option<TaskDef> {
    let obj = raw.as_object()?;
    let os_obj = obj.get(platform.key()).and_then(Value::as_object);

    let task_type = obj
        .get("type")
        .and_then(Value::as_str)
        .map(TaskType::parse)
        .unwrap_or_else(|| top_type.clone());

    let command = os_obj
        .and_then(|o| o.get("command"))
        .or_else(|| obj.get("command"))
        .and_then(CommandString::from_json)
        .or_else(|| top_command.cloned());

    let args = os_obj
        .and_then(|o| o.get("args"))
        .or_else(|| obj.get("args"))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(CommandString::from_json).collect::<Vec<_>>())
        .unwrap_or_else(|| top_args.to_vec());

    let mut options = top_options.clone();
    if let Some(o) = obj.get("options").and_then(CommandOptions::from_json) {
        options.merge_from(&o);
    }
    if let Some(o) = os_obj.and_then(|m| m.get("options")).and_then(CommandOptions::from_json) {
        options.merge_from(&o);
    }

    let mut presentation = top_presentation.clone();
    if let Some(p) = obj.get("presentation") {
        presentation.apply_json(p);
    }
    if let Some(p) = os_obj.and_then(|m| m.get("presentation")) {
        presentation.apply_json(p);
    }

    let group = obj.get("group").and_then(TaskGroup::from_json);

    let depends_on = match obj.get("dependsOn") {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(arr)) => arr.iter().filter_map(Value::as_str).map(String::from).collect(),
        _ => Vec::new(),
    };
    let depends_order = match obj.get("dependsOrder").and_then(Value::as_str) {
        Some("sequence") => DependsOrder::Sequence,
        _ => DependsOrder::Parallel,
    };

    let run_options = obj
        .get("runOptions")
        .map(RunOptions::from_json)
        .unwrap_or_default();

    let is_background = obj.get("isBackground").and_then(Value::as_bool).unwrap_or(false);

    let problem_matchers = os_obj
        .and_then(|o| o.get("problemMatcher"))
        .or_else(|| obj.get("problemMatcher"))
        .map(ProblemMatcherSpec::parse_field)
        .unwrap_or_default();

    let detail = obj.get("detail").and_then(Value::as_str).map(String::from);
    let icon = obj
        .get("icon")
        .and_then(Value::as_object)
        .and_then(|i| i.get("id"))
        .and_then(Value::as_str)
        .map(String::from);

    let mut definition_fields = HashMap::new();
    for key in ["script", "tsconfig", "option", "path", "task", "target"] {
        if let Some(s) = obj.get(key).and_then(Value::as_str) {
            definition_fields.insert(key.to_string(), s.to_string());
        }
    }

    // Label fallback: `label` -> `taskName` -> custom script/task -> command string.
    let label = obj
        .get("label")
        .or_else(|| obj.get("taskName"))
        .and_then(Value::as_str)
        .map(String::from)
        .or_else(|| {
            if let TaskType::Custom(ty) = &task_type {
                definition_fields
                    .get("script")
                    .or_else(|| definition_fields.get("task"))
                    .or_else(|| definition_fields.get("target"))
                    .map(|s| format!("{ty}: {s}"))
            } else {
                None
            }
        })
        .or_else(|| command.as_ref().map(|c| c.value().to_string()))?;

    Some(TaskDef {
        label,
        task_type,
        source: TaskSource::Configured,
        source_name: "Workspace".to_string(),
        detail,
        command,
        args,
        options,
        group,
        depends_on,
        depends_order,
        presentation,
        run_options,
        is_background,
        problem_matchers,
        icon,
        definition_fields,
    })
}

/// Loads `.vscode/tasks.json` from `workspace_folder` if present.
pub fn load_workspace_tasks(workspace_folder: &Path) -> Result<Option<TasksConfig>, String> {
    let path = workspace_folder.join(".vscode").join("tasks.json");
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    parse_tasks_json(&text, Platform::current()).map(Some)
}

/// Shell quoting characters for a given shell executable basename.
/// Source: Code-OSS `terminalTaskSystem.ts:207-238` (`defaultShellQuotingOptions`).
#[derive(Clone, Copy, Debug)]
struct ShellQuoteChars {
    escape: Option<char>,
    escape_chars: &'static str,
    strong: Option<char>,
    weak: Option<char>,
}

fn quote_chars_for_shell(shell_basename: &str) -> ShellQuoteChars {
    let lower = shell_basename.to_ascii_lowercase();
    if lower == "cmd.exe" || lower == "cmd" {
        ShellQuoteChars {
            escape: None,
            escape_chars: "",
            strong: Some('"'),
            weak: Some('"'),
        }
    } else if lower == "powershell.exe" || lower == "pwsh.exe" || lower == "pwsh" || lower == "powershell" {
        ShellQuoteChars {
            escape: Some('`'),
            escape_chars: " \"'()&|;<>",
            strong: Some('\''),
            weak: Some('"'),
        }
    } else {
        // bash / sh / zsh / fish
        ShellQuoteChars {
            escape: Some('\\'),
            escape_chars: " \"'",
            strong: Some('\''),
            weak: Some('"'),
        }
    }
}

fn needs_quotes(value: &str, q: ShellQuoteChars) -> bool {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() >= 2 {
        let first = chars[0];
        let last = chars[chars.len() - 1];
        if Some(first) == q.strong && Some(last) == q.strong {
            return false;
        }
        if Some(first) == q.weak && Some(last) == q.weak {
            return false;
        }
    }
    let mut active_quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if Some(ch) == active_quote {
            active_quote = None;
        } else if active_quote.is_some() {
            // inside quotes
        } else if Some(ch) == q.escape {
            i += 1;
        } else if Some(ch) == q.strong || Some(ch) == q.weak {
            active_quote = Some(ch);
        } else if ch == ' ' {
            return true;
        }
        i += 1;
    }
    false
}

fn quote_value(value: &str, quoting: ShellQuoting, q: ShellQuoteChars) -> (String, bool) {
    match quoting {
        ShellQuoting::Escape => {
            if let Some(esc) = q.escape {
                let mut out = String::with_capacity(value.len());
                for ch in value.chars() {
                    if q.escape_chars.contains(ch) {
                        out.push(esc);
                    }
                    out.push(ch);
                }
                (out, false)
            } else if let Some(strong) = q.strong {
                (format!("{strong}{value}{strong}"), true)
            } else {
                (value.to_string(), false)
            }
        }
        ShellQuoting::Strong => {
            if let Some(strong) = q.strong {
                (format!("{strong}{value}{strong}"), true)
            } else {
                (value.to_string(), false)
            }
        }
        ShellQuoting::Weak => {
            if let Some(weak) = q.weak {
                (format!("{weak}{value}{weak}"), true)
            } else {
                (value.to_string(), false)
            }
        }
    }
}

/// Builds the shell command line string for a shell task.
/// Source: Code-OSS `terminalTaskSystem.ts:1636-1750` (`_buildShellCommandLine`).
pub fn build_shell_command_line(
    shell_basename: &str,
    command: &CommandString,
    args: &[CommandString],
) -> String {
    let q = quote_chars_for_shell(shell_basename);

    // Backwards-compatible rule (`terminalTaskSystem.ts:1696`):
    // if no args and command is a plain string, pass it verbatim.
    if args.is_empty()
        && let CommandString::Plain(s) = command
    {
        return s.clone();
    }

    let quote_if_necessary = |cs: &CommandString| -> (String, bool) {
        match cs {
            CommandString::Plain(s) => {
                if needs_quotes(s, q) {
                    quote_value(s, ShellQuoting::Strong, q)
                } else {
                    (s.clone(), false)
                }
            }
            CommandString::Quoted { value, quoting } => quote_value(value, *quoting, q),
        }
    };

    let mut parts = Vec::with_capacity(1 + args.len());
    let (cmd_str, cmd_quoted) = quote_if_necessary(command);
    parts.push(cmd_str);
    let mut arg_quoted = false;
    for arg in args {
        let (a, aq) = quote_if_necessary(arg);
        parts.push(a);
        arg_quoted |= aq;
    }

    let lower = shell_basename.to_ascii_lowercase();
    let mut line = parts.join(" ");
    if lower == "cmd.exe" || lower == "cmd" {
        // Code-OSS `terminalTaskSystem.ts:1716-1725`: cmd.exe /c strips outer quotes when both cmd and args are quoted.
        if cmd_quoted && arg_quoted {
            line = format!("\"{line}\"");
        }
    } else if (lower == "powershell.exe" || lower == "pwsh.exe" || lower == "pwsh" || lower == "powershell")
        && cmd_quoted
    {
        // PowerShell needs `&` call operator when the executable itself is quoted.
        line = format!("& {line}");
    }
    line
}
