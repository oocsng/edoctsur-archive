use super::*;
use crate::app::Workbench;
use crate::quick_input::QuickAction;
use crate::settings::TerminalSettings;
use edoctsur_lsp::uri::path_to_uri;
use gpui::{TestAppContext, VisualTestContext};
use lsp_types::{DiagnosticSeverity, NumberOrString};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[test]
fn parse_tasks_json_v2_shell_process_overrides_groups_and_inputs() {
    let fixture = r#"{
        // JSONC comment
        "version": "2.0.0",
        "options": {
            "cwd": "${workspaceFolder}",
            "env": { "COMMON": "1" }
        },
        "windows": {
            "options": {
                "shell": { "executable": "cmd.exe", "args": ["/d", "/c"] }
            }
        },
        "tasks": [
            {
                "label": "build-app",
                "type": "shell",
                "command": "cargo",
                "args": [
                    "build",
                    { "value": "my target", "quoting": "strong" },
                    { "value": "hello world", "quoting": "escape" }
                ],
                "windows": {
                    "command": "cargo.exe",
                    "options": { "env": { "WIN_ONLY": "yes" } }
                },
                "group": { "kind": "build", "isDefault": true },
                "dependsOn": ["lint", "codegen"],
                "dependsOrder": "sequence",
                "presentation": {
                    "reveal": "silent",
                    "revealProblems": "onProblem",
                    "focus": true,
                    "panel": "dedicated",
                    "showReuseMessage": false,
                    "clear": true,
                    "echo": false,
                    "close": false
                },
                "runOptions": {
                    "reevaluateOnRerun": false,
                    "runOn": "folderOpen",
                    "instanceLimit": 3
                },
                "isBackground": true,
                "problemMatcher": ["$gcc", "$tsc"]
            },
            {
                "label": "run-proc",
                "type": "process",
                "command": "node",
                "args": ["index.js"],
                "group": "test",
                "dependsOn": "build-app"
            }
        ],
        "inputs": [
            {
                "id": "envName",
                "type": "pickString",
                "description": "Target environment",
                "options": ["dev", { "label": "Production", "value": "prod" }],
                "default": "dev"
            },
            {
                "id": "tag",
                "type": "promptString",
                "description": "Release tag",
                "default": "v1.0"
            }
        ]
    }"#;

    let cfg = parse_tasks_json(fixture, Platform::Windows).expect("valid JSONC");
    assert_eq!(cfg.version, "2.0.0");
    assert_eq!(cfg.tasks.len(), 2);
    assert_eq!(cfg.inputs.len(), 2);

    let t0 = &cfg.tasks[0];
    assert_eq!(t0.label, "build-app");
    assert_eq!(t0.task_type, TaskType::Shell);
    assert_eq!(t0.command, Some(CommandString::Plain("cargo.exe".into())));
    assert_eq!(t0.args.len(), 3);
    assert_eq!(
        t0.args[1],
        CommandString::Quoted { value: "my target".into(), quoting: ShellQuoting::Strong }
    );
    assert_eq!(t0.options.cwd.as_deref(), Some("${workspaceFolder}"));
    assert_eq!(t0.options.env.get("COMMON").map(String::as_str), Some("1"));
    assert_eq!(t0.options.env.get("WIN_ONLY").map(String::as_str), Some("yes"));
    assert_eq!(
        t0.options.shell.as_ref().and_then(|s| s.executable.as_deref()),
        Some("cmd.exe")
    );
    assert_eq!(t0.group, Some(TaskGroup { kind: TaskGroupKind::Build, is_default: true }));
    assert_eq!(t0.depends_on, vec!["lint", "codegen"]);
    assert_eq!(t0.depends_order, DependsOrder::Sequence);
    assert_eq!(t0.presentation.reveal, RevealKind::Silent);
    assert_eq!(t0.presentation.reveal_problems, RevealProblemKind::OnProblem);
    assert!(t0.presentation.focus);
    assert_eq!(t0.presentation.panel, PanelKind::Dedicated);
    assert!(!t0.presentation.show_reuse_message);
    assert!(t0.presentation.clear);
    assert!(!t0.presentation.echo);
    assert_eq!(t0.presentation.close, Some(false));
    assert!(!t0.run_options.reevaluate_on_rerun);
    assert_eq!(t0.run_options.run_on, RunOnOptions::FolderOpen);
    assert_eq!(t0.run_options.instance_limit, 3);
    assert!(t0.is_background);
    assert_eq!(
        t0.problem_matchers,
        vec![ProblemMatcherSpec::Named("$gcc".into()), ProblemMatcherSpec::Named("$tsc".into())]
    );

    let t1 = &cfg.tasks[1];
    assert_eq!(t1.task_type, TaskType::Process);
    assert_eq!(t1.group, Some(TaskGroup { kind: TaskGroupKind::Test, is_default: false }));
    assert_eq!(t1.depends_on, vec!["build-app"]);

    // Linux should keep non-Windows command.
    let cfg_linux = parse_tasks_json(fixture, Platform::Linux).expect("valid JSONC");
    assert_eq!(cfg_linux.tasks[0].command, Some(CommandString::Plain("cargo".into())));
}

