//! Workbench Tasks system: `.vscode/tasks.json`, variable substitution, problem matchers,
//! auto-detected tasks (npm/tsc/gulp/grunt/jake), task quick picks, and task terminals.
//! Ported from Code-OSS `src/vs/workbench/contrib/tasks/**`.

pub mod config;
pub mod detect;
pub mod problem_matcher;
pub mod variables;
#[cfg(test)]
mod tests;

pub use config::{
    CommandOptions, CommandString, DependsOrder, InputDef, PanelKind, PickOption, Platform, PresentationOptions,
    ProblemMatcherSpec, RevealKind, RevealProblemKind, RunOnOptions, RunOptions, ShellConfig, ShellQuoting, TaskDef,
    TaskGroup, TaskGroupKind, TaskSource, TaskType, TasksConfig, build_shell_command_line, load_workspace_tasks,
    parse_tasks_json,
};
pub use detect::{
    TASK_TEMPLATES, TaskAutoDetectSettings, TaskTemplate, TscAutoDetect, detect_workspace_tasks,
    detect_workspace_tasks_with_settings, parse_grunt_help_output, parse_gulp_tasks_output, parse_jake_tasks_output,
};
pub use problem_matcher::{
    BackgroundMatcher, CollectorEvent, FileLocation, ProblemCollector, ProblemMatcher, ProblemPattern,
    builtin_matcher, builtin_pattern, resolve_problem_matcher, strip_ansi,
};
pub use variables::{VariableContext, collect_input_ids, substitute_variables};

use crate::app::Workbench;
use crate::lsp::Diagnostics;
use crate::notifications::Severity;
use crate::quick_input::{QuickAction, QuickItem};
use crate::terminal::{TaskTerminalLaunch, TerminalView};
use edoctsur_terminal::Profile;
use gpui::{App, Context, Entity, Focusable, Window};
use lsp_types::{Diagnostic, Uri};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Tracks a running task bound to a terminal instance.
#[derive(Clone, Debug)]
pub struct RunningTask {
    pub terminal_id: u64,
    pub task: TaskDef,
    pub resolved_inputs: HashMap<String, String>,
    pub had_problems: bool,
}

/// Pending dependency chain waiting for prerequisite task terminals to exit.
#[derive(Clone, Debug)]
struct PendingDependent {
    /// Terminal IDs still running in the current wave.
    waiting_for: HashSet<u64>,
    /// Remaining sequential tasks to run before the final task.
    remaining_seq: Vec<TaskDef>,
    /// Final task to launch once dependencies succeed.
    final_task: TaskDef,
    resolved_inputs: HashMap<String, String>,
    all_tasks: Vec<TaskDef>,
    aborted: bool,
}

/// Pending interactive `${input:...}` prompt sequence before executing a task.
#[derive(Clone, Debug)]
struct PendingInputFlow {
    task: TaskDef,
    all_tasks: Vec<TaskDef>,
    input_defs: Vec<InputDef>,
    remaining_ids: Vec<String>,
    resolved: HashMap<String, String>,
}

/// Handler for `type: "command"` task inputs (`baseConfigurationResolverService.ts:338-348`).
pub type InputCommandHandler = std::rc::Rc<
    dyn Fn(&mut Workbench, Option<&serde_json::Value>, &mut Window, &mut Context<Workbench>) -> Result<serde_json::Value, String>,
>;

/// Per-workbench state for the Tasks system.
#[derive(Default)]
pub struct TasksState {
    /// Most-recently-used task keys (front = most recent).
    pub recent_keys: Vec<String>,
    /// Most recently executed task (for `workbench.action.tasks.reRunTask`).
    pub last_task: Option<TaskDef>,
    /// Snapshot of tasks displayed in the currently open Run Task / Build / Test picker.
    picker_tasks: Vec<TaskDef>,
    /// Input definitions from the latest `.vscode/tasks.json` load.
    last_inputs: Vec<InputDef>,
    /// Currently running tasks keyed by terminal ID.
    pub running: HashMap<u64, RunningTask>,
    /// Pending dependent chains waiting on prerequisite task terminals.
    pending_dependents: Vec<PendingDependent>,
    /// Active interactive `${input:...}` prompt flow.
    pending_input: Option<PendingInputFlow>,
    /// Diagnostics produced by task problem matchers, keyed by matcher owner.
    diagnostics_by_owner: HashMap<String, HashMap<Uri, Vec<Diagnostic>>>,
    /// Registered value-returning command handlers for `type: "command"` inputs.
    command_handlers: HashMap<String, InputCommandHandler>,
}

impl TasksState {
    pub fn register_input_command(&mut self, id: impl Into<String>, handler: InputCommandHandler) {
        self.command_handlers.insert(id.into(), handler);
    }
    pub fn record_recent(&mut self, key: String) {
        self.recent_keys.retain(|k| k != &key);
        self.recent_keys.insert(0, key);
        self.recent_keys.truncate(30);
    }