#[test]
fn shell_quoting_rules_for_cmd_powershell_and_bash() {
    // Plain command with no args stays verbatim.
    assert_eq!(
        build_shell_command_line("cmd.exe", &CommandString::Plain("echo Hello World".into()), &[]),
        "echo Hello World"
    );
    // PowerShell quotes command with spaces and adds `&`.
    assert_eq!(
        build_shell_command_line(
            "powershell.exe",
            &CommandString::Plain("C:\\My Tools\\run.exe".into()),
            &[CommandString::Plain("arg with space".into())],
        ),
        "& 'C:\\My Tools\\run.exe' 'arg with space'"
    );
    // Bash escape quoting escapes spaces.
    assert_eq!(
        build_shell_command_line(
            "bash",
            &CommandString::Plain("echo".into()),
            &[CommandString::Quoted { value: "hello world".into(), quoting: ShellQuoting::Escape }],
        ),
        "echo hello\\ world"
    );
    // cmd.exe wraps whole line when both command and arg are quoted.
    assert_eq!(
        build_shell_command_line(
            "cmd.exe",
            &CommandString::Plain("C:\\My Tools\\a.exe".into()),
            &[CommandString::Plain("two words".into())],
        ),
        "\"\"C:\\My Tools\\a.exe\" \"two words\"\""
    );
}

#[test]
fn variable_substitution_covers_workspace_file_env_config_and_inputs() {
    let mut env = HashMap::new();
    env.insert("BUILD_MODE".into(), "release".into());
    let mut config = HashMap::new();
    config.insert("editor.tabSize".into(), "4".into());
    let mut inputs = HashMap::new();
    inputs.insert("target".into(), "x86_64".into());

    let ws = PathBuf::from("project");
    let file = ws.join("src").join("main.rs");
    let ctx = VariableContext {
        workspace_folder: Some(ws.clone()),
        active_file: Some(file.clone()),
        line_number: Some(42),
        selected_text: Some("foo".into()),
        default_build_task: Some("build-app".into()),
        cwd: Some(ws.clone()),
        env_override: Some(env),
        config,
        inputs,
    };

    assert_eq!(substitute_variables("${workspaceFolderBasename}", &ctx), "project");
    assert_eq!(substitute_variables("${fileBasename}", &ctx), "main.rs");
    assert_eq!(substitute_variables("${fileBasenameNoExtension}", &ctx), "main");
    assert_eq!(substitute_variables("${fileExtname}", &ctx), ".rs");
    assert_eq!(
        substitute_variables("${relativeFile}", &ctx),
        PathBuf::from("src").join("main.rs").to_string_lossy()
    );
    assert_eq!(substitute_variables("${relativeFileDirname}", &ctx), "src");
    assert_eq!(substitute_variables("${lineNumber}:${selectedText}", &ctx), "42:foo");
    assert_eq!(
        substitute_variables("${env:BUILD_MODE}-${config:editor.tabSize}-${input:target}", &ctx),
        "release-4-x86_64"
    );
    assert_eq!(substitute_variables("${unknownVar}", &ctx), "${unknownVar}");

    let mut collected = Vec::new();
    collect_input_ids("build ${input:a} --flag ${input:b} ${input:a}", &mut collected);
    assert_eq!(collected, vec!["a", "b"]);
}

#[test]
fn builtin_and_inline_problem_matchers_parse_single_multiline_and_background() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = VariableContext {
        workspace_folder: Some(dir.path().to_path_buf()),
        cwd: Some(dir.path().to_path_buf()),
        ..Default::default()
    };

    // $tsc
    let mut tsc = ProblemCollector::new(builtin_matcher("$tsc", &ctx).unwrap());
    assert_eq!(
        tsc.process_line("\x1b[31msrc/app.ts(12,5): error TS2322: Type 'string' is not assignable to type 'number'.\x1b[0m"),
        CollectorEvent::DiagnosticAdded
    );
    let uri = edoctsur_lsp::uri::normalize(&path_to_uri(&dir.path().join("src/app.ts")));
    let diags = tsc.diagnostics().get(&uri).expect("tsc diagnostic");
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].range.start.line, 11);
    assert_eq!(diags[0].range.start.character, 4);
    assert_eq!(diags[0].severity, Some(DiagnosticSeverity::ERROR));
    assert_eq!(diags[0].code, Some(NumberOrString::String("2322".into())));
    assert_eq!(diags[0].source.as_deref(), Some("ts"));

    // $tsc-watch background begins/ends clears previous diagnostics.
    let mut tscw = ProblemCollector::new(builtin_matcher("$tsc-watch", &ctx).unwrap());
    assert_eq!(
        tscw.process_line("[12:00:01 PM] Starting compilation in watch mode..."),
        CollectorEvent::BackgroundBegan
    );
    assert!(tscw.is_background_active());
    tscw.process_line("src/app.ts(1,1): error TS1005: ';' expected.");
    assert_eq!(tscw.diagnostics().len(), 1);
    assert_eq!(
        tscw.process_line("[12:00:02 PM] Found 1 error. Watching for file changes."),
        CollectorEvent::BackgroundEnded
    );
    assert!(!tscw.is_background_active());
    // Next cycle clears old diagnostics on beginsPattern.
    assert_eq!(
        tscw.process_line("[12:00:05 PM] File change detected. Starting incremental compilation..."),
        CollectorEvent::BackgroundBegan
    );
    assert!(tscw.diagnostics().is_empty());

    // $gcc
    let mut gcc = ProblemCollector::new(builtin_matcher("$gcc", &ctx).unwrap());
    assert_eq!(
        gcc.process_line("main.c:8:14: warning: unused variable 'x'"),
        CollectorEvent::DiagnosticAdded
    );
    let gcc_uri = edoctsur_lsp::uri::normalize(&path_to_uri(&dir.path().join("main.c")));
    assert_eq!(gcc.diagnostics()[&gcc_uri][0].severity, Some(DiagnosticSeverity::WARNING));

    // $eslint-compact
    let mut es_compact = ProblemCollector::new(builtin_matcher("$eslint-compact", &ctx).unwrap());
    assert_eq!(
        es_compact.process_line("index.js: line 3, col 10, Warning - Unexpected console statement. (no-console)"),
        CollectorEvent::DiagnosticAdded
    );
    let es_uri = edoctsur_lsp::uri::normalize(&path_to_uri(&dir.path().join("index.js")));
    assert_eq!(es_compact.diagnostics()[&es_uri][0].code, Some(NumberOrString::String("no-console".into())));

    // $eslint-stylish (multi-line + loop)
    let mut es_stylish = ProblemCollector::new(builtin_matcher("$eslint-stylish", &ctx).unwrap());
    let abs_js = dir.path().join("foo.js");
    let abs_str = abs_js.to_string_lossy().into_owned();
    es_stylish.process_line(&abs_str);
    assert_eq!(
        es_stylish.process_line("  4:2  error  Missing semicolon  semi"),
        CollectorEvent::DiagnosticAdded
    );
    assert_eq!(
        es_stylish.process_line("  9:5  warning  Unexpected var  no-var"),
        CollectorEvent::DiagnosticAdded
    );
    let stylish_uri = edoctsur_lsp::uri::normalize(&path_to_uri(&abs_js));
    assert_eq!(es_stylish.diagnostics()[&stylish_uri].len(), 2);

    // $msCompile
    let mut msc = ProblemCollector::new(builtin_matcher("$msCompile", &ctx).unwrap());
    assert_eq!(
        msc.process_line("C:\\proj\\a.cs(10,3): error CS0103: The name 'foo' does not exist"),
        CollectorEvent::DiagnosticAdded
    );
    assert_eq!(msc.diagnostics().values().next().unwrap()[0].code, Some(NumberOrString::String("CS0103".into())));

    // $go
    let mut go = ProblemCollector::new(builtin_matcher("$go", &ctx).unwrap());
    assert_eq!(go.process_line("main.go:15:2: undefined: fmt"), CollectorEvent::DiagnosticAdded);
    assert_eq!(go.diagnostics().len(), 1);

    // Inline matcher with custom background begin/end
    let inline = serde_json::json!({
        "owner": "custom",
        "source": "mytool",
        "fileLocation": ["relative", "${workspaceFolder}"],
        "pattern": {
            "regexp": "^MYERR\\s+(\\S+):(\\d+):(\\d+)\\s+(.*)$",
            "file": 1,
            "line": 2,
            "column": 3,
            "message": 4
        },
        "background": {
            "activeOnStart": false,
            "beginsPattern": "^START$",
            "endsPattern": "^DONE$"
        }
    });
    let mut custom = ProblemCollector::new(
        resolve_problem_matcher(&ProblemMatcherSpec::Inline(inline), &ctx).unwrap(),
    );
    assert_eq!(custom.process_line("START"), CollectorEvent::BackgroundBegan);
    assert_eq!(custom.process_line("MYERR lib.rs:5:9 bad token"), CollectorEvent::DiagnosticAdded);
    assert_eq!(custom.process_line("DONE"), CollectorEvent::BackgroundEnded);
    let custom_uri = edoctsur_lsp::uri::normalize(&path_to_uri(&dir.path().join("lib.rs")));
    assert_eq!(custom.diagnostics()[&custom_uri][0].message, "bad token");
}