    pub fn cancel_pending_input(&mut self) {
        self.pending_input = None;
    }

    #[allow(clippy::mutable_key_type)]
    pub fn update_owner_diagnostics(&mut self, owner: String, map: HashMap<Uri, Vec<Diagnostic>>) {
        if map.is_empty() {
            self.diagnostics_by_owner.remove(&owner);
        } else {
            self.diagnostics_by_owner.insert(owner, map);
        }
    }

    /// Merges all task problem matcher diagnostics into a `Diagnostics` store.
    pub fn diagnostics(&self) -> Diagnostics {
        let mut out = Diagnostics::default();
        for map in self.diagnostics_by_owner.values() {
            for (uri, items) in map {
                out.extend_uri(uri.clone(), items.clone());
            }
        }
        out
    }

    pub fn running_list(&self) -> Vec<&RunningTask> {
        let mut list: Vec<&RunningTask> = self.running.values().collect();
        list.sort_by_key(|r| r.terminal_id);
        list
    }
}

/// Code-OSS `terminalTaskSystem.ts:2010-2023` (`getWaitOnExitValue`).
pub fn wait_on_exit_message(pres: &PresentationOptions, is_background: bool) -> Option<String> {
    if pres.close == Some(true) {
        return None;
    }
    if pres.reveal != RevealKind::Never || !is_background || pres.close == Some(false) {
        if pres.panel == PanelKind::New {
            Some("Press any key to close the terminal.".to_string())
        } else if pres.show_reuse_message {
            Some("Terminal will be reused by tasks, press any key to close it.".to_string())
        } else {
            Some(String::new())
        }
    } else {
        None
    }
}

/// Builds the Run Task quick pick items grouped into `recently used`, `configured`, and `detected`.
/// Source: Code-OSS `src/vs/workbench/contrib/tasks/browser/taskQuickPick.ts:149-215`.
pub fn build_run_task_items(
    tasks: &[TaskDef],
    recent_keys: &[String],
) -> (Vec<QuickItem>, Vec<TaskDef>) {
    let mut recent_pairs: Vec<(usize, TaskDef)> = Vec::new();
    let mut configured: Vec<TaskDef> = Vec::new();
    let mut detected: Vec<TaskDef> = Vec::new();

    for task in tasks {
        let key = task.key();
        if let Some(pos) = recent_keys.iter().position(|k| k == &key) {
            recent_pairs.push((pos, task.clone()));
        } else if task.source == TaskSource::Configured {
            configured.push(task.clone());
        } else {
            detected.push(task.clone());
        }
    }

    recent_pairs.sort_by_key(|(pos, _)| *pos);

    let mut ordered_tasks = Vec::with_capacity(tasks.len());
    let mut items = Vec::with_capacity(tasks.len());

    let mut push_group = |sep: &'static str, group: Vec<TaskDef>| {
        for (i, task) in group.into_iter().enumerate() {
            let idx = ordered_tasks.len();
            let desc = task
                .detail
                .clone()
                .or_else(|| (task.source == TaskSource::Detected).then(|| task.source_name.clone()));
            items.push(QuickItem {
                label: task.label.clone(),
                label_hits: Vec::new(),
                description: desc,
                description_hits: Vec::new(),
                keybinding: None,
                icon: task.icon.as_deref().map(|s| s.to_string().into()),
                action: QuickAction::RunTask(idx),
                separator: (i == 0).then(|| sep.into()),
            });
            ordered_tasks.push(task);
        }
    };

    push_group("recently used", recent_pairs.into_iter().map(|(_, t)| t).collect());
    push_group("configured", configured);
    push_group("detected", detected);

    (items, ordered_tasks)
}

fn collect_task_input_ids(task: &TaskDef) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(cmd) = &task.command {
        collect_input_ids(cmd.value(), &mut ids);
    }
    for arg in &task.args {
        collect_input_ids(arg.value(), &mut ids);
    }
    if let Some(cwd) = &task.options.cwd {
        collect_input_ids(cwd, &mut ids);
    }
    for val in task.options.env.values() {
        collect_input_ids(val, &mut ids);
    }
    ids
}