#[test]
fn detects_npm_typescript_gulp_grunt_and_jake_tasks() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{ "name": "demo", "scripts": { "build": "tsc", "test": "vitest", "lint": "eslint ." } }"#,
    )
    .unwrap();
    fs::write(dir.path().join("yarn.lock"), "").unwrap();
    fs::write(dir.path().join("tsconfig.json"), r#"{ "compilerOptions": {} }"#).unwrap();
    fs::write(dir.path().join("gulpfile.js"), "").unwrap();
    fs::write(dir.path().join("Gruntfile.js"), "").unwrap();
    fs::write(dir.path().join("Jakefile.js"), "").unwrap();

    // Place fake local tool shims in `node_modules/.bin/` that verify the exact flags Code-OSS passes.
    let bin_dir = dir.path().join("node_modules").join(".bin");
    fs::create_dir_all(&bin_dir).unwrap();
    if cfg!(windows) {
        fs::write(
            bin_dir.join("gulp.cmd"),
            "@echo off\r\nif \"%1\"==\"--tasks-simple\" (\r\n  echo compile\r\n  echo clean\r\n)\r\n",
        )
        .unwrap();
        fs::write(
            bin_dir.join("grunt.cmd"),
            "@echo off\r\nif \"%1\"==\"--help\" (\r\n  echo Available tasks\r\n  echo         build  Build project. *\r\n  echo          test  Run tests.\r\n  echo Tasks run in the order specified\r\n)\r\n",
        )
        .unwrap();
        fs::write(
            bin_dir.join("jake.cmd"),
            "@echo off\r\nif \"%1\"==\"--tasks\" (\r\n  echo jake test  # Run tests\r\n  echo jake build # Build project\r\n)\r\n",
        )
        .unwrap();
    }

    let tasks = detect_workspace_tasks(dir.path());
    let labels: Vec<&str> = tasks.iter().map(|t| t.label.as_str()).collect();

    assert!(labels.contains(&"npm: build"), "missing npm: build in {labels:?}");
    assert!(labels.contains(&"npm: test"), "missing npm: test in {labels:?}");
    assert!(labels.contains(&"npm: lint"), "missing npm: lint in {labels:?}");
    assert!(labels.contains(&"tsc: build - tsconfig.json"), "missing tsc build in {labels:?}");
    assert!(labels.contains(&"tsc: watch - tsconfig.json"), "missing tsc watch in {labels:?}");
    if cfg!(windows) {
        assert!(labels.contains(&"gulp: compile"), "missing gulp compile in {labels:?}");
        assert!(labels.contains(&"gulp: clean"), "missing gulp clean in {labels:?}");
        assert!(labels.contains(&"grunt: build"), "missing grunt build in {labels:?}");
        assert!(labels.contains(&"grunt: test"), "missing grunt test in {labels:?}");
        assert!(labels.contains(&"jake: test"), "missing jake test in {labels:?}");
        assert!(labels.contains(&"jake: build"), "missing jake build in {labels:?}");
    }

    // yarn.lock selects `yarn` as package manager.
    let npm_build = tasks.iter().find(|t| t.label == "npm: build").unwrap();
    assert_eq!(npm_build.command, Some(CommandString::Plain("yarn".into())));
    assert_eq!(npm_build.group, Some(TaskGroup { kind: TaskGroupKind::Build, is_default: false }));

    let tsc_watch = tasks.iter().find(|t| t.label == "tsc: watch - tsconfig.json").unwrap();
    assert!(tsc_watch.is_background);
    assert_eq!(tsc_watch.problem_matchers, vec![ProblemMatcherSpec::Named("$tsc-watch".into())]);

    // Turning off autoDetect settings disables those providers.
    let mut off = TaskAutoDetectSettings::default();
    off.apply_json(&serde_json::json!({
        "gulp.autoDetect": "off",
        "grunt.autoDetect": "off",
        "jake.autoDetect": "off",
        "npm.autoDetect": "off",
        "typescript.tsc.autoDetect": "build"
    }));
    let filtered = detect_workspace_tasks_with_settings(dir.path(), &off);
    let filtered_labels: Vec<&str> = filtered.iter().map(|t| t.label.as_str()).collect();
    assert_eq!(filtered_labels, vec!["tsc: build - tsconfig.json"]);
}