fn resolve_shell_profile(
    task: &TaskDef,
    default_profile: Option<Profile>,
    cmd_str: &CommandString,
    args: &[CommandString],
    env: &HashMap<String, String>,
) -> Result<(Profile, String), String> {
    let is_process = task.task_type == TaskType::Process;
    if is_process {
        let exe = cmd_str.value().trim();
        if exe.is_empty() {
            return Err(format!("Task '{}' has no command configured.", task.label));
        }
        let plain_args: Vec<String> = args.iter().map(|a| a.value().to_string()).collect();
        let display = if plain_args.is_empty() {
            exe.to_string()
        } else {
            format!("{exe} {}", plain_args.join(" "))
        };
        let profile = Profile {
            name: task.label.clone(),
            path: PathBuf::from(exe),
            args: plain_args,
            env: env.iter().map(|(k, v)| (k.clone(), Some(v.clone()))).collect(),
            icon: task.icon.clone().unwrap_or_else(|| "tools".into()),
            auto_detected: false,
        };
        return Ok((profile, display));
    }

    // Shell task (`terminalTaskSystem.ts:1272-1332`).
    let (shell_path, explicit_shell_args) = if let Some(sh) = &task.options.shell {
        let path = sh
            .executable
            .as_deref()
            .map(PathBuf::from)
            .or_else(|| default_profile.as_ref().map(|p| p.path.clone()))
            .unwrap_or_else(default_platform_shell);
        (path, sh.args.clone())
    } else {
        let path = default_profile
            .as_ref()
            .map(|p| p.path.clone())
            .unwrap_or_else(default_platform_shell);
        (path, None)
    };

    let basename = shell_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let command_line = build_shell_command_line(&basename, cmd_str, args);

    let mut shell_args = if let Some(custom) = explicit_shell_args {
        custom
    } else {
        let lower = basename.to_ascii_lowercase();
        if cfg!(windows) {
            if lower == "powershell.exe" || lower == "pwsh.exe" || lower == "pwsh" || lower == "powershell" {
                vec!["-Command".to_string()]
            } else if lower == "bash.exe" || lower == "zsh.exe" || lower == "nu.exe" {
                vec!["-c".to_string()]
            } else if lower == "wsl.exe" {
                vec!["-e".to_string()]
            } else {
                vec!["/d".to_string(), "/c".to_string()]
            }
        } else {
            vec!["-c".to_string()]
        }
    };
    shell_args.push(command_line.clone());

    let mut merged_env: Vec<(String, Option<String>)> = default_profile.map(|p| p.env).unwrap_or_default();
    for (k, v) in env {
        if let Some(entry) = merged_env.iter_mut().find(|(ek, _)| ek == k) {
            entry.1 = Some(v.clone());
        } else {
            merged_env.push((k.clone(), Some(v.clone())));
        }
    }

    let profile = Profile {
        name: task.label.clone(),
        path: shell_path,
        args: shell_args,
        env: merged_env,
        icon: task.icon.clone().unwrap_or_else(|| "tools".into()),
        auto_detected: false,
    };
    Ok((profile, command_line))
}

fn default_platform_shell() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("ComSpec")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("cmd.exe"))
    } else {
        std::env::var_os("SHELL")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/bin/sh"))
    }
}

impl Workbench {
    /// Combined LSP + task problem-matcher diagnostics for the Problems panel and Status Bar.
    pub(crate) fn all_diagnostics(&self, cx: &App) -> Diagnostics {
        let mut combined = cx
            .try_global::<crate::lsp::LanguageServersGlobal>()
            .map(|g| {
                let mut d = Diagnostics::default();
                d.merge_from(g.0.read(cx).diagnostics());
                d
            })
            .unwrap_or_default();
        combined.merge_from(&self.tasks.diagnostics());
        combined
    }

    /// Reads merged user + workspace `.vscode/settings.json` for task auto-detection settings.
    pub(crate) fn task_auto_detect_settings(&self) -> TaskAutoDetectSettings {
        let mut settings = TaskAutoDetectSettings::default();
        let user_json = {
            #[cfg(test)]
            {
                self.user_dir_override
                    .as_deref()
                    .and_then(|d| std::fs::read_to_string(d.join("settings.json")).ok())
                    .map(|t| crate::settings::parse_settings_json(&t))
                    .unwrap_or(serde_json::Value::Null)
            }
            #[cfg(not(test))]
            {
                crate::settings::load_user_settings_json()
            }
        };
        settings.apply_json(&user_json);
        if let Some(folder) = &self.folder
            && let Ok(text) = std::fs::read_to_string(folder.join(".vscode").join("settings.json"))
        {
            let ws_json = crate::settings::parse_settings_json(&text);
            settings.apply_json(&ws_json);
        }
        settings
    }

    /// Loads configured (`.vscode/tasks.json`) + auto-detected tasks for the current workspace.
    pub(crate) fn collect_all_tasks(&mut self) -> (Vec<TaskDef>, Vec<InputDef>, Option<String>) {
        let Some(folder) = self.folder.clone() else {
            return (Vec::new(), Vec::new(), None);
        };
        let mut tasks = Vec::new();
        let mut inputs = Vec::new();
        let mut err_msg = None;

        match load_workspace_tasks(&folder) {
            Ok(Some(cfg)) => {
                tasks.extend(cfg.tasks);
                inputs = cfg.inputs;
            }
            Ok(None) => {}
            Err(e) => err_msg = Some(e),
        }

        let detect_settings = self.task_auto_detect_settings();
        let detected = detect_workspace_tasks_with_settings(&folder, &detect_settings);
        tasks.extend(detected);
        self.tasks.last_inputs = inputs.clone();
        (tasks, inputs, err_msg)
    }

    pub(crate) fn run_tasks_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(name) = id.strip_prefix("workbench.action.tasks.") else { return false };
        match name {
            "runTask" => self.open_run_task_picker(window, cx),
            "configureTaskRunner" => self.open_configure_tasks(window, cx),
            "build" => self.run_group_task(TaskGroupKind::Build, "Select the build task to run", window, cx),
            "test" => self.run_group_task(TaskGroupKind::Test, "Select the test task to run", window, cx),
            "configureDefaultBuildTask" | "configureDefaultTestTask" => self.open_configure_tasks(window, cx),
            "terminate" => self.open_terminate_task_picker(window, cx),
            "restartTask" => self.open_restart_task_picker(window, cx),
            "showTasks" => self.open_show_running_tasks_picker(window, cx),
            "reRunTask" => {
                if let Some(last) = self.tasks.last_task.clone() {
                    let (all_tasks, inputs, _) = self.collect_all_tasks();
                    self.start_task_with_inputs(last, all_tasks, inputs, window, cx);
                } else {
                    self.open_run_task_picker(window, cx);
                }
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn open_run_task_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (all_tasks, _inputs, err) = self.collect_all_tasks();
        if let Some(msg) = err {
            self.notify(Severity::Error, msg, Vec::new(), window, cx);
        }
        let (mut items, ordered) = build_run_task_items(&all_tasks, &self.tasks.recent_keys);
        self.tasks.picker_tasks = ordered;
        if items.is_empty() {
            // Code-OSS `abstractTaskService.ts:3210-3223` (`TaskService.noEntryToRun`).
            items.push(QuickItem {
                label: "Configure a Task".to_string(),
                label_hits: Vec::new(),
                description: None,
                description_hits: Vec::new(),
                keybinding: None,
                icon: Some("plus".into()),
                action: QuickAction::ConfigureOpenTasksJson,
                separator: None,
            });
        }
        self.open_quick_pick("Select the task to run", items, window, cx);
    }

    fn run_group_task(
        &mut self,
        kind: TaskGroupKind,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (all_tasks, inputs, err) = self.collect_all_tasks();
        if let Some(msg) = err {
            self.notify(Severity::Error, msg, Vec::new(), window, cx);
        }
        let matching: Vec<TaskDef> = all_tasks
            .iter()
            .filter(|t| t.group.is_some_and(|g| g.kind == kind))
            .cloned()
            .collect();
        let defaults: Vec<TaskDef> = matching
            .iter()
            .filter(|t| t.group.is_some_and(|g| g.is_default))
            .cloned()
            .collect();
        if defaults.len() == 1 {
            self.start_task_with_inputs(defaults[0].clone(), all_tasks, inputs, window, cx);
            return;
        }
        if matching.is_empty() {
            // Code-OSS `abstractTaskService.ts:3298-3314,3417-3430`: open quick pick with configure entry.
            let not_found_label = if kind == TaskGroupKind::Build {
                "No build task to run found. Configure Build Task..."
            } else {
                "No test task to run found. Configure Tasks..."
            };
            self.tasks.picker_tasks.clear();
            let items = vec![QuickItem {
                label: not_found_label.to_string(),
                label_hits: Vec::new(),
                description: None,
                description_hits: Vec::new(),
                keybinding: None,
                icon: None,
                action: QuickAction::ConfigureOpenTasksJson,
                separator: None,
            }];
            self.open_quick_pick(placeholder, items, window, cx);
            return;
        }
        let (items, ordered) = build_run_task_items(&matching, &self.tasks.recent_keys);
        self.tasks.picker_tasks = ordered;
        self.open_quick_pick(placeholder, items, window, cx);
    }

    /// Code-OSS `abstractTaskService.ts`: opens `.vscode/tasks.json` if present, else template picker.
    pub(crate) fn open_configure_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone() else {
            self.notify(
                Severity::Info,
                "Tasks are only available on a workspace folder.".to_string(),
                Vec::new(),
                window,
                cx,
            );
            return;
        };
        let tasks_path = folder.join(".vscode").join("tasks.json");
        if tasks_path.is_file() {
            self.open_path(tasks_path, false, window, cx);
            return;
        }
        let items: Vec<QuickItem> = TASK_TEMPLATES
            .iter()
            .enumerate()
            .map(|(i, t)| QuickItem {
                label: t.label.to_string(),
                label_hits: Vec::new(),
                description: Some(t.description.to_string()),
                description_hits: Vec::new(),
                keybinding: None,
                icon: None,
                action: QuickAction::ConfigureTaskTemplate(i),
                separator: None,
            })
            .collect();
        self.open_quick_pick("Select a Task Template", items, window, cx);
    }

    pub(crate) fn open_workspace_tasks_json(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_configure_tasks(window, cx);
    }