#[test]
fn parses_gulp_grunt_and_jake_tool_stdout() {
    assert_eq!(parse_gulp_tasks_output("default\r\nbuild\n\ntest\n"), vec!["default", "build", "test"]);
    let grunt_out = "\
Grunt: The JavaScript Task Runner

Available tasks
        uglify  Minify files with UglifyJS. *
        jshint  Validate files with JSHint. *
          test  Alias for \"jshint\" tasks.
          long  Alias for \"eslint\",
                \"autoprefixer\", tasks.

Tasks run in the order specified
";
    assert_eq!(parse_grunt_help_output(grunt_out), vec!["uglify", "jshint", "test", "long"]);
    let jake_out = "jake default  # Default task\njake build    # Build all\nignored line\n";
    assert_eq!(parse_jake_tasks_output(jake_out), vec!["default", "build"]);
}

fn init_test_globals(cx: &mut TestAppContext) {
    let theme = edoctsur_theme::Theme::load(
        &crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"),
        "vs-dark",
    )
    .unwrap();
    cx.update(|cx| {
        cx.set_global(crate::colors::ThemeGlobal(theme));
        cx.set_global(crate::scale::UiScale(1.0));
        cx.set_global(TerminalSettings::default());
    });
}

fn wait_until(vcx: &mut VisualTestContext, mut cond: impl FnMut(&mut VisualTestContext) -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        vcx.run_until_parked();
        if cond(vcx) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

#[gpui::test]
fn run_task_picker_shows_recent_configured_and_detected_groups(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".vscode")).unwrap();
    fs::write(
        dir.path().join(".vscode").join("tasks.json"),
        r#"{
            "version": "2.0.0",
            "tasks": [
                { "label": "my-build", "type": "shell", "command": "echo build" },
                { "label": "my-recent", "type": "shell", "command": "echo recent" }
            ]
        }"#,
    )
    .unwrap();
    fs::write(dir.path().join("package.json"), r#"{ "scripts": { "dev": "vite" } }"#).unwrap();
    fs::write(dir.path().join("tsconfig.json"), r#"{}"#).unwrap();

    init_test_globals(cx);
    let (wb, vcx) = cx.add_window_view(|window, cx| {
        let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
        wb.tasks.record_recent("Workspace:my-recent".into());
        wb.run_command("workbench.action.tasks.runTask", window, cx);
        wb
    });
    vcx.run_until_parked();

    let items: Vec<(String, Option<String>)> = wb.read_with(vcx, |wb, _| {
        wb.quick_items()
            .iter()
            .map(|i| (i.label.clone(), i.separator.as_ref().map(|s| s.to_string())))
            .collect()
    });
    assert!(
        items.iter().any(|(l, s)| l == "my-recent" && s.as_deref() == Some("recently used")),
        "expected recently used group: {items:?}"
    );
    assert!(
        items.iter().any(|(l, s)| l == "my-build" && s.as_deref() == Some("configured")),
        "expected configured group: {items:?}"
    );
    assert!(
        items.iter().any(|(_, s)| s.as_deref() == Some("detected")),
        "expected detected group: {items:?}"
    );
    assert!(items.iter().any(|(l, _)| l == "npm: dev"), "expected npm: dev in {items:?}");
    assert!(
        items.iter().any(|(l, _)| l == "tsc: build - tsconfig.json"),
        "expected tsc: build in {items:?}"
    );
}

#[gpui::test]
fn configure_tasks_lists_templates_and_creates_tasks_json(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let dir = tempfile::tempdir().unwrap();

    init_test_globals(cx);
    let (wb, vcx) = cx.add_window_view(|window, cx| {
        let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
        wb.run_command("workbench.action.tasks.configureTaskRunner", window, cx);
        wb
    });
    vcx.run_until_parked();

    let labels: Vec<String> = wb.read_with(vcx, |wb, _| {
        wb.quick_items().iter().map(|i| i.label.clone()).collect()
    });
    assert!(labels.contains(&"Others".to_string()), "expected Others template in {labels:?}");
    assert!(labels.contains(&"MSBuild".to_string()), "expected MSBuild template in {labels:?}");

    let others_idx = wb.read_with(vcx, |wb, _| {
        wb.quick_items()
            .iter()
            .find_map(|i| match (&i.label[..], &i.action) {
                ("Others", QuickAction::ConfigureTaskTemplate(idx)) => Some(*idx),
                _ => None,
            })
            .unwrap()
    });
    wb.update_in(vcx, |wb, window, cx| {
        wb.create_tasks_json_from_template(others_idx, window, cx);
    });
    vcx.run_until_parked();

    let tasks_json = dir.path().join(".vscode").join("tasks.json");
    assert!(tasks_json.is_file(), "expected .vscode/tasks.json to be created");
    let content = fs::read_to_string(&tasks_json).unwrap();
    assert!(content.contains("\"version\": \"2.0.0\""));
}

#[gpui::test]
fn shell_task_runs_in_task_terminal_with_reuse_message_and_problem_matcher(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".vscode")).unwrap();
    fs::write(
        dir.path().join(".vscode").join("tasks.json"),
        r#"{
            "version": "2.0.0",
            "tasks": [
                {
                    "label": "hello-task",
                    "type": "shell",
                    "command": "echo HelloTask && echo main.c:3:7: error: boom",
                    "options": {
                        "shell": { "executable": "cmd.exe", "args": ["/d", "/c"] }
                    },
                    "problemMatcher": "$gcc"
                }
            ]
        }"#,
    )
    .unwrap();

    init_test_globals(cx);
    let (wb, vcx) = cx.add_window_view(|window, cx| {
        let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
        let (tasks, _, err) = wb.collect_all_tasks();
        assert!(err.is_none(), "unexpected parse error: {err:?}");
        let task = tasks.into_iter().find(|t| t.label == "hello-task").unwrap();
        wb.launch_single_task(task, &HashMap::new(), window, cx);
        wb
    });

    let finished = wait_until(vcx, |vcx| {
        wb.read_with(vcx, |wb, cx| {
            wb.terminals
                .active_view()
                .is_some_and(|v| v.read(cx).task_waiting_for_key)
        })
    });
    assert!(finished, "task terminal did not finish and enter wait-on-exit state");

    let (title, icon, screen_dump, first_id, diag_counts) = wb.read_with(vcx, |wb, cx| {
        let view = wb.terminals.active_view().unwrap().read(cx);
        let screen = &view.instance.screen;
        let total = screen.scrollback_len() + screen.rows() as usize;
        let mut lines = Vec::new();
        for idx in 0..total {
            let row = screen.line(idx);
            let s: String = row.iter().map(|c| c.ch).collect();
            let trimmed = s.trim_end();
            if !trimmed.is_empty() {
                lines.push(trimmed.to_string());
            }
        }
        (
            view.title().to_string(),
            view.icon().to_string(),
            lines.join("\n"),
            view.instance.id,
            wb.all_diagnostics(cx).counts(),
        )
    });

    assert_eq!(title, "hello-task");
    assert_eq!(icon, "tools");
    assert!(
        screen_dump.contains("Executing task:"),
        "expected echo line in terminal:\n{screen_dump}"
    );
    assert!(
        screen_dump.contains("HelloTask"),
        "expected task output in terminal:\n{screen_dump}"
    );
    assert!(
        screen_dump.contains("Terminal will be reused by tasks, press any key to close it."),
        "expected reuse message in terminal:\n{screen_dump}"
    );
    assert_eq!(diag_counts, (1, 0), "expected $gcc problem matcher to feed 1 error into Problems");

    // Re-running a shared task reuses the same idle terminal instance.
    let reused_id = wb.update_in(vcx, |wb, window, cx| {
        let (tasks, _, _) = wb.collect_all_tasks();
        let task = tasks.into_iter().find(|t| t.label == "hello-task").unwrap();
        wb.launch_single_task(task, &HashMap::new(), window, cx)
    });
    assert_eq!(reused_id, Some(first_id), "expected shared task terminal to be reused");

    let finished_again = wait_until(vcx, |vcx| {
        wb.read_with(vcx, |wb, cx| {
            wb.terminals
                .active_view()
                .is_some_and(|v| v.read(cx).task_waiting_for_key)
        })
    });
    assert!(finished_again, "reused task terminal did not finish");
}