    pub(crate) fn create_tasks_json_from_template(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.folder.clone() else { return };
        let Some(template) = TASK_TEMPLATES.get(idx) else { return };
        let vscode_dir = folder.join(".vscode");
        if let Err(e) = std::fs::create_dir_all(&vscode_dir) {
            self.notify(Severity::Error, format!("Failed to create .vscode directory: {e}"), Vec::new(), window, cx);
            return;
        }
        let path = vscode_dir.join("tasks.json");
        if !path.is_file()
            && let Err(e) = std::fs::write(&path, template.content)
        {
            self.notify(Severity::Error, format!("Failed to write tasks.json: {e}"), Vec::new(), window, cx);
            return;
        }
        self.open_path(path, false, window, cx);
    }

    pub(crate) fn run_picked_task(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.picker_tasks.get(idx).cloned() else { return };
        let all_tasks = self.tasks.picker_tasks.clone();
        let inputs = self.tasks.last_inputs.clone();
        self.start_task_with_inputs(task, all_tasks, inputs, window, cx);
    }

    fn start_task_with_inputs(
        &mut self,
        task: TaskDef,
        all_tasks: Vec<TaskDef>,
        input_defs: Vec<InputDef>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let needed: Vec<String> = collect_task_input_ids(&task)
            .into_iter()
            .filter(|id| input_defs.iter().any(|d| d.id() == id))
            .collect();
        if needed.is_empty() {
            self.execute_task_with_deps(task, all_tasks, HashMap::new(), window, cx);
            return;
        }
        self.tasks.pending_input = Some(PendingInputFlow {
            task,
            all_tasks,
            input_defs,
            remaining_ids: needed,
            resolved: HashMap::new(),
        });
        self.prompt_next_task_input(window, cx);
    }

    fn prompt_next_task_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next_def = {
            let Some(flow) = &self.tasks.pending_input else { return };
            let Some(next_id) = flow.remaining_ids.first() else {
                let done = self.tasks.pending_input.take().unwrap();
                self.execute_task_with_deps(done.task, done.all_tasks, done.resolved, window, cx);
                return;
            };
            flow.input_defs.iter().find(|d| d.id() == next_id).cloned()
        };

        let Some(def) = next_def else {
            self.submit_task_input_value(String::new(), window, cx);
            return;
        };

        match def {
            InputDef::PromptString { description, default, .. } => {
                let ph = if description.is_empty() {
                    "Enter input value".to_string()
                } else {
                    description
                };
                self.open_quick_input_box(ph, default.as_deref(), window, cx);
            }
            InputDef::PickString { description, options, .. } => {
                let ph = if description.is_empty() {
                    "Select an option".to_string()
                } else {
                    description
                };
                let items: Vec<QuickItem> = options
                    .into_iter()
                    .map(|opt| QuickItem {
                        label: opt.label,
                        label_hits: Vec::new(),
                        description: None,
                        description_hits: Vec::new(),
                        keybinding: None,
                        icon: None,
                        action: QuickAction::PickTaskInput(opt.value),
                        separator: None,
                    })
                    .collect();
                self.open_quick_pick_owned(ph, items, window, cx);
            }
            InputDef::Command { id, command, args } => {
                // Code-OSS `baseConfigurationResolverService.ts:338-348`.
                match self.execute_input_command(&command, args.as_ref(), window, cx) {
                    Ok(serde_json::Value::String(val)) => {
                        self.submit_task_input_value(val, window, cx);
                    }
                    Ok(serde_json::Value::Null) => {
                        self.tasks.cancel_pending_input();
                    }
                    Ok(_) => {
                        self.tasks.cancel_pending_input();
                        self.notify(
                            Severity::Error,
                            format!(
                                "Cannot substitute input variable '${{input:{id}}}' because command '{command}' did not return a result of type string."
                            ),
                            Vec::new(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        self.tasks.cancel_pending_input();
                        self.notify(
                            Severity::Error,
                            format!("Cannot substitute input variable '${{input:{id}}}': {err}"),
                            Vec::new(),
                            window,
                            cx,
                        );
                    }
                }
            }
        }
    }

    /// Executes a command ID for a `type: "command"` task input via the workbench command registry.
    /// Source: Code-OSS `baseConfigurationResolverService.ts:342-347`.
    pub(crate) fn execute_input_command(
        &mut self,
        command: &str,
        args: Option<&serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        if let Some(handler) = self.tasks.command_handlers.get(command).cloned() {
            return handler(self, args, window, cx);
        }
        if crate::commands::COMMANDS.iter().any(|c| c.id == command) && self.run_command(command, window, cx) {
            return Ok(serde_json::Value::Null);
        }
        Err(format!("command '{command}' not found"))
    }

    pub(crate) fn submit_task_input_value(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(flow) = &mut self.tasks.pending_input
            && !flow.remaining_ids.is_empty()
        {
            let id = flow.remaining_ids.remove(0);
            flow.resolved.insert(id, value);
        }
        self.prompt_next_task_input(window, cx);
    }

    /// Executes `task`, running its `dependsOn` prerequisites first if configured.
    pub(crate) fn execute_task_with_deps(
        &mut self,
        task: TaskDef,
        all_tasks: Vec<TaskDef>,
        resolved_inputs: HashMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tasks.record_recent(task.key());
        self.tasks.last_task = Some(task.clone());

        if task.depends_on.is_empty() {
            let _ = self.launch_single_task(task, &resolved_inputs, window, cx);
            return;
        }

        let mut dep_tasks = Vec::new();
        let mut seen = HashSet::new();
        seen.insert(task.label.clone());
        for dep_label in &task.depends_on {
            if seen.insert(dep_label.clone())
                && let Some(found) = all_tasks.iter().find(|t| t.label == *dep_label)
            {
                dep_tasks.push(found.clone());
            }
        }
        if dep_tasks.is_empty() {
            let _ = self.launch_single_task(task, &resolved_inputs, window, cx);
            return;
        }

        match task.depends_order {
            DependsOrder::Parallel => {
                let mut waiting = HashSet::new();
                for dep in dep_tasks {
                    if let Some(tid) = self.launch_single_task(dep, &resolved_inputs, window, cx) {
                        waiting.insert(tid);
                    }
                }
                if waiting.is_empty() {
                    let _ = self.launch_single_task(task, &resolved_inputs, window, cx);
                } else {
                    self.tasks.pending_dependents.push(PendingDependent {
                        waiting_for: waiting,
                        remaining_seq: Vec::new(),
                        final_task: task,
                        resolved_inputs,
                        all_tasks,
                        aborted: false,
                    });
                }
            }
            DependsOrder::Sequence => {
                let first = dep_tasks.remove(0);
                if let Some(tid) = self.launch_single_task(first, &resolved_inputs, window, cx) {
                    let mut waiting = HashSet::new();
                    waiting.insert(tid);
                    self.tasks.pending_dependents.push(PendingDependent {
                        waiting_for: waiting,
                        remaining_seq: dep_tasks,
                        final_task: task,
                        resolved_inputs,
                        all_tasks,
                        aborted: false,
                    });
                }
            }
        }
    }

    fn build_variable_context(
        &self,
        resolved_inputs: &HashMap<String, String>,
        cwd_override: Option<PathBuf>,
        cx: &App,
    ) -> VariableContext {
        let active_view = self.area.active_view();
        let (active_file, line_number, selected_text) = match active_view {
            Some(view) => {
                let v = view.read(cx);
                let sel = v.state.primary();
                let line = Some(sel.head.line + 1);
                let selected = if sel.is_empty() {
                    None
                } else {
                    let range = edoctsur_text::Range { start: sel.start(), end: sel.end() };
                    Some(v.state.buffer.text_in(range))
                };
                (v.path.clone(), line, selected)
            }
            None => (None, None, None),
        };
        VariableContext {
            workspace_folder: self.folder.clone(),
            active_file,
            line_number,
            selected_text,
            default_build_task: None,
            cwd: cwd_override.or_else(|| self.folder.clone()),
            env_override: None,
            config: HashMap::new(),
            inputs: resolved_inputs.clone(),
        }
    }

    /// Launches a single task into a new or reused task terminal; returns its terminal ID on success.
    pub(crate) fn launch_single_task(
        &mut self,
        task: TaskDef,
        resolved_inputs: &HashMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let Some(raw_cmd) = task.command.clone() else {
            self.notify(
                Severity::Error,
                format!("Task '{}' has no command to execute.", task.label),
                Vec::new(),
                window,
                cx,
            );
            return None;
        };

        let base_ctx = self.build_variable_context(resolved_inputs, None, cx);
        let cwd = task
            .options
            .cwd
            .as_deref()
            .map(|c| PathBuf::from(substitute_variables(c, &base_ctx)))
            .or_else(|| self.folder.clone())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));

        let ctx = self.build_variable_context(resolved_inputs, Some(cwd.clone()), cx);
        let cmd = raw_cmd.map_value(|s| substitute_variables(s, &ctx));
        let args: Vec<CommandString> = task
            .args
            .iter()
            .map(|a| a.map_value(|s| substitute_variables(s, &ctx)))
            .collect();
        let mut env = HashMap::new();
        for (k, v) in &task.options.env {
            env.insert(k.clone(), substitute_variables(v, &ctx));
        }

        let settings = self.terminal_settings(cx);
        let (profiles, default_name) = self.terminal_profiles(cx);
        let default_profile = edoctsur_terminal::default_profile(&profiles, default_name.as_deref()).cloned();

        let (profile, cmd_display) = match resolve_shell_profile(&task, default_profile, &cmd, &args, &env) {
            Ok(pair) => pair,
            Err(e) => {
                self.notify(Severity::Error, e, Vec::new(), window, cx);
                return None;
            }
        };

        let collectors: Vec<ProblemCollector> = task
            .problem_matchers
            .iter()
            .filter_map(|spec| resolve_problem_matcher(spec, &ctx))
            .map(ProblemCollector::new)
            .collect();
        for col in &collectors {
            self.tasks.update_owner_diagnostics(col.owner().to_string(), HashMap::new());
        }
        self.refresh_marker_zones(cx);