#[gpui::test]
fn command_type_input_runs_registered_command_and_substitutes_result(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".vscode")).unwrap();
    fs::write(
        dir.path().join(".vscode").join("tasks.json"),
        r#"{
            "version": "2.0.0",
            "tasks": [
                {
                    "label": "cmd-input-task",
                    "type": "shell",
                    "command": "echo ${input:cmdTarget}",
                    "options": {
                        "shell": { "executable": "cmd.exe", "args": ["/d", "/c"] }
                    }
                },
                {
                    "label": "bad-cmd-input-task",
                    "type": "shell",
                    "command": "echo ${input:badTarget}"
                }
            ],
            "inputs": [
                {
                    "id": "cmdTarget",
                    "type": "command",
                    "command": "test.resolveTarget",
                    "args": { "env": "ci" }
                },
                {
                    "id": "badTarget",
                    "type": "command",
                    "command": "test.returnNumber"
                }
            ]
        }"#,
    )
    .unwrap();

    init_test_globals(cx);
    let (wb, vcx) = cx.add_window_view(|window, cx| {
        let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
        wb.tasks.register_input_command(
            "test.resolveTarget",
            std::rc::Rc::new(|_wb, args, _window, _cx| {
                let env = args
                    .and_then(|v| v.get("env"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("none");
                Ok(serde_json::Value::String(format!("ResolvedTarget_{env}")))
            }),
        );
        wb.tasks.register_input_command(
            "test.returnNumber",
            std::rc::Rc::new(|_wb, _args, _window, _cx| Ok(serde_json::json!(42))),
        );
        wb.open_run_task_picker(window, cx);
        wb.run_picked_task(0, window, cx);
        wb
    });

    let finished = wait_until(vcx, |vcx| {
        wb.read_with(vcx, |wb, cx| {
            wb.terminals
                .active_view()
                .is_some_and(|v| v.read(cx).task_waiting_for_key)
        })
    });
    assert!(finished, "command-input task did not finish");

    let screen_dump = wb.read_with(vcx, |wb, cx| {
        let screen = &wb.terminals.active_view().unwrap().read(cx).instance.screen;
        let total = screen.scrollback_len() + screen.rows() as usize;
        (0..total)
            .map(|idx| screen.line(idx).iter().map(|c| c.ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    });
    assert!(
        screen_dump.contains("ResolvedTarget_ci"),
        "expected command input result in terminal output:\n{screen_dump}"
    );

    // Non-string command return must notify error and not launch a new terminal.
    let count_before = wb.read_with(vcx, |wb, _| wb.terminals.instance_count());
    wb.update_in(vcx, |wb, window, cx| {
        wb.open_run_task_picker(window, cx);
        wb.run_picked_task(1, window, cx);
    });
    vcx.run_until_parked();
    let count_after = wb.read_with(vcx, |wb, _| wb.terminals.instance_count());
    assert_eq!(count_before, count_after);
    let has_error = wb.read_with(vcx, |wb, _| {
        wb.notifications
            .items
            .iter()
            .any(|n| n.message.contains("did not return a result of type string"))
    });
    assert!(has_error, "expected error notification for non-string command input result");
}

#[gpui::test]
fn empty_build_test_and_run_task_open_quick_pick_with_code_oss_strings(cx: &mut TestAppContext) {
    init_test_globals(cx);
    let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
    vcx.run_until_parked();

    // 1. Run Build Task (Ctrl+Shift+B) with no build task -> quick pick, not a notification.
    wb.update_in(vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.tasks.build", window, cx));
    });
    vcx.run_until_parked();
    wb.read_with(vcx, |wb, _| {
        assert!(wb.notifications.items.is_empty(), "empty build task must not show a notification");
        assert_eq!(wb.quick_placeholder(), Some("Select the build task to run"));
        let items = wb.quick_items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "No build task to run found. Configure Build Task...");
        assert_eq!(items[0].action, crate::quick_input::QuickAction::ConfigureOpenTasksJson);
    });

    // 2. Run Test Task with no test task -> quick pick with Code-OSS string.
    wb.update_in(vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.tasks.test", window, cx));
    });
    vcx.run_until_parked();
    wb.read_with(vcx, |wb, _| {
        assert!(wb.notifications.items.is_empty(), "empty test task must not show a notification");
        assert_eq!(wb.quick_placeholder(), Some("Select the test task to run"));
        let items = wb.quick_items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "No test task to run found. Configure Tasks...");
        assert_eq!(items[0].action, crate::quick_input::QuickAction::ConfigureOpenTasksJson);
    });

    // 3. Run Task with no tasks -> quick pick with Code-OSS "Configure a Task" + plus icon.
    wb.update_in(vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.tasks.runTask", window, cx));
    });
    vcx.run_until_parked();
    wb.read_with(vcx, |wb, _| {
        assert_eq!(wb.quick_placeholder(), Some("Select the task to run"));
        let items = wb.quick_items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "Configure a Task");
        assert_eq!(items[0].icon.as_deref(), Some("plus"));
        assert_eq!(items[0].action, crate::quick_input::QuickAction::ConfigureOpenTasksJson);
    });
}