        let echo_text = task
            .presentation
            .echo
            .then(|| format!("Executing task: {cmd_display}"));
        let wait_msg = wait_on_exit_message(&task.presentation, task.is_background);

        let launch = TaskTerminalLaunch {
            title: task.display_terminal_name(),
            icon: task.icon.clone().unwrap_or_else(|| "tools".into()),
            profile,
            cwd,
            command_line_display: cmd_display,
            echo_text,
            wait_on_exit: wait_msg,
            clear_on_reuse: task.presentation.clear,
            task_key: task.key(),
            panel_kind: task.presentation.panel,
            collectors,
        };

        // Check for a reusable idle task terminal (`terminalTaskSystem.ts:1440-1500`).
        let reusable = self.find_reusable_task_terminal(&task, cx);
        let term_id = if let Some((gi, pi, view)) = reusable {
            let tid = view.read(cx).instance.id;
            let res = view.update(cx, |v, cx| v.reuse_for_task(launch, cx));
            if let Err(e) = res {
                self.notify(Severity::Error, e, Vec::new(), window, cx);
                return None;
            }
            self.terminals.active_group = gi;
            self.terminals.groups[gi].active_pane = pi;
            self.apply_task_presentation(&task.presentation, &view, window, cx);
            tid
        } else {
            let tid = Self::alloc_terminal_id();
            let view = match TerminalView::try_spawn_task(tid, launch, &settings, cx) {
                Ok(v) => v,
                Err(e) => {
                    self.notify(Severity::Error, e, Vec::new(), window, cx);
                    return None;
                }
            };
            self.subscribe_terminal_events(&view, window, cx);
            self.terminals.push_group(view.clone());
            self.apply_task_presentation(&task.presentation, &view, window, cx);
            tid
        };

        self.tasks.running.insert(
            term_id,
            RunningTask {
                terminal_id: term_id,
                task,
                resolved_inputs: resolved_inputs.clone(),
                had_problems: false,
            },
        );
        cx.notify();
        Some(term_id)
    }

    fn find_reusable_task_terminal(
        &self,
        task: &TaskDef,
        cx: &App,
    ) -> Option<(usize, usize, Entity<TerminalView>)> {
        let key = task.key();
        match task.presentation.panel {
            PanelKind::New => None,
            PanelKind::Dedicated => {
                for (gi, g) in self.terminals.groups.iter().enumerate() {
                    for (pi, v) in g.panes.iter().enumerate() {
                        let view = v.read(cx);
                        if view.is_task
                            && !view.task_running
                            && view.task_key.as_deref() == Some(key.as_str())
                        {
                            return Some((gi, pi, v.clone()));
                        }
                    }
                }
                None
            }
            PanelKind::Shared => {
                for (gi, g) in self.terminals.groups.iter().enumerate() {
                    for (pi, v) in g.panes.iter().enumerate() {
                        let view = v.read(cx);
                        if view.is_task
                            && !view.task_running
                            && view.task_panel_kind == Some(PanelKind::Shared)
                        {
                            return Some((gi, pi, v.clone()));
                        }
                    }
                }
                None
            }
        }
    }

    fn apply_task_presentation(
        &mut self,
        pres: &PresentationOptions,
        view: &Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if pres.reveal == RevealKind::Always {
            self.layout.panel_visible = true;
            self.panel_tab = 3;
        }
        if pres.reveal_problems == RevealProblemKind::Always {
            self.layout.panel_visible = true;
            self.panel_tab = 0;
        }
        if pres.focus {
            self.layout.panel_visible = true;
            self.panel_tab = 3;
            window.focus(&view.focus_handle(cx), cx);
        }
    }

    #[allow(clippy::mutable_key_type)]
    pub(crate) fn on_task_diagnostics(
        &mut self,
        term_id: u64,
        owner: String,
        diagnostics: HashMap<Uri, Vec<Diagnostic>>,
        cx: &mut Context<Self>,
    ) {
        let has_diags = !diagnostics.is_empty();
        self.tasks.update_owner_diagnostics(owner, diagnostics);
        self.refresh_marker_zones(cx);
        if has_diags && let Some(rt) = self.tasks.running.get_mut(&term_id) {
            rt.had_problems = true;
            if rt.task.presentation.reveal_problems == RevealProblemKind::OnProblem {
                self.layout.panel_visible = true;
                self.panel_tab = 0;
            }
        }
        cx.notify();
    }

    pub(crate) fn on_task_terminal_exited(
        &mut self,
        term_id: u64,
        exit_code: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let finished = self.tasks.running.remove(&term_id);
        let failed = exit_code.is_some_and(|c| c != 0);
        if let Some(rt) = &finished
            && rt.task.presentation.reveal == RevealKind::Silent
            && (failed || rt.had_problems)
        {
            self.layout.panel_visible = true;
            self.panel_tab = 3;
        }

        // Advance any pending dependent task chains.
        let mut to_launch: Vec<(TaskDef, Vec<TaskDef>, HashMap<String, String>)> = Vec::new();
        let mut next_seq_wave: Vec<(usize, TaskDef, HashMap<String, String>)> = Vec::new();
        for (idx, dep) in self.tasks.pending_dependents.iter_mut().enumerate() {
            if dep.waiting_for.remove(&term_id) {
                if failed {
                    dep.aborted = true;
                    dep.waiting_for.clear();
                } else if dep.waiting_for.is_empty() {
                    if !dep.remaining_seq.is_empty() {
                        let next_dep = dep.remaining_seq.remove(0);
                        next_seq_wave.push((idx, next_dep, dep.resolved_inputs.clone()));
                    } else {
                        to_launch.push((
                            dep.final_task.clone(),
                            dep.all_tasks.clone(),
                            dep.resolved_inputs.clone(),
                        ));
                        dep.aborted = true; // mark for removal
                    }
                }
            }
        }

        for (idx, next_dep, inputs) in next_seq_wave {
            if let Some(tid) = self.launch_single_task(next_dep, &inputs, window, cx)
                && let Some(dep) = self.tasks.pending_dependents.get_mut(idx)
            {
                dep.waiting_for.insert(tid);
            }
        }

        self.tasks.pending_dependents.retain(|d| !d.aborted && !d.waiting_for.is_empty());

        for (task, _all, inputs) in to_launch {
            let _ = self.launch_single_task(task, &inputs, window, cx);
        }
        cx.notify();
    }

    pub(crate) fn open_terminate_task_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let running = self.tasks.running_list();
        if running.is_empty() {
            self.notify(Severity::Info, "No task is currently running.".to_string(), Vec::new(), window, cx);
            return;
        }
        let items: Vec<QuickItem> = running
            .into_iter()
            .map(|rt| QuickItem {
                label: rt.task.label.clone(),
                label_hits: Vec::new(),
                description: rt.task.detail.clone(),
                description_hits: Vec::new(),
                keybinding: None,
                icon: Some("tools".into()),
                action: QuickAction::TerminateTask(rt.terminal_id),
                separator: None,
            })
            .collect();
        self.open_quick_pick("Select a task to terminate", items, window, cx);
    }

    pub(crate) fn open_restart_task_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let running = self.tasks.running_list();
        if running.is_empty() {
            self.notify(Severity::Info, "No task is currently running.".to_string(), Vec::new(), window, cx);
            return;
        }
        let items: Vec<QuickItem> = running
            .into_iter()
            .map(|rt| QuickItem {
                label: rt.task.label.clone(),
                label_hits: Vec::new(),
                description: rt.task.detail.clone(),
                description_hits: Vec::new(),
                keybinding: None,
                icon: Some("tools".into()),
                action: QuickAction::RestartTask(rt.terminal_id),
                separator: None,
            })
            .collect();
        self.open_quick_pick("Select the task to restart", items, window, cx);
    }

    pub(crate) fn open_show_running_tasks_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let running = self.tasks.running_list();
        if running.is_empty() {
            self.notify(Severity::Info, "No task is currently running.".to_string(), Vec::new(), window, cx);
            return;
        }
        let items: Vec<QuickItem> = running
            .into_iter()
            .map(|rt| QuickItem {
                label: rt.task.label.clone(),
                label_hits: Vec::new(),
                description: rt.task.detail.clone(),
                description_hits: Vec::new(),
                keybinding: None,
                icon: Some("tools".into()),
                action: QuickAction::FocusTaskTerminal(rt.terminal_id),
                separator: None,
            })
            .collect();
        self.open_quick_pick("Select the task to show its output", items, window, cx);
    }

    pub(crate) fn terminate_task_terminal(&mut self, term_id: u64, _window: &mut Window, cx: &mut Context<Self>) {
        self.tasks.running.remove(&term_id);
        if let Some((gi, pi)) = self.terminals.find_by_id(term_id, cx)
            && let Some(view) = self.terminals.groups[gi].panes.get(pi).cloned()
        {
            view.update(cx, |v, cx| v.kill_task_process(cx));
        }
        cx.notify();
    }

    pub(crate) fn restart_task_terminal(&mut self, term_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rt) = self.tasks.running.remove(&term_id) else { return };
        if let Some((gi, pi)) = self.terminals.find_by_id(term_id, cx)
            && let Some(view) = self.terminals.groups[gi].panes.get(pi).cloned()
        {
            view.update(cx, |v, cx| v.kill_task_process(cx));
        }
        let _ = self.launch_single_task(rt.task, &rt.resolved_inputs, window, cx);
    }

    pub(crate) fn focus_task_terminal(&mut self, term_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((gi, pi)) = self.terminals.find_by_id(term_id, cx) {
            self.layout.panel_visible = true;
            self.panel_tab = 3;
            self.terminals.active_group = gi;
            self.terminals.groups[gi].active_pane = pi;
            if let Some(view) = self.terminals.groups[gi].panes.get(pi).cloned() {
                window.focus(&view.focus_handle(cx), cx);
            }
            cx.notify();
        }
    }
}
