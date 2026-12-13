use super::*;
use crate::app::Workbench;
use crate::colors::ThemeGlobal;
use crate::scale::UiScale;
use crate::settings::TerminalSettings;
use edoctsur_terminal::{Color, Screen};
use edoctsur_theme::{Rgba, Theme};
use gpui::{
    AppContext,
    ClipboardItem, Entity, EntityInputHandler, Focusable, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, ScrollEvent,
    TestAppContext, VisualTestContext, point, px,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn load_dark_2026() -> Theme {
    Theme::load(
        &crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"),
        "vs-dark",
    )
    .unwrap()
}

fn cmd_exe_path() -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join("cmd.exe")
}

fn write_settings(dir: &std::path::Path, json: &serde_json::Value) {
    std::fs::write(dir.join("settings.json"), serde_json::to_string_pretty(json).unwrap()).unwrap();
}

fn fake_cmd_settings(extra: Option<(&str, serde_json::Value)>) -> serde_json::Value {
    let cmd = cmd_exe_path();
    let mut obj = serde_json::json!({
        "terminal.integrated.defaultProfile.windows": "Test Cmd",
        "terminal.integrated.profiles.windows": {
            "Test Cmd": {
                "path": cmd.to_string_lossy(),
                "args": ["/d", "/q", "/k"]
            }
        }
    });
    if let Some((k, v)) = extra {
        obj.as_object_mut().unwrap().insert(k.to_string(), v);
    }
    obj
}

fn setup_workbench_with_settings(
    cx: &mut TestAppContext,
    settings: serde_json::Value,
) -> (tempfile::TempDir, Entity<Workbench>, &mut VisualTestContext) {
    cx.background_executor.allow_parking();
    let dir = tempfile::tempdir().unwrap();
    write_settings(dir.path(), &settings);
    cx.update(|cx| {
        cx.set_global(ThemeGlobal(load_dark_2026()));
        cx.set_global(UiScale(1.0));
    });
    let user_dir = dir.path().to_path_buf();
    let (wb, vcx) = cx.add_window_view(|window, cx| {
        let mut wb = Workbench::new(None, window, cx);
        wb.user_dir_override = Some(user_dir);
        wb.run_command("workbench.action.togglePanel", window, cx);
        wb
    });
    vcx.run_until_parked();
    (dir, wb, vcx)
}

fn setup_headless_terminal(
    cx: &mut TestAppContext,
    settings: TerminalSettings,
) -> (Entity<Workbench>, Entity<TerminalView>, &mut VisualTestContext) {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        cx.set_global(ThemeGlobal(load_dark_2026()));
        cx.set_global(UiScale(1.0));
        cx.set_global(settings.clone());
    });
    let (wb, vcx) = cx.add_window_view(|window, cx| {
        let mut wb = Workbench::new(None, window, cx);
        wb.panel_tab = 3;
        wb.layout.panel_visible = true;
        let view = cx.new(|cx| TerminalView::new_headless(1, &settings, cx));
        wb.subscribe_terminal_events(&view, window, cx);
        window.focus(&view.focus_handle(cx), cx);
        wb.terminals.push_group(view);
        wb
    });
    vcx.run_until_parked();
    let view = wb.read_with(vcx, |wb, _| wb.terminals.active_view().unwrap().clone());
    (wb, view, vcx)
}

fn cell_center(view: &Entity<TerminalView>, vcx: &mut VisualTestContext, row: usize, col: u16) -> Point<Pixels> {
    view.read_with(vcx, |v, _| {
        let x = f32::from(v.bounds.origin.x) + v.left_pad + (col as f32 + 0.5) * v.cell_w;
        let y = f32::from(v.bounds.origin.y) + (row as f32 + 0.5) * v.cell_h;
        point(px(x), px(y))
    })
}

fn take_writes(view: &Entity<TerminalView>, vcx: &mut VisualTestContext) -> Vec<u8> {
    view.update(vcx, |v, _| {
        v.test_writes
            .as_mut()
            .map(|w| w.drain(..).flatten().collect())
            .unwrap_or_default()
    })
}

fn screen_text(screen: &Screen) -> String {
    let total = screen.scrollback_len() + screen.rows() as usize;
    let mut out = String::new();
    for i in 0..total {
        for cell in screen.line(i) {
            if cell.width > 0 {
                out.push(cell.ch);
            }
        }
        out.push('\n');
    }
    out
}

fn wait_until(
    vcx: &mut VisualTestContext,
    timeout: Duration,
    mut pred: impl FnMut(&mut VisualTestContext) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        vcx.run_until_parked();
        if pred(vcx) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    vcx.run_until_parked();
    pred(vcx)
}

fn cleanup_terminals(wb: &Entity<Workbench>, vcx: &mut VisualTestContext) {
    wb.update(vcx, |wb, cx| {
        while !wb.terminals.is_empty() {
            wb.kill_terminal_pane(0, 0, cx);
        }
    });
    vcx.run_until_parked();
}

#[gpui::test]
fn terminal_tab_creates_first_terminal(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    assert!(wb.read_with(vcx, |wb, _| wb.terminals.is_empty()));

    let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
    vcx.simulate_click(tab.center(), Modifiers::none());
    vcx.run_until_parked();

    let (count, title) = wb.read_with(vcx, |wb, cx| {
        let count = wb.terminals.instance_count();
        let title = wb.terminals.active_view().map(|v| v.read(cx).instance.title.clone());
        (count, title)
    });
    cleanup_terminals(&wb, vcx);
    assert!(wb.update_in(vcx, |wb, window, cx| wb.context_keys(window, cx).get_bool("terminalHasBeenCreated")));
    assert_eq!(count, 1);
    // Code-OSS terminal.integrated.tabs.title defaults to ${process}: the shell executable's name.
    assert_eq!(title.as_deref(), Some("cmd"));
}

#[gpui::test]
fn dragging_the_panel_sash_keeps_terminal_focus(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
    vcx.simulate_click(tab.center(), Modifiers::none());
    vcx.run_until_parked();
    let view = wb.read_with(vcx, |wb, _| wb.terminals.active_view().unwrap().clone());
    let focused = |vcx: &mut gpui::VisualTestContext| vcx.update(|window, cx| view.focus_handle(cx).is_focused(window));
    assert!(focused(vcx));

    // Code-OSS's Sash stops the pointer event, so focus stays where it was.
    let panel = vcx.debug_bounds("panel").expect("panel should render");
    let sash = point(panel.center().x, panel.origin.y - px(2.0));
    vcx.simulate_mouse_down(sash, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(sash, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let still = focused(vcx);
    cleanup_terminals(&wb, vcx);
    assert!(still);
}

#[gpui::test]
fn kill_focuses_the_next_terminal(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    wb.update_in(vcx, |wb, window, cx| {
        wb.run_command("workbench.action.terminal.new", window, cx);
        wb.run_command("workbench.action.terminal.new", window, cx);
        // The trash button's click takes focus off the terminal before the command runs.
        wb.focus_active_editor(window, cx);
        wb.run_command("workbench.action.terminal.kill", window, cx);
    });
    vcx.run_until_parked();
    // Code-OSS killInstance: showPanel(true) focuses the active terminal when any is left.
    let focused = wb.update_in(vcx, |wb, window, cx| {
        let v = wb.terminals.active_view().unwrap();
        (wb.terminals.instance_count(), v.focus_handle(cx).is_focused(window))
    });
    cleanup_terminals(&wb, vcx);
    assert_eq!(focused, (1, true));
}

#[gpui::test]
fn killing_the_last_terminal_hides_the_panel(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    let visible = wb.update_in(vcx, |wb, window, cx| {
        wb.run_command("workbench.action.terminal.new", window, cx);
        wb.run_command("workbench.action.terminal.kill", window, cx);
        wb.layout.panel_visible
    });
    cleanup_terminals(&wb, vcx);
    // Code-OSS terminal.integrated.hideOnLastClosed defaults to true.
    assert!(!visible);
}

#[gpui::test]
fn output_reaches_screen(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
    vcx.simulate_click(tab.center(), Modifiers::none());
    vcx.run_until_parked();

    let view = wb.read_with(vcx, |wb, _| wb.terminals.active_view().unwrap().clone());
    view.update(vcx, |v, _| {
        v.instance.pty.as_ref().expect("pty should be running").write(b"echo b2-ok\r").unwrap();
    });

    let saw_output = wait_until(vcx, Duration::from_secs(5), |vcx| {
        view.read_with(vcx, |v, _| screen_text(&v.instance.screen).contains("b2-ok"))
    });
    cleanup_terminals(&wb, vcx);
    assert!(saw_output, "expected 'b2-ok' on terminal screen within 5s");
}

#[gpui::test]
fn exit_zero_closes(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
    vcx.simulate_click(tab.center(), Modifiers::none());
    vcx.run_until_parked();

    let view = wb.read_with(vcx, |wb, _| wb.terminals.active_view().unwrap().clone());
    view.update(vcx, |v, _| {
        v.instance.pty.as_ref().expect("pty should be running").write(b"exit\r").unwrap();
    });

    let closed = wait_until(vcx, Duration::from_secs(5), |vcx| {
        wb.read_with(vcx, |wb, _| wb.terminals.is_empty())
    });
    let notif_count = wb.read_with(vcx, |wb, _| wb.notifications.items.len());
    cleanup_terminals(&wb, vcx);
    assert!(closed, "exit 0 should close the terminal and empty the list");
    assert_eq!(notif_count, 0, "exit 0 must not show a notification");
}

#[gpui::test]
fn exit_nonzero_notifies_and_closes(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
    vcx.simulate_click(tab.center(), Modifiers::none());
    vcx.run_until_parked();

    // Advance past Code-OSS's 500ms ErrorLaunchThresholdDuration so exit 3 is "terminated", not "failed to launch".
    vcx.background_executor.advance_clock(Duration::from_millis(500));
    vcx.run_until_parked();

    let view = wb.read_with(vcx, |wb, _| wb.terminals.active_view().unwrap().clone());
    view.update(vcx, |v, _| {
        v.instance.pty.as_ref().expect("pty should be running").write(b"exit 3\r").unwrap();
    });

    let expected = format!(
        "The terminal process \"{} '/d', '/q', '/k'\" terminated with exit code: 3.",
        cmd_exe_path().display()
    );
    let closed = wait_until(vcx, Duration::from_secs(5), |vcx| {
        wb.read_with(vcx, |wb, _| wb.terminals.is_empty())
    });
    let (panel_visible, notif) = wb.read_with(vcx, |wb, _| {
        let n = wb.notifications.items.first().map(|n| {
            (
                n.severity,
                n.message.clone(),
                n.actions.iter().map(|a| (a.id, a.label.clone())).collect::<Vec<_>>(),
            )
        });
        (wb.layout.panel_visible, n)
    });
    cleanup_terminals(&wb, vcx);
    assert!(closed, "non-zero exit should dispose the terminal");
    assert!(!panel_visible, "disposing the last terminal should hide the panel");
    assert_eq!(
        notif,
        Some((
            crate::notifications::Severity::Error,
            expected,
            vec![("workbench.action.terminal.launchHelp", "Open Help".to_string())],
        ))
    );
}

#[gpui::test]
fn ctrl_d_then_exit_nonzero_no_notification(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
    vcx.simulate_click(tab.center(), Modifiers::none());
    vcx.run_until_parked();

    vcx.background_executor.advance_clock(Duration::from_millis(500));
    vcx.run_until_parked();

    let view = wb.read_with(vcx, |wb, _| wb.terminals.active_view().unwrap().clone());
    view.update(vcx, |v, cx| {
        v.write_bytes(b"exit 3\r", cx);
        // Simulate Ctrl+D as the last input sent to the PTY (Code-OSS terminalInstance.ts:1788).
        v.write_bytes(b"\x04", cx);
    });

    let closed = wait_until(vcx, Duration::from_secs(5), |vcx| {
        wb.read_with(vcx, |wb, _| wb.terminals.is_empty())
    });
    let notif_count = wb.read_with(vcx, |wb, _| wb.notifications.items.len());
    cleanup_terminals(&wb, vcx);
    assert!(closed, "terminal should close");
    assert_eq!(notif_count, 0, "Ctrl+D followed by non-zero exit must not show a notification");
}

#[gpui::test]
fn launch_failure_message(cx: &mut TestAppContext) {
    // 1. Missing executable path
    let bad_exe_settings = serde_json::json!({
        "terminal.integrated.defaultProfile.windows": "Missing",
        "terminal.integrated.profiles.windows": {
            "Missing": {
                "path": "C:\\nonexistent_edoctsur_dir_999\\no_such_shell.exe"
            }
        }
    });
    let (_dir1, wb1, vcx1) = setup_workbench_with_settings(cx, bad_exe_settings);
    let tab1 = vcx1.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
    vcx1.simulate_click(tab1.center(), Modifiers::none());
    vcx1.run_until_parked();
    let (count1, exit1, action1) = wb1.read_with(vcx1, |wb, _| {
        let n = wb.notifications.items.first();
        (
            wb.terminals.instance_count(),
            n.map(|n| (n.severity, n.message.clone())),
            n.and_then(|n| n.actions.first().map(|a| a.label.clone())),
        )
    });
    cleanup_terminals(&wb1, vcx1);
    assert_eq!(count1, 0, "failed launch must not leave a dead terminal");
    assert_eq!(
        exit1,
        Some((
            crate::notifications::Severity::Error,
            "The terminal process failed to launch: A native exception occurred during launch (Cannot create process, error code: 2).".to_string(),
        ))
    );
    assert_eq!(action1.as_deref(), Some("Open Help"));

    // 2. Missing cwd
    let bad_cwd = "C:\\nonexistent_edoctsur_cwd_999";
    let bad_cwd_settings = fake_cmd_settings(Some(("terminal.integrated.cwd", serde_json::json!(bad_cwd))));
    let (_dir2, wb2, vcx2) = setup_workbench_with_settings(cx, bad_cwd_settings);
    let tab2 = vcx2.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
    vcx2.simulate_click(tab2.center(), Modifiers::none());
    vcx2.run_until_parked();
    let (count2, exit2, action2) = wb2.read_with(vcx2, |wb, _| {
        let n = wb.notifications.items.first();
        (
            wb.terminals.instance_count(),
            n.map(|n| (n.severity, n.message.clone())),
            n.and_then(|n| n.actions.first().map(|a| a.label.clone())),
        )
    });
    cleanup_terminals(&wb2, vcx2);
    assert_eq!(count2, 0, "failed launch must not leave a dead terminal");
    assert_eq!(
        exit2,
        Some((
            crate::notifications::Severity::Error,
            format!("The terminal process failed to launch: Invalid starting directory \"{bad_cwd}\", review your terminal.integrated.cwd setting."),
        ))
    );
    assert_eq!(action2.as_deref(), Some("Open Help"));
}

#[test]
fn parse_exit_result_formats_code_oss_messages() {
    use super::view::parse_exit_result;

    assert_eq!(parse_exit_result(None, "cmd.exe", false), None);
    assert_eq!(parse_exit_result(Some(0), "cmd.exe", false), None);
    assert_eq!(parse_exit_result(Some(0), "cmd.exe", true), None);
    assert_eq!(
        parse_exit_result(Some(3), "cmd.exe '/d'", false).as_deref(),
        Some("The terminal process \"cmd.exe '/d'\" terminated with exit code: 3.")
    );
    assert_eq!(
        parse_exit_result(Some(3), "cmd.exe '/d'", true).as_deref(),
        Some("The terminal process \"cmd.exe '/d'\" failed to launch (exit code: 3).")
    );
}

#[test]
fn ansi_colors_from_theme() {
    let theme = load_dark_2026();
    assert_eq!(
        resolve_color(Color::Indexed(1), true, false, &theme),
        Rgba { r: 0xcd, g: 0x31, b: 0x31, a: 255 }
    );
    assert_eq!(
        resolve_color(Color::Indexed(1), true, true, &theme),
        resolve_color(Color::Indexed(9), true, false, &theme)
    );
    assert_eq!(resolve_color(Color::Indexed(16), true, false, &theme), Rgba { r: 0, g: 0, b: 0, a: 255 });
    assert_eq!(resolve_color(Color::Indexed(196), true, false, &theme), Rgba { r: 255, g: 0, b: 0, a: 255 });
    assert_eq!(resolve_color(Color::Indexed(231), true, false, &theme), Rgba { r: 255, g: 255, b: 255, a: 255 });
    assert_eq!(resolve_color(Color::Indexed(232), true, false, &theme), Rgba { r: 8, g: 8, b: 8, a: 255 });
    assert_eq!(resolve_color(Color::Indexed(255), true, false, &theme), Rgba { r: 238, g: 238, b: 238, a: 255 });
    let bg = resolve_color(Color::Default, false, false, &theme);
    let expected_bg = theme.color("terminal.background").or_else(|| theme.color("panel.background")).unwrap();
    assert_eq!(bg, expected_bg);
}

// --- Task 5 tests ---

#[gpui::test]
fn keys_go_to_shell(cx: &mut TestAppContext) {
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    let ctx_keys = wb.update_in(vcx, |wb, window, cx| wb.context_keys(window, cx));
    assert!(ctx_keys.get_bool("terminalFocus"));
    assert!(ctx_keys.get_bool("terminalHasBeenCreated"));
    assert_eq!(ctx_keys.get_bool("terminalProcessSupported"), cfg!(windows));
    assert!(!ctx_keys.get_bool("terminalTextSelected"));

    vcx.simulate_keystrokes("up");
    assert_eq!(take_writes(&view, vcx), b"\x1b[A");

    vcx.simulate_keystrokes("ctrl-c");
    assert_eq!(take_writes(&view, vcx), b"\x03");
}

#[gpui::test]
fn skip_shell_commands_run(cx: &mut TestAppContext) {
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());

    // Ctrl+Shift+P opens command palette and writes nothing
    vcx.simulate_keystrokes("ctrl-shift-p");
    assert!(wb.read_with(vcx, |wb, _| wb.quick.is_some()), "Ctrl+Shift+P should open command palette");
    assert!(take_writes(&view, vcx).is_empty(), "Ctrl+Shift+P must not write to shell");

    // Close Quick Input, refocus terminal, test Ctrl+P
    wb.update_in(vcx, |wb, window, cx| {
        wb.quick = None;
        window.focus(&view.focus_handle(cx), cx);
        cx.notify();
    });
    vcx.run_until_parked();

    vcx.simulate_keystrokes("ctrl-p");
    assert!(wb.read_with(vcx, |wb, _| wb.quick.is_some()), "Ctrl+P should open Quick Open");
    assert!(take_writes(&view, vcx).is_empty(), "Ctrl+P must not write to shell");

    // Close Quick Input, refocus terminal, test Ctrl+B (not in skip list -> goes to shell as 0x02)
    let sidebar_before = wb.update_in(vcx, |wb, window, cx| {
        wb.quick = None;
        window.focus(&view.focus_handle(cx), cx);
        cx.notify();
        wb.layout.sidebar_visible
    });
    vcx.run_until_parked();

    vcx.simulate_keystrokes("ctrl-b");
    assert_eq!(wb.read_with(vcx, |wb, _| wb.layout.sidebar_visible), sidebar_before);
    assert_eq!(take_writes(&view, vcx), b"\x02");
}

#[gpui::test]
fn commands_to_skip_shell_setting(cx: &mut TestAppContext) {
    // 1. Adding workbench.action.toggleSidebarVisibility makes Ctrl+B toggle the sidebar
    let s1 = TerminalSettings {
        commands_to_skip_shell: vec!["workbench.action.toggleSidebarVisibility".to_string()],
        ..Default::default()
    };
    let (wb1, view1, vcx1) = setup_headless_terminal(cx, s1);
    let sidebar_before = wb1.read_with(vcx1, |wb, _| wb.layout.sidebar_visible);
    vcx1.simulate_keystrokes("ctrl-b");
    assert_ne!(wb1.read_with(vcx1, |wb, _| wb.layout.sidebar_visible), sidebar_before);
    assert!(take_writes(&view1, vcx1).is_empty());

    // 2. Removing workbench.action.quickOpen sends Ctrl+P to the shell as 0x10
    let s2 = TerminalSettings {
        commands_to_skip_shell: vec!["-workbench.action.quickOpen".to_string()],
        ..Default::default()
    };
    let (wb2, view2, vcx2) = setup_headless_terminal(cx, s2);
    vcx2.simulate_keystrokes("ctrl-p");
    assert!(wb2.read_with(vcx2, |wb, _| wb.quick.is_none()), "Ctrl+P should not open Quick Open when removed from skip-shell");
    assert_eq!(take_writes(&view2, vcx2), b"\x10");
}

#[gpui::test]
fn ime_commit_sends_text_once(cx: &mut TestAppContext) {
    let (_wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    view.update_in(vcx, |v, window, cx| {
        v.replace_and_mark_text_in_range(None, "e", None, window, cx);
        assert_eq!(v.marked_text_range(window, cx), Some(0..1));
        v.replace_and_mark_text_in_range(None, "\u{ea}", None, window, cx);
        assert_eq!(v.marked_text_range(window, cx), Some(0..1));
    });
    assert!(take_writes(&view, vcx).is_empty(), "no bytes may be written during IME composition");

    view.update_in(vcx, |v, window, cx| {
        v.replace_text_in_range(None, "\u{ea}", window, cx);
        assert_eq!(v.marked_text_range(window, cx), None);
    });
    assert_eq!(take_writes(&view, vcx), "\u{ea}".as_bytes());
}

#[gpui::test]
fn copy_and_paste(cx: &mut TestAppContext) {
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    view.update(vcx, |v, cx| {
        v.instance.screen.advance(b"b2-ok");
        cx.notify();
    });
    vcx.run_until_parked();

    // Drag over "b2-ok" (cols 0..=4 on row 0)
    let start = cell_center(&view, vcx, 0, 0);
    let end = cell_center(&view, vcx, 0, 4);
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: start,
        modifiers: Modifiers::none(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseMoveEvent {
        position: end,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::none(),
    });
    vcx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: end,
        modifiers: Modifiers::none(),
        click_count: 1,
    });
    vcx.run_until_parked();

    let selected = wb.update_in(vcx, |wb, window, cx| {
        (
            wb.context_keys(window, cx).get_bool("terminalTextSelected"),
            view.read(cx).selected_text(),
        )
    });
    assert_eq!(selected, (true, "b2-ok".to_string()));

    // Ctrl+C copies, clears selection, writes nothing
    vcx.simulate_keystrokes("ctrl-c");
    assert_eq!(vcx.read_from_clipboard().and_then(|c| c.text()), Some("b2-ok".into()));
    assert!(!view.read_with(vcx, |v, _| v.has_selection()));
    assert!(take_writes(&view, vcx).is_empty());

    // Ctrl+V pastes through encode_paste with bracketed mode
    view.update(vcx, |v, _| v.instance.screen.advance(b"\x1b[?2004h"));
    vcx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("line1\nline2".into())));
    vcx.simulate_keystrokes("ctrl-v");
    assert_eq!(take_writes(&view, vcx), b"\x1b[200~line1\rline2\x1b[201~");
}

#[gpui::test]
fn right_click_copy_paste(cx: &mut TestAppContext) {
    let (_wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    view.update(vcx, |v, cx| {
        v.instance.screen.advance(b"hello");
        cx.notify();
    });
    vcx.run_until_parked();

    // Select "hello" by dragging cols 0..=4
    let start = cell_center(&view, vcx, 0, 0);
    let end = cell_center(&view, vcx, 0, 4);
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: start,
        modifiers: Modifiers::none(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseMoveEvent {
        position: end,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::none(),
    });
    vcx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: end,
        modifiers: Modifiers::none(),
        click_count: 1,
    });
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.selected_text()), "hello");

    // Right-click with selection copies and clears it
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Right,
        position: start,
        modifiers: Modifiers::none(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.run_until_parked();
    assert_eq!(vcx.read_from_clipboard().and_then(|c| c.text()), Some("hello".into()));
    assert!(!view.read_with(vcx, |v, _| v.has_selection()));
    assert!(take_writes(&view, vcx).is_empty());

    // Right-click without selection pastes
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Right,
        position: start,
        modifiers: Modifiers::none(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.run_until_parked();
    assert_eq!(take_writes(&view, vcx), b"hello");
}

#[gpui::test]
fn double_click_selects_word(cx: &mut TestAppContext) {
    let (_wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    view.update(vcx, |v, cx| {
        v.instance.screen.advance(b"foo(bar)");
        cx.notify();
    });
    vcx.run_until_parked();

    // Double-click on 'a' in "bar" (col 5)
    let pos = cell_center(&view, vcx, 0, 5);
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: pos,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.selected_text()), "bar");
}

#[gpui::test]
fn wheel_scrolls_scrollback(cx: &mut TestAppContext) {
    let (_wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    // Feed 50 lines so scrollback is populated regardless of viewport row count
    view.update(vcx, |v, cx| {
        for i in 1..=50 {
            v.instance.screen.advance(format!("line-{i}\r\n").as_bytes());
        }
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |v, _| v.instance.screen.scrollback_len()) > 0);
    assert_eq!(view.read_with(vcx, |v, _| v.scroll_offset), 0);

    let pos = cell_center(&view, vcx, 1, 1);
    vcx.simulate_event(ScrollEvent {
        position: pos,
        delta: ScrollDelta::Lines(point(0.0, 3.0)),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.scroll_offset), 3);

    // Typing a key scrolls back to the bottom
    vcx.simulate_keystrokes("up");
    assert_eq!(view.read_with(vcx, |v, _| v.scroll_offset), 0);
}

#[gpui::test]
fn wheel_in_alt_screen_sends_arrows(cx: &mut TestAppContext) {
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    view.update(vcx, |v, cx| {
        v.instance.screen.advance(b"\x1b[?1049h");
        cx.notify();
    });
    vcx.run_until_parked();

    let alt = wb.update_in(vcx, |wb, window, cx| wb.context_keys(window, cx).get_bool("terminalAltBufferActive"));
    assert!(alt);

    let pos = cell_center(&view, vcx, 1, 1);
    vcx.simulate_event(ScrollEvent {
        position: pos,
        delta: ScrollDelta::Lines(point(0.0, -3.0)),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    vcx.run_until_parked();
    // xterm.js sends one arrow per wheel event, however many lines it is worth.
    assert_eq!(take_writes(&view, vcx), b"\x1b[B");

    // With application cursor mode on, wheel down sends ESCOB
    view.update(vcx, |v, _| v.instance.screen.advance(b"\x1b[?1h"));
    vcx.simulate_event(ScrollEvent {
        position: pos,
        delta: ScrollDelta::Lines(point(0.0, -3.0)),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    vcx.run_until_parked();
    assert_eq!(take_writes(&view, vcx), b"\x1bOB");
}

#[gpui::test]
fn typed_text_goes_to_shell_once(cx: &mut TestAppContext) {
    let (_wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    vcx.simulate_keystrokes("l s space shift-a");
    assert_eq!(take_writes(&view, vcx), b"ls A");

    // AltGr arrives as ctrl+alt: the key press itself must send nothing, the character comes as text.
    let mut keystroke = gpui::Keystroke::parse("ctrl-alt-q").unwrap();
    keystroke.key_char = Some("@".into());
    vcx.simulate_event(gpui::KeyDownEvent { keystroke, is_held: false, prefer_character_input: true });
    assert!(take_writes(&view, vcx).is_empty());
}

#[gpui::test]
fn user_keybindings_follow_skip_set(cx: &mut TestAppContext) {
    let (user, errors) = crate::keybindings::parse(
        r#"[
            { "key": "ctrl+p", "command": "-workbench.action.quickOpen" },
            { "key": "ctrl+e", "command": "workbench.action.toggleSidebarVisibility" },
            { "key": "ctrl+b", "command": "workbench.action.showCommands" }
        ]"#,
    );
    assert!(errors.is_empty(), "{errors:?}");
    cx.update(|cx| cx.set_global(crate::keymap::Keymap::new(user)));
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    let sidebar = wb.read_with(vcx, |wb, _| wb.layout.sidebar_visible);

    // A removed default and a binding to a command outside the skip set both reach the shell.
    vcx.simulate_keystrokes("ctrl-p ctrl-e");
    assert_eq!(take_writes(&view, vcx), b"\x10\x05");
    assert_eq!(wb.read_with(vcx, |wb, _| wb.layout.sidebar_visible), sidebar);

    vcx.simulate_keystrokes("ctrl-b");
    assert!(wb.read_with(vcx, |wb, _| wb.quick.is_some()));
    assert!(take_writes(&view, vcx).is_empty());
}

#[gpui::test]
fn ctrl_shift_letter_runs_workbench_binding(cx: &mut TestAppContext) {
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    wb.update(vcx, |wb, _| wb.layout.sidebar_visible = false);
    vcx.simulate_keystrokes("ctrl-shift-e");
    assert!(wb.read_with(vcx, |wb, _| wb.layout.sidebar_visible));
    assert!(take_writes(&view, vcx).is_empty());
}

#[gpui::test]
fn hiding_the_panel_returns_the_keyboard(cx: &mut TestAppContext) {
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    vcx.simulate_keystrokes("ctrl-j");
    assert!(!wb.read_with(vcx, |wb, _| wb.layout.panel_visible));
    vcx.simulate_keystrokes("ctrl-j");
    assert!(wb.read_with(vcx, |wb, _| wb.layout.panel_visible), "Ctrl+J must still work after the panel hid");
    assert!(take_writes(&view, vcx).is_empty());
}

const COMMAND_TITLES: &[(&str, &str)] = &[
    ("new", "Create New Terminal"),
    ("kill", "Kill the Active Terminal Instance"),
    ("focus", "Focus Terminal"),
    ("focusNext", "Focus Next Terminal Group"),
    ("focusPrevious", "Focus Previous Terminal Group"),
    ("copySelection", "Copy Selection"),
    ("copyAndClearSelection", "Copy and Clear Selection"),
    ("paste", "Paste into Active Terminal"),
    ("selectAll", "Select All"),
    ("clear", "Clear"),
    ("scrollUp", "Scroll Up (Line)"),
    ("scrollDown", "Scroll Down (Line)"),
    ("scrollUpPage", "Scroll Up (Page)"),
    ("scrollDownPage", "Scroll Down (Page)"),
    ("scrollToTop", "Scroll to Top"),
    ("scrollToBottom", "Scroll to Bottom"),
];

#[test]
fn commands_registered() {
    let find = |id: &str| crate::commands::COMMANDS.iter().find(|c| c.id == id).unwrap_or_else(|| panic!("missing {id}"));
    let toggle = find("workbench.action.terminal.toggleTerminal");
    assert_eq!((toggle.title, toggle.category), ("Toggle Terminal", Some("View")));
    for (name, title) in COMMAND_TITLES {
        let c = find(&format!("workbench.action.terminal.{name}"));
        assert_eq!((c.title, c.category), (*title, Some("Terminal")), "{name}");
    }
}

#[test]
fn default_keys() {
    let km = crate::keymap::Keymap::default();
    let ctx = |focus: bool, selected: bool, alt: bool| {
        let mut c = crate::when::ContextKeys::new();
        c.set_bool("terminalFocus", focus);
        c.set_bool("terminalTextSelected", selected);
        c.set_bool("terminalAltBufferActive", alt);
        c
    };
    let term = |keys: &str, c: &crate::when::ContextKeys| {
        km.command_for(keys, c).and_then(|id| id.strip_prefix("workbench.action.terminal.")).map(str::to_string)
    };
    let nowhere = ctx(false, false, false);
    assert_eq!(term("ctrl-`", &nowhere).as_deref(), Some("toggleTerminal"));
    assert_eq!(term("ctrl-shift-`", &nowhere).as_deref(), Some("new"));

    let selected = ctx(true, true, false);
    assert_eq!(term("ctrl-c", &selected).as_deref(), Some("copyAndClearSelection"));
    assert_eq!(term("ctrl-shift-c", &selected).as_deref(), Some("copySelection"));
    let focused = ctx(true, false, false);
    assert_eq!(km.command_for("ctrl-c", &focused), Some("editor.action.clipboardCopyAction"));
    assert_eq!(term("ctrl-shift-c", &focused), None);

    for (keys, cmd) in [("ctrl-v", "paste"), ("ctrl-shift-v", "paste"), ("ctrl-pagedown", "focusNext"), ("ctrl-pageup", "focusPrevious")] {
        assert_eq!(term(keys, &focused).as_deref(), Some(cmd), "{keys}");
        assert_eq!(term(keys, &nowhere), None, "{keys} without terminal focus");
    }
    for (keys, cmd) in [
        ("ctrl-alt-pageup", "scrollUp"),
        ("ctrl-alt-pagedown", "scrollDown"),
        ("shift-pageup", "scrollUpPage"),
        ("shift-pagedown", "scrollDownPage"),
        ("ctrl-home", "scrollToTop"),
        ("ctrl-end", "scrollToBottom"),
    ] {
        assert_eq!(term(keys, &focused).as_deref(), Some(cmd), "{keys}");
        assert_eq!(term(keys, &ctx(true, false, true)), None, "{keys} in the alt buffer");
        assert_eq!(term(keys, &nowhere), None, "{keys} without terminal focus");
    }
    // Outside the terminal the editor keeps its keys.
    assert_eq!(km.command_for("ctrl-v", &nowhere), Some("editor.action.clipboardPasteAction"));
    assert_eq!(crate::keymap::default_command_for("ctrl-home"), Some("cursorTop"));

    // Removing the terminal binding falls back to the editor's one.
    let (user, errors) = crate::keybindings::parse(
        r#"[
            { "key": "ctrl+v", "command": "-workbench.action.terminal.paste" },
            { "key": "ctrl+shift+v", "command": "-workbench.action.terminal.paste" }
        ]"#,
    );
    assert!(errors.is_empty(), "{errors:?}");
    let km = crate::keymap::Keymap::new(user);
    assert_eq!(km.command_for("ctrl-v", &focused), Some("editor.action.clipboardPasteAction"));
    assert!(!km.is_default_removed("ctrl-v", &focused));
    assert!(km.is_default_removed("ctrl-shift-v", &focused));
}

fn panel_state(wb: &Entity<Workbench>, vcx: &mut VisualTestContext) -> (bool, usize, usize, bool) {
    wb.update_in(vcx, |wb, window, cx| {
        (
            wb.layout.panel_visible,
            wb.panel_tab,
            wb.terminals.instance_count(),
            wb.context_keys(window, cx).get_bool("terminalFocus"),
        )
    })
}

#[gpui::test]
fn toggle_terminal(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    wb.update_in(vcx, |wb, window, cx| {
        wb.run_command("workbench.action.togglePanel", window, cx);
        window.focus(&wb.focus_handle(cx), cx);
    });
    vcx.run_until_parked();

    vcx.simulate_keystrokes("ctrl-`");
    vcx.run_until_parked();
    let opened = panel_state(&wb, vcx);
    vcx.simulate_keystrokes("ctrl-`");
    vcx.run_until_parked();
    let hidden = panel_state(&wb, vcx);
    vcx.simulate_keystrokes("ctrl-`");
    vcx.run_until_parked();
    let reopened = panel_state(&wb, vcx);
    cleanup_terminals(&wb, vcx);

    assert_eq!(opened, (true, 3, 1, true));
    assert_eq!((hidden.0, hidden.3), (false, false));
    assert_eq!(reopened, (true, 3, 1, true), "reopening reuses the terminal");
}

#[gpui::test]
fn tabs_list_shows_at_two(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    let active = |vcx: &mut VisualTestContext| wb.read_with(vcx, |wb, _| (wb.terminals.group_count(), wb.terminals.active_group));

    vcx.simulate_keystrokes("ctrl-shift-`");
    vcx.run_until_parked();
    let one = (active(vcx), vcx.debug_bounds("terminal-tabs").is_some());

    vcx.simulate_keystrokes("ctrl-shift-`");
    vcx.run_until_parked();
    let two = active(vcx);
    let list = vcx.debug_bounds("terminal-tabs");
    let view = vcx.debug_bounds("terminal-view");
    let row0 = vcx.debug_bounds("terminal-tab:0");
    let row1 = vcx.debug_bounds("terminal-tab:1");
    let highlighted = vcx.debug_bounds("terminal-tab-active");

    if let Some(row0) = row0 {
        vcx.simulate_click(row0.center(), Modifiers::none());
        vcx.run_until_parked();
    }
    let clicked = (active(vcx), panel_state(&wb, vcx).3);

    vcx.simulate_keystrokes("ctrl-pagedown");
    let next = active(vcx).1;
    vcx.simulate_keystrokes("ctrl-pageup");
    let previous = active(vcx).1;

    let ids = wb.read_with(vcx, |wb, cx| wb.terminals.all_views().map(|v| v.read(cx).instance.id).collect::<Vec<_>>());
    if let Some(row1) = row1 {
        vcx.simulate_mouse_move(row1.center(), None, Modifiers::none());
        vcx.run_until_parked();
    }
    if let Some(trash) = vcx.debug_bounds("terminal-tab-kill:1") {
        vcx.simulate_click(trash.center(), Modifiers::none());
        vcx.run_until_parked();
    }
    let left = wb.read_with(vcx, |wb, cx| wb.terminals.all_views().map(|v| v.read(cx).instance.id).collect::<Vec<_>>());
    let list_after = vcx.debug_bounds("terminal-tabs").is_some();
    cleanup_terminals(&wb, vcx);

    assert_eq!(one, ((1, 0), false), "one terminal: no tabs list");
    assert_eq!(two, (2, 1));
    let (list, view) = (list.expect("tabs list"), view.expect("terminal view"));
    assert_eq!(f32::from(list.size.width), 120.0);
    assert!(list.origin.x >= view.right(), "the list is right of the terminal");
    let (row0, row1) = (row0.expect("row 0"), row1.expect("row 1"));
    assert_eq!((f32::from(row0.size.height), f32::from(row1.size.height)), (22.0, 22.0));
    assert_eq!(highlighted.expect("active row").origin, row1.origin);
    assert_eq!(clicked, ((2, 0), true), "clicking a row activates and focuses it");
    assert_eq!((next, previous), (1, 0));
    assert_eq!(left, vec![ids[0]], "the trash icon kills its own row");
    assert!(!list_after);
}

#[gpui::test]
fn panel_title_actions_create_and_kill(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    assert!(vcx.debug_bounds("panel-action:New Terminal").is_none(), "only on the Terminal tab");
    let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
    vcx.simulate_click(tab.center(), Modifiers::none());
    vcx.run_until_parked();
    let count = |vcx: &mut VisualTestContext| wb.read_with(vcx, |wb, _| wb.terminals.instance_count());

    // 1 group: header shows Kill Terminal; killing the only terminal hides the panel.
    let kill = vcx.debug_bounds("panel-action:Kill Terminal").expect("1 group shows Kill Terminal");
    vcx.simulate_click(kill.center(), Modifiers::none());
    vcx.run_until_parked();
    let after_kill = count(vcx);

    // Reopen and click New Terminal to create a second group.
    wb.update_in(vcx, |wb, window, cx| wb.focus_terminal(window, cx));
    vcx.run_until_parked();
    let add = vcx.debug_bounds("panel-action:New Terminal").expect("New Terminal action");
    vcx.simulate_click(add.center(), Modifiers::none());
    vcx.run_until_parked();
    let added = count(vcx);
    cleanup_terminals(&wb, vcx);
    assert_eq!((after_kill, added), (0, 2));
}

#[gpui::test]
fn title_ignores_shell_title_sequences(cx: &mut TestAppContext) {
    let (_wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    assert_eq!(view.read_with(vcx, |v, _| v.title().to_string()), "Test");
    // Code-OSS shows ${sequence} only when tabs.title asks for it; the default is ${process}.
    view.update(vcx, |v, _| v.instance.screen.advance(b"\x1b]0;vim\x07"));
    assert_eq!(view.read_with(vcx, |v, _| v.title().to_string()), "Test");
}

#[gpui::test]
fn buffer_commands(cx: &mut TestAppContext) {
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    view.update(vcx, |v, cx| {
        for i in 1..=100 {
            v.instance.screen.advance(format!("line-{i}\r\n").as_bytes());
        }
        v.instance.screen.advance(b"prompt>");
        cx.notify();
    });
    vcx.run_until_parked();
    let (max, rows) = view.read_with(vcx, |v, _| (v.instance.screen.scrollback_len(), v.instance.screen.rows() as usize));
    let offset = |vcx: &mut VisualTestContext| view.read_with(vcx, |v, _| v.scroll_offset);

    for (keys, want) in [
        ("ctrl-alt-pageup", 1),
        ("ctrl-alt-pagedown", 0),
        ("shift-pageup", rows - 1),
        ("shift-pagedown", 0),
        ("ctrl-home", max),
        ("ctrl-end", 0),
    ] {
        vcx.simulate_keystrokes(keys);
        assert_eq!(offset(vcx), want, "{keys}");
    }
    assert!(take_writes(&view, vcx).is_empty());

    let run = |id: &str, vcx: &mut VisualTestContext| {
        wb.update_in(vcx, |wb, window, cx| assert!(wb.run_command(id, window, cx), "{id}"));
    };
    run("workbench.action.terminal.selectAll", vcx);
    vcx.simulate_keystrokes("ctrl-shift-c");
    let copied = vcx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
    assert!(copied.trim_start().starts_with("line-1\n") && copied.ends_with("prompt>"), "{copied:?}");
    assert!(view.read_with(vcx, |v, _| v.has_selection()), "Copy Selection keeps the selection");

    run("workbench.action.terminal.clear", vcx);
    view.read_with(vcx, |v, _| {
        assert_eq!(v.instance.screen.scrollback_len(), 0);
        assert_eq!(v.instance.screen.cursor(), (7, 0));
        assert_eq!(screen_text(&v.instance.screen).trim_end(), "prompt>");
        assert!(!v.has_selection());
    });
}

#[gpui::test]
fn mouse_tracking_sgr_drag_wheel_and_shift_selection(cx: &mut TestAppContext) {
    let (_wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    view.update(vcx, |v, cx| {
        for i in 0..30 {
            v.instance.screen.advance(format!("row-{i} hello world\r\n").as_bytes());
        }
        // Enable DRAG (1002) + SGR (1006) mouse tracking.
        v.instance.screen.advance(b"\x1b[?1002;1006h");
        cx.notify();
    });
    vcx.run_until_parked();

    let p1 = cell_center(&view, vcx, 1, 2); // 1-based col 3, row 2
    let p2 = cell_center(&view, vcx, 1, 5); // 1-based col 6, row 2

    // Left down, drag within same cell (deduped), drag to p2, release.
    vcx.simulate_event(MouseDownEvent {
        position: p1,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseMoveEvent {
        position: p1,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::none(),
    });
    vcx.simulate_event(MouseMoveEvent {
        position: p1,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::none(),
    });
    vcx.simulate_event(MouseMoveEvent {
        position: p2,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::none(),
    });
    vcx.simulate_event(MouseUpEvent {
        position: p2,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
    });
    assert_eq!(
        String::from_utf8(take_writes(&view, vcx)).unwrap(),
        "\x1b[<0;3;2M\x1b[<32;3;2M\x1b[<32;6;2M\x1b[<0;6;2m"
    );
    assert!(!view.read_with(vcx, |v, _| v.has_selection()));

    // Wheel up sends one SGR report and does not locally scroll.
    vcx.simulate_event(ScrollEvent {
        position: p1,
        delta: ScrollDelta::Lines(point(0.0, 3.0)),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    assert_eq!(String::from_utf8(take_writes(&view, vcx)).unwrap(), "\x1b[<64;3;2M");
    assert_eq!(view.read_with(vcx, |v, _| v.scroll_offset), 0);

    // Shift+wheel sends nothing and does not scroll.
    vcx.simulate_event(ScrollEvent {
        position: p1,
        delta: ScrollDelta::Lines(point(0.0, 3.0)),
        modifiers: Modifiers::shift(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    assert!(take_writes(&view, vcx).is_empty());
    assert_eq!(view.read_with(vcx, |v, _| v.scroll_offset), 0);

    // Shift+click/drag forces local selection and sends no mouse report.
    vcx.simulate_event(MouseDownEvent {
        position: p1,
        modifiers: Modifiers::shift(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseMoveEvent {
        position: p2,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::shift(),
    });
    vcx.simulate_event(MouseUpEvent {
        position: p2,
        modifiers: Modifiers::shift(),
        button: MouseButton::Left,
        click_count: 1,
    });
    assert!(take_writes(&view, vcx).is_empty());
    assert!(view.read_with(vcx, |v, _| v.has_selection()));

    // Right-click with an existing selection keeps local CopyPaste behavior instead of reporting.
    vcx.simulate_event(MouseDownEvent {
        position: p1,
        modifiers: Modifiers::none(),
        button: MouseButton::Right,
        click_count: 1,
        first_mouse: false,
    });
    assert!(take_writes(&view, vcx).is_empty());
    assert!(!view.read_with(vcx, |v, _| v.has_selection()));
}

#[test]
fn cursor_blink_state_timing_idle_and_focus() {
    use super::view::{CURSOR_BLINK_IDLE_TIMEOUT, CURSOR_BLINK_INTERVAL, CursorBlinkState};

    let t0 = Instant::now();
    let mut blink = CursorBlinkState::new(t0);
    // Unfocused: solid (visible).
    assert!(blink.is_visible(t0 + Duration::from_millis(700), true));
    assert_eq!(blink.next_toggle(t0 + Duration::from_millis(700), true), None);

    // Focus resumes: visible for 600ms, first hide at 600ms, visible again at 1200ms.
    let t1 = t0 + Duration::from_millis(1000);
    blink.set_focused(true, t1);
    assert!(blink.is_visible(t1, true));
    assert!(blink.is_visible(t1 + Duration::from_millis(599), true));
    assert!(!blink.is_visible(t1 + CURSOR_BLINK_INTERVAL, true));
    assert!(blink.is_visible(t1 + CURSOR_BLINK_INTERVAL * 2, true));

    // Restart during hidden phase immediately shows and delays next hide by 600ms.
    let t2 = t1 + Duration::from_millis(650);
    blink.restart(t2);
    assert!(blink.is_visible(t2, true));
    assert!(blink.is_visible(t2 + Duration::from_millis(599), true));
    assert!(!blink.is_visible(t2 + CURSOR_BLINK_INTERVAL, true));

    // After 5 minutes idle: stops blinking with cursor shown until next restart.
    let idle = t2 + CURSOR_BLINK_IDLE_TIMEOUT + Duration::from_millis(600);
    assert!(blink.is_visible(idle, true));
    assert_eq!(blink.next_toggle(idle, true), None);

    blink.restart(idle);
    assert!(blink.is_visible(idle, true));
    assert!(!blink.is_visible(idle + CURSOR_BLINK_INTERVAL, true));

    // Blur pauses with cursor solid.
    blink.set_focused(false, idle + Duration::from_millis(700));
    assert!(blink.is_visible(idle + Duration::from_millis(700), true));

    // Disabled setting is always visible.
    blink.set_focused(true, idle + Duration::from_millis(800));
    assert!(blink.is_visible(idle + Duration::from_millis(1500), false));
}

#[gpui::test]
fn cursor_blink_decscusr_overrides_setting(cx: &mut TestAppContext) {
    let (_wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    assert!(!view.read_with(vcx, |v, _| v.effective_cursor_blinking()));

    // CSI 1 SP q enables blinking even when terminal.integrated.cursorBlinking is false.
    view.update(vcx, |v, cx| {
        v.apply_pty_events(vec![b"\x1b[1 q".to_vec()], None, cx);
    });
    assert!(view.read_with(vcx, |v, _| v.effective_cursor_blinking()));

    // CSI 2 SP q forces steady even when setting is true.
    view.update(vcx, |v, cx| {
        v.settings.cursor_blinking = true;
        v.apply_pty_events(vec![b"\x1b[2 q".to_vec()], None, cx);
    });
    assert!(!view.read_with(vcx, |v, _| v.effective_cursor_blinking()));

    // CSI 0 SP q resets to setting (now true).
    view.update(vcx, |v, cx| {
        v.apply_pty_events(vec![b"\x1b[0 q".to_vec()], None, cx);
    });
    assert!(view.read_with(vcx, |v, _| v.effective_cursor_blinking()));
}

#[test]
fn minimum_contrast_ratio_wcag_adjustment_and_exclusions() {
    use super::element::{
        MINIMUM_CONTRAST_RATIO, contrast_ratio, ensure_contrast_ratio, is_contrast_excluded,
        relative_luminance,
    };

    let dark_bg = Rgba { r: 30, g: 30, b: 30, a: 255 };
    let white = Rgba { r: 255, g: 255, b: 255, a: 255 };
    // Already meets 4.5 -> None.
    assert_eq!(ensure_contrast_ratio(dark_bg, white, MINIMUM_CONTRAST_RATIO), None);

    // Dark fg on dark bg: lightening meets 4.5.
    let low_fg = Rgba { r: 60, g: 60, b: 60, a: 255 };
    let adj = ensure_contrast_ratio(dark_bg, low_fg, MINIMUM_CONTRAST_RATIO).unwrap();
    assert!(
        contrast_ratio(relative_luminance(dark_bg), relative_luminance(adj)) >= MINIMUM_CONTRAST_RATIO
    );

    // Light fg on light bg: darkening meets 4.5.
    let light_bg = Rgba { r: 245, g: 245, b: 245, a: 255 };
    let light_fg = Rgba { r: 200, g: 200, b: 200, a: 255 };
    let adj_light = ensure_contrast_ratio(light_bg, light_fg, MINIMUM_CONTRAST_RATIO).unwrap();
    assert!(
        contrast_ratio(relative_luminance(light_bg), relative_luminance(adj_light)) >= MINIMUM_CONTRAST_RATIO
    );

    // Dim text uses ratio / 2.0 (2.25).
    let dim_fg = Rgba { r: 95, g: 95, b: 95, a: 255 };
    assert!(ensure_contrast_ratio(dark_bg, dim_fg, MINIMUM_CONTRAST_RATIO).is_some());
    assert_eq!(ensure_contrast_ratio(dark_bg, dim_fg, MINIMUM_CONTRAST_RATIO / 2.0), None);

    // Powerline and box-drawing glyphs are excluded.
    assert!(is_contrast_excluded('\u{E0B0}'));
    assert!(is_contrast_excluded('\u{2500}'));
    assert!(is_contrast_excluded('\u{2588}'));
    assert!(!is_contrast_excluded('A'));
}

#[gpui::test]
fn selection_shifts_clamps_and_clears_on_scrollback_trim_and_alt_screen(cx: &mut TestAppContext) {
    let settings = TerminalSettings { scrollback: 5, ..TerminalSettings::default() };
    let (_wb, view, vcx) = setup_headless_terminal(cx, settings);
    // Fill viewport + full scrollback (24 rows + 5 scrollback = 29 lines).
    view.update(vcx, |v, cx| {
        let mut buf = Vec::new();
        for i in 0..29 {
            buf.extend_from_slice(format!("line-{i}\r\n").as_bytes());
        }
        v.apply_pty_events(vec![buf], None, cx);
        v.selection = Some(((2, 1), (4, 5)));
    });

    // 1 line trims off top -> selection shifts up by 1.
    view.update(vcx, |v, cx| {
        v.apply_pty_events(vec![b"extra-1\r\n".to_vec()], None, cx);
    });
    assert_eq!(view.read_with(vcx, |v, _| v.selection), Some(((1, 1), (3, 5))));

    // 2 lines trim off top -> start goes above 0, clamped to (0, 0); end shifts to (1, 5).
    view.update(vcx, |v, cx| {
        v.apply_pty_events(vec![b"extra-2\r\nextra-3\r\n".to_vec()], None, cx);
    });
    assert_eq!(view.read_with(vcx, |v, _| v.selection), Some(((0, 0), (1, 5))));

    // 2 more lines trim off top -> end goes above 0, selection cleared.
    view.update(vcx, |v, cx| {
        v.apply_pty_events(vec![b"extra-4\r\nextra-5\r\n".to_vec()], None, cx);
    });
    assert_eq!(view.read_with(vcx, |v, _| v.selection), None);

    // Entering and leaving alternate screen clears selection.
    view.update(vcx, |v, cx| {
        v.selection = Some(((0, 0), (1, 3)));
        v.apply_pty_events(vec![b"\x1b[?1049h".to_vec()], None, cx);
    });
    assert_eq!(view.read_with(vcx, |v, _| v.selection), None);

    view.update(vcx, |v, cx| {
        v.selection = Some(((0, 0), (1, 3)));
        v.apply_pty_events(vec![b"\x1b[?1049l".to_vec()], None, cx);
    });
    assert_eq!(view.read_with(vcx, |v, _| v.selection), None);
}

// --- B3 panel header, splits, dropdown, tabs list & maximize tests ---

#[gpui::test]
fn header_states_and_maximize_match_code_oss(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    // Non-terminal tab still has Maximize Panel and Hide Panel.
    assert!(vcx.debug_bounds("panel-action:Maximize Panel").is_some());
    assert!(vcx.debug_bounds("panel-action:Hide Panel").is_some());

    // Switch to Terminal tab (creates 1 group).
    let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab");
    vcx.simulate_click(tab.center(), Modifiers::none());
    vcx.run_until_parked();

    // 1 group (single terminal): label + New + Launch Profile + Split + Kill + More + Maximize + Hide.
    assert!(vcx.debug_bounds("panel-action:terminal-label").is_some());
    assert!(vcx.debug_bounds("panel-action:New Terminal").is_some());
    assert!(vcx.debug_bounds("panel-action:Launch Profile...").is_some());
    assert!(vcx.debug_bounds("panel-action:Split Terminal").is_some());
    assert!(vcx.debug_bounds("panel-action:Kill Terminal").is_some());
    assert!(vcx.debug_bounds("panel-action:More Actions...").is_some());
    assert!(vcx.debug_bounds("panel-action:Maximize Panel").is_some());
    assert!(vcx.debug_bounds("panel-action:Hide Panel").is_some());

    // 1 group with split panes: still 1 group, so inline actions stay visible.
    wb.update_in(vcx, |wb, window, cx| {
        wb.run_command("workbench.action.terminal.split", window, cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("panel-action:terminal-label").is_some());
    assert!(vcx.debug_bounds("panel-action:Split Terminal").is_some());
    assert!(vcx.debug_bounds("panel-action:Kill Terminal").is_some());

    // 2 groups (tabs list shown, not narrow): only [+ dropdown] and [...] (plus panel's Maximize/Hide).
    wb.update_in(vcx, |wb, window, cx| {
        wb.run_command("workbench.action.terminal.new", window, cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("panel-action:terminal-label").is_none());
    assert!(vcx.debug_bounds("panel-action:Split Terminal").is_none());
    assert!(vcx.debug_bounds("panel-action:Kill Terminal").is_none());
    assert!(vcx.debug_bounds("panel-action:New Terminal").is_some());
    assert!(vcx.debug_bounds("panel-action:More Actions...").is_some());

    // Narrow tabs list (width < 63): label, Split, and Kill come back.
    wb.update(vcx, |wb, cx| {
        wb.terminals.set_tabs_width(46.0);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("panel-action:terminal-label").is_some());
    assert!(vcx.debug_bounds("panel-action:Split Terminal").is_some());
    assert!(vcx.debug_bounds("panel-action:Kill Terminal").is_some());

    // Maximize Panel takes editor area height; Restore Panel returns to previous height.
    let height_before = f32::from(vcx.debug_bounds("panel").expect("panel").size.height);
    let max_btn = vcx.debug_bounds("panel-action:Maximize Panel").expect("Maximize Panel");
    vcx.simulate_click(max_btn.center(), Modifiers::none());
    vcx.run_until_parked();
    let height_max = f32::from(vcx.debug_bounds("panel").expect("panel").size.height);
    assert!(height_max > height_before, "maximized panel ({height_max}) must be taller than {height_before}");
    let restore_btn = vcx.debug_bounds("panel-action:Restore Panel").expect("Restore Panel when maximized");
    vcx.simulate_click(restore_btn.center(), Modifiers::none());
    vcx.run_until_parked();
    let height_restored = f32::from(vcx.debug_bounds("panel").expect("panel").size.height);
    assert!((height_restored - height_before).abs() < 0.5, "restore must return to previous height");

    // Hide Panel hides the panel.
    let hide_btn = vcx.debug_bounds("panel-action:Hide Panel").expect("Hide Panel");
    vcx.simulate_click(hide_btn.center(), Modifiers::none());
    vcx.run_until_parked();
    assert!(!wb.read_with(vcx, |wb, _| wb.layout.panel_visible));

    cleanup_terminals(&wb, vcx);
}

#[gpui::test]
fn dropdown_items_and_overflow_order(cx: &mut TestAppContext) {
    use crate::context_menu::MenuEntry;
    use crate::panel::{build_terminal_dropdown_entries, build_terminal_overflow_entries};
    use edoctsur_terminal::Profile;

    let profiles = vec![
        Profile { name: "PowerShell".into(), path: PathBuf::from("pwsh.exe"), args: vec![], env: vec![], icon: "terminal-powershell".into(), auto_detected: false },
        Profile { name: "Git Bash".into(), path: PathBuf::from("bash.exe"), args: vec![], env: vec![], icon: "terminal-git-bash".into(), auto_detected: false },
        Profile { name: "Command Prompt".into(), path: PathBuf::from("cmd.exe"), args: vec![], env: vec![], icon: "terminal-cmd".into(), auto_detected: false },
        Profile { name: "Windows PowerShell".into(), path: PathBuf::from("powershell.exe"), args: vec![], env: vec![], icon: "terminal-powershell".into(), auto_detected: true },
    ];
    let entries = cx.update(|cx| build_terminal_dropdown_entries(&profiles, Some("Git Bash"), cx));
    let labels: Vec<&str> = entries
        .iter()
        .map(|e| match e {
            MenuEntry::Action { label, .. } | MenuEntry::Toggle { label, .. } => label.as_str(),
            MenuEntry::Submenu { label, .. } => label.as_str(),
            MenuEntry::Separator => "---",
        })
        .collect();
    assert_eq!(
        labels,
        vec![
            "New Terminal",
            "New Terminal Window",
            "Split Terminal",
            "---",
            "PowerShell",
            "Git Bash (Default)",
            "Command Prompt",
            "Split Terminal with Profile",
            "---",
            "Configure Terminal Settings",
            "Select Default Profile",
            "---",
            "Run Task...",
            "Configure Tasks...",
        ]
    );
    let MenuEntry::Action { keys: new_win_keys, .. } = &entries[1] else {
        panic!("expected New Terminal Window action");
    };
    assert_eq!(new_win_keys.as_deref(), Some("Ctrl+Shift+Alt+`"));
    let MenuEntry::Submenu { entries: sub, .. } = &entries[7] else {
        panic!("expected Split Terminal with Profile submenu");
    };
    let sub_labels: Vec<&str> = sub
        .iter()
        .filter_map(|e| match e {
            MenuEntry::Action { label, .. } => Some(label.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(sub_labels, vec!["PowerShell", "Git Bash (Default)", "Command Prompt"]);

    let overflow = cx.update(|cx| build_terminal_overflow_entries(cx, false));
    let overflow_labels: Vec<&str> = overflow
        .iter()
        .filter_map(|e| match e {
            MenuEntry::Action { label, .. } => Some(label.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        overflow_labels,
        vec![
            "Scroll to Previous Command",
            "Scroll to Next Command",
            "Clear Terminal",
            "Run Active File",
            "Run Selected Text",
            "Start Dictation",
            "Go to Recent Directory...",
            "Run Recent Command...",
        ]
    );

    // Each row shows its keybinding.
    let keys = |entries: &[MenuEntry]| -> Vec<Option<String>> {
        entries
            .iter()
            .filter_map(|e| match e {
                MenuEntry::Action { keys, .. } => Some(keys.clone()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        keys(&entries)[..3],
        [
            Some("Ctrl+Shift+`".to_string()),
            Some("Ctrl+Shift+Alt+`".to_string()),
            Some("Ctrl+Shift+5".to_string()),
        ]
    );
    assert_eq!(
        keys(&overflow),
        [Some("Ctrl+UpArrow"), Some("Ctrl+DownArrow"), None, None, None, None, Some("Ctrl+G"), Some("Ctrl+Alt+R")]
            .map(|k| k.map(str::to_string))
    );
}

#[gpui::test]
fn header_menus_anchor_to_their_buttons_and_hide_tooltips(cx: &mut TestAppContext) {
    let (_wb, _view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    for (button, right_aligned) in [("panel-action:More Actions...", true), ("panel-action:Launch Profile...", false)] {
        let bounds = vcx.debug_bounds(button).expect("header button should render");
        vcx.simulate_mouse_move(bounds.center(), None, Modifiers::none());
        vcx.executor().advance_clock(Duration::from_secs(1));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("simple-tooltip").is_some(), "{button}: hover shows a tooltip");

        vcx.simulate_click(bounds.center(), Modifiers::none());
        vcx.run_until_parked();
        let menu = vcx.debug_bounds("context-menu").expect("menu should open");
        vcx.executor().advance_clock(Duration::from_secs(1));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("simple-tooltip").is_none(), "{button}: no tooltip over the open menu");

        let window = vcx.update(|window, _| window.viewport_size());
        let below = menu.top() == bounds.bottom();
        if below {
            let (edge, button_edge) = if right_aligned { (menu.right(), bounds.right()) } else { (menu.left(), bounds.left()) };
            // A left-aligned menu without room on the right flips to end at the button's right edge.
            let flipped = !right_aligned && (menu.right() - bounds.right()).abs() < px(1.0);
            assert!((edge - button_edge).abs() < px(1.0) || flipped, "{button}: menu {menu:?} button {bounds:?}");
        } else {
            // Overlapping vertically, it sits beside the button.
            assert!((menu.right() - bounds.left()).abs() < px(1.0), "{button}: menu {menu:?} button {bounds:?}");
        }
        assert!(menu.right() <= window.width && menu.bottom() <= window.height + px(1.0));

        vcx.simulate_click(point(px(5.0), px(5.0)), Modifiers::none());
        vcx.run_until_parked();
    }
}

#[gpui::test]
fn run_selected_text_and_active_file_write_to_the_terminal(cx: &mut TestAppContext) {
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    view.update(vcx, |v, _| v.test_writes = Some(Vec::new()));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("run.sh");
    std::fs::write(&file, "  echo one  \necho two\n").unwrap();
    wb.update_in(vcx, |wb, window, cx| wb.open_path(file.clone(), false, window, cx));
    vcx.run_until_parked();

    // Empty selection: the cursor's line, trimmed.
    wb.update_in(vcx, |wb, window, cx| wb.run_command("workbench.action.terminal.runSelectedText", window, cx));
    vcx.run_until_parked();
    assert_eq!(take_writes(&view, vcx), b"echo one\r");

    // A selection is sent as is, newlines as Enter, bracketed when the shell asked for it.
    view.update(vcx, |v, cx| v.apply_pty_events(vec![b"\x1b[?2004h".to_vec()], None, cx));
    wb.update(vcx, |wb, cx| {
        let editor = wb.area.active_view().unwrap().clone();
        editor.update(cx, |e, _| {
            e.state.exec(edoctsur_editor::Command::SelectAll);
        });
    });
    wb.update_in(vcx, |wb, window, cx| wb.run_command("workbench.action.terminal.runSelectedText", window, cx));
    vcx.run_until_parked();
    assert_eq!(take_writes(&view, vcx), b"\x1b[200~  echo one  \recho two\r\x1b[201~\r");

    // Run Active File sends the path (a headless terminal has no executable to quote for).
    wb.update_in(vcx, |wb, window, cx| wb.run_command("workbench.action.terminal.runActiveFile", window, cx));
    vcx.run_until_parked();
    let path = wb.read_with(vcx, |wb, cx| wb.area.active_view().unwrap().read(cx).path.clone().unwrap());
    assert_eq!(take_writes(&view, vcx), format!("{}\r", path.display()).into_bytes());
}

#[gpui::test]
fn initial_hint_stays_in_the_pane_that_lost_focus(cx: &mut TestAppContext) {
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    let dir = tempfile::tempdir().unwrap();
    write_settings(dir.path(), &fake_cmd_settings(None));
    let user_dir = dir.path().to_path_buf();
    wb.update(vcx, |wb, _| wb.user_dir_override = Some(user_dir));
    view.update(vcx, |v, cx| v.apply_pty_events(vec![b"\x1b]633;A\x07$ \x1b]633;B\x07".to_vec()], None, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-initial-hint").is_some());

    vcx.simulate_keystrokes("ctrl-shift-5");
    vcx.run_until_parked();
    let panes = wb.read_with(vcx, |wb, _| wb.terminals.instance_count());
    let focused = vcx.update(|window, cx| view.focus_handle(cx).is_focused(window));
    // The new pane has no shell integration yet, so a hint on screen is the old pane's.
    let hint = vcx.debug_bounds("terminal-initial-hint").is_some();
    cleanup_terminals(&wb, vcx);
    assert_eq!(panes, 2);
    assert!(!focused);
    assert!(hint, "the unfocused pane keeps its hint");
}

#[gpui::test]
fn select_default_profile_writes_setting_and_configure_filters_settings(cx: &mut TestAppContext) {
    let (dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    wb.update_in(vcx, |wb, window, cx| {
        wb.run_command("workbench.action.terminal.selectDefaultShell", window, cx);
    });
    vcx.run_until_parked();
    let items = wb.read_with(vcx, |wb, _| wb.quick_items().iter().map(|i| i.label.clone()).collect::<Vec<_>>());
    assert!(items.iter().any(|l| l == "Command Prompt"), "expected Command Prompt in profile picker, got {items:?}");

    // Pick "Command Prompt" and verify settings.json is updated.
    let idx = items.iter().position(|l| l == "Command Prompt").unwrap();
    wb.update(vcx, |wb, cx| {
        if let Some(q) = &mut wb.quick {
            q.focus = idx;
        }
        cx.notify();
    });
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let written = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(parsed["terminal.integrated.defaultProfile.windows"], "Command Prompt");

    // Configure Terminal Settings opens Settings filtered to terminal.integrated.
    wb.update_in(vcx, |wb, window, cx| {
        wb.open_settings_filtered("terminal.integrated", window, cx);
    });
    vcx.run_until_parked();
    let visible = wb.read_with(vcx, |wb, cx| {
        wb.area
            .content
            .values()
            .find_map(|c| match c {
                crate::editor_area::TabContent::Settings(ed) => Some(ed.read(cx).visible_keys()),
                _ => None,
            })
            .unwrap_or_default()
    });
    assert!(!visible.is_empty());
    assert!(visible.iter().all(|k| k.starts_with("terminal.integrated.")), "{visible:?}");
    assert!(visible.iter().any(|k| k == "terminal.integrated.useWslProfiles"), "{visible:?}");
    assert!(visible.iter().any(|k| k == "terminal.integrated.defaultProfile.windows"), "{visible:?}");
    assert!(visible.iter().any(|k| k == "terminal.integrated.profiles.windows"), "{visible:?}");
}

#[gpui::test]
fn selecting_auto_detected_default_profile_writes_to_profiles_setting(cx: &mut TestAppContext) {
    use crate::context_menu::MenuEntry;
    use crate::panel::build_terminal_dropdown_entries;
    use edoctsur_terminal::Profile;

    let (dir, wb, vcx) = setup_workbench_with_settings(cx, serde_json::json!({}));
    let auto_profile = Profile {
        name: "bash (MSYS2)".into(),
        path: PathBuf::from(r"C:\msys64\usr\bin\bash.exe"),
        args: vec!["--login".into(), "-i".into()],
        env: vec![("CHERE_INVOKING".into(), Some("1".into()))],
        icon: "terminal-bash".into(),
        auto_detected: true,
    };

    // Before being written to profiles.windows, an auto-detected profile is hidden from the dropdown
    // even if defaultProfile.windows names it (`terminalMenus.ts:826`).
    let entries_before = vcx.update(|_, cx| {
        build_terminal_dropdown_entries(std::slice::from_ref(&auto_profile), Some("bash (MSYS2)"), cx)
    });
    assert!(entries_before.iter().all(|e| match e {
        MenuEntry::Action { label, .. } => !label.contains("bash (MSYS2)"),
        _ => true,
    }));

    // Selecting it as default writes both profiles.windows["bash (MSYS2)"] and defaultProfile.windows
    // (`terminalProfileQuickpick.ts:62-77,225-234`).
    wb.update_in(vcx, |wb, window, cx| {
        wb.set_default_terminal_profile(&auto_profile, window, cx);
    });
    vcx.run_until_parked();

    let written = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(parsed["terminal.integrated.defaultProfile.windows"], "bash (MSYS2)");
    assert_eq!(
        parsed["terminal.integrated.profiles.windows"]["bash (MSYS2)"],
        serde_json::json!({
            "path": r"C:\msys64\usr\bin\bash.exe",
            "args": ["--login", "-i"],
            "env": { "CHERE_INVOKING": "1" }
        })
    );

    // Once configured, auto_detected becomes false and the dropdown shows it with "(Default)".
    let configured = Profile { auto_detected: false, ..auto_profile };
    let entries_after = vcx.update(|_, cx| {
        build_terminal_dropdown_entries(&[configured], Some("bash (MSYS2)"), cx)
    });
    assert!(entries_after.iter().any(|e| matches!(
        e,
        MenuEntry::Action { label, .. } if label == "bash (MSYS2) (Default)"
    )));
}

#[gpui::test]
fn split_focus_kill_and_resize_panes(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    wb.update_in(vcx, |wb, window, cx| {
        wb.run_command("workbench.action.terminal.new", window, cx);
    });
    vcx.run_until_parked();

    let first_cwd = wb.read_with(vcx, |wb, cx| wb.terminals.active_view().unwrap().read(cx).cwd().clone());
    assert!(!wb.update_in(vcx, |wb, window, cx| wb.context_keys(window, cx).get_bool("terminalSplitPaneActive")));

    // Ctrl+Shift+5 splits active terminal, inserts after active pane, inherits cwd, focuses it, equalizes sizes.
    vcx.simulate_keystrokes("ctrl-shift-5");
    vcx.run_until_parked();
    let (groups, panes, active_pane, sizes, split_cwd) = wb.read_with(vcx, |wb, cx| {
        let g = wb.terminals.active_group().unwrap();
        (
            wb.terminals.group_count(),
            g.panes.len(),
            g.active_pane,
            g.sizes.clone(),
            g.active_view().unwrap().read(cx).cwd().clone(),
        )
    });
    assert_eq!((groups, panes, active_pane), (1, 2, 1));
    assert!((sizes[0] - 0.5).abs() < 0.01 && (sizes[1] - 0.5).abs() < 0.01);
    assert_eq!(split_cwd, first_cwd);
    assert!(wb.update_in(vcx, |wb, window, cx| wb.context_keys(window, cx).get_bool("terminalSplitPaneActive")));

    // Split a 3rd pane -> inserted at index 2, sizes equalized to 1/3 each.
    vcx.simulate_keystrokes("ctrl-shift-5");
    vcx.run_until_parked();
    assert_eq!(wb.read_with(vcx, |wb, _| wb.terminals.active_group().unwrap().panes.len()), 3);
    assert_eq!(wb.read_with(vcx, |wb, _| wb.terminals.active_group().unwrap().active_pane), 2);

    // Alt+Right wraps from 2 -> 0; Alt+Down moves 0 -> 1; Alt+Left moves 1 -> 0; Alt+Up wraps 0 -> 2.
    vcx.simulate_keystrokes("alt-right");
    assert_eq!(wb.read_with(vcx, |wb, _| wb.terminals.active_group().unwrap().active_pane), 0);
    vcx.simulate_keystrokes("alt-down");
    assert_eq!(wb.read_with(vcx, |wb, _| wb.terminals.active_group().unwrap().active_pane), 1);
    vcx.simulate_keystrokes("alt-left");
    assert_eq!(wb.read_with(vcx, |wb, _| wb.terminals.active_group().unwrap().active_pane), 0);
    vcx.simulate_keystrokes("alt-up");
    assert_eq!(wb.read_with(vcx, |wb, _| wb.terminals.active_group().unwrap().active_pane), 2);

    // Ctrl+PageDown / Ctrl+PageUp switch groups, not panes (no-op with 1 group).
    vcx.simulate_keystrokes("ctrl-pagedown");
    assert_eq!(wb.read_with(vcx, |wb, _| wb.terminals.active_group().unwrap().active_pane), 2);

    // Resize pane left/right changes sizes and clamps to 80px minimum.
    let sizes_before = wb.read_with(vcx, |wb, _| wb.terminals.active_group().unwrap().sizes.clone());
    wb.update_in(vcx, |wb, window, cx| {
        wb.run_command("workbench.action.terminal.resizePaneLeft", window, cx);
    });
    vcx.run_until_parked();
    let sizes_after = wb.read_with(vcx, |wb, _| wb.terminals.active_group().unwrap().sizes.clone());
    assert!(sizes_after[2] > sizes_before[2], "resizing last pane left grows it into its left neighbor");

    // Killing pane 1 moves active_pane to same index (1, which was pane 2) and focuses it.
    wb.update_in(vcx, |wb, window, cx| {
        wb.terminals.active_group_mut().unwrap().active_pane = 1;
        wb.run_command("workbench.action.terminal.kill", window, cx);
    });
    vcx.run_until_parked();
    let (panes_left, active_after_kill, focused) = wb.update_in(vcx, |wb, window, cx| {
        let g = wb.terminals.active_group().unwrap();
        (g.panes.len(), g.active_pane, g.active_view().unwrap().focus_handle(cx).is_focused(window))
    });
    assert_eq!((panes_left, active_after_kill, focused), (2, 1, true));

    cleanup_terminals(&wb, vcx);
}

#[test]
fn resize_pane_px_clamps_to_80px_min_and_equalizes() {
    let mut sizes = vec![0.5, 0.5];
    TerminalGroup::resize_pane_px(&mut sizes, 0, 400.0, 1000.0, true);
    assert!((sizes[0] * 400.0 - SPLIT_PANE_MIN_SIZE).abs() < 0.01);
    assert!((sizes[1] * 400.0 - 320.0).abs() < 0.01);

    TerminalGroup::drag_sash_px(&mut sizes, 0, 400.0, 1000.0);
    assert!((sizes[0] * 400.0 - 320.0).abs() < 0.01);
    assert!((sizes[1] * 400.0 - SPLIT_PANE_MIN_SIZE).abs() < 0.01);
}

#[gpui::test]
fn tabs_list_prefixes_and_width_thresholds(cx: &mut TestAppContext) {
    use crate::panel::terminal_tab_prefix;
    assert_eq!(terminal_tab_prefix(0, 1), "");
    assert_eq!(terminal_tab_prefix(0, 2), "┌ ");
    assert_eq!(terminal_tab_prefix(1, 2), "└ ");
    assert_eq!(terminal_tab_prefix(0, 3), "┌ ");
    assert_eq!(terminal_tab_prefix(1, 3), "├ ");
    assert_eq!(terminal_tab_prefix(2, 3), "└ ");

    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    wb.update_in(vcx, |wb, window, cx| {
        wb.run_command("workbench.action.terminal.new", window, cx);
        wb.run_command("workbench.action.terminal.split", window, cx);
        wb.run_command("workbench.action.terminal.split", window, cx);
    });
    vcx.run_until_parked();

    // 3 panes in 1 group -> tabs list shown, prefixes present, inline Split/Kill hidden until hovered.
    assert!(vcx.debug_bounds("terminal-tabs").is_some());
    assert!(vcx.debug_bounds("terminal-tab-prefix:0").is_some());
    assert!(vcx.debug_bounds("terminal-tab-prefix:1").is_some());
    assert!(vcx.debug_bounds("terminal-tab-prefix:2").is_some());
    assert!(vcx.debug_bounds("terminal-tab-split:0").is_none());
    assert!(vcx.debug_bounds("terminal-tab-kill:0").is_none());

    // Hovering row 0 at width 120 (> 105) reveals Split/Kill.
    let row0 = vcx.debug_bounds("terminal-tab:0").expect("row 0");
    vcx.simulate_mouse_move(row0.center(), None, Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-tab-split:0").is_some());
    assert!(vcx.debug_bounds("terminal-tab-kill:0").is_some());

    // Width 100 (<= 105, >= 63): inline action buttons hidden, prefixes still visible.
    wb.update(vcx, |wb, cx| {
        wb.terminals.set_tabs_width(100.0);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-tab-prefix:0").is_some());
    assert!(vcx.debug_bounds("terminal-tab-split:0").is_none());
    assert!(vcx.debug_bounds("terminal-tab-kill:0").is_none());

    // Width 46 (< 63, narrow): icon only (no prefix, no inline buttons).
    wb.update(vcx, |wb, cx| {
        wb.terminals.set_tabs_width(46.0);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-tab-prefix:0").is_none());
    assert!(vcx.debug_bounds("terminal-tab-split:0").is_none());

    cleanup_terminals(&wb, vcx);
}

#[gpui::test]
fn tabs_list_active_row_inset_and_actions_only_on_hover(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    wb.update_in(vcx, |wb, window, cx| {
        wb.run_command("workbench.action.terminal.new", window, cx);
        wb.run_command("workbench.action.terminal.new", window, cx);
    });
    vcx.run_until_parked();

    let list = vcx.debug_bounds("terminal-tabs").expect("tabs list");
    let row0 = vcx.debug_bounds("terminal-tab:0").expect("inactive row");
    let row1 = vcx.debug_bounds("terminal-tab:1").expect("active row");

    // Modern UI 4px horizontal inset (`padding.css:42-47`; 1px left border on `terminal-tabs`).
    assert!((f32::from(row1.origin.x - list.origin.x) - 5.0).abs() < 0.5);
    assert!((f32::from(list.right() - row1.right()) - 4.0).abs() < 0.5);

    // Code-OSS `terminal.css:445-488`: no inline actions on active or inactive rows before hover.
    assert!(vcx.debug_bounds("terminal-tab-split:0").is_none());
    assert!(vcx.debug_bounds("terminal-tab-kill:0").is_none());
    assert!(vcx.debug_bounds("terminal-tab-split:1").is_none());
    assert!(vcx.debug_bounds("terminal-tab-kill:1").is_none());

    // Hovering active row reveals inline actions only on that row.
    vcx.simulate_mouse_move(row1.center(), None, Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-tab-split:1").is_some());
    assert!(vcx.debug_bounds("terminal-tab-kill:1").is_some());
    assert!(vcx.debug_bounds("terminal-tab-split:0").is_none());

    // Moving pointer away hides inline actions again.
    vcx.simulate_mouse_move(point(list.origin.x - px(40.0), row0.center().y), None, Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-tab-split:1").is_none());
    assert!(vcx.debug_bounds("terminal-tab-kill:1").is_none());

    cleanup_terminals(&wb, vcx);
}

#[test]
fn shell_integration_decoration_style_and_tooltip() {
    use super::shell_ui::{decoration_scale, decoration_style, decoration_tooltip};
    use edoctsur_terminal::TerminalCommand;

    let running = decoration_style(None);
    assert_eq!(running.codicon, "circle");
    assert_eq!(running.color_key, "terminalCommandDecoration.defaultBackground");
    assert!(!running.hoverable);
    assert!(!running.is_error);

    let ok = decoration_style(Some(0));
    assert_eq!(ok.codicon, "circle-filled");
    assert_eq!(ok.color_key, "terminalCommandDecoration.successBackground");
    assert!(ok.hoverable);
    assert!(!ok.is_error);

    let err = decoration_style(Some(2));
    assert_eq!(err.codicon, "error-small");
    assert_eq!(err.color_key, "terminalCommandDecoration.errorBackground");
    assert!(err.hoverable);
    assert!(err.is_error);

    // Scale clamps at 1.0 above 14px, scales down below 14px.
    assert_eq!(decoration_scale(14.0), 1.0);
    assert_eq!(decoration_scale(20.0), 1.0);
    assert!((decoration_scale(7.0) - 0.5).abs() < 1e-5);

    let now_ms = 1_700_000_060_000;
    let cmd_ok = TerminalCommand {
        prompt_start_marker: None,
        command_start_marker: None,
        command_start_x: 2,
        executed_marker: None,
        executed_x: 0,
        end_marker: None,
        exit_code: Some(0),
        command_line: "echo hi".into(),
        is_trusted: true,
        cwd: None,
        timestamp: now_ms - 5_000,
        duration_ms: Some(42),
    };
    let tip_ok = decoration_tooltip(&cmd_ok, now_ms);
    assert!(tip_ok.starts_with("Show Command Actions\n\n---\n\n"));
    assert!(tip_ok.contains("Command executed now and took 42ms"));

    let mut cmd_err = cmd_ok.clone();
    cmd_err.exit_code = Some(127);
    cmd_err.timestamp = now_ms - 120_000;
    cmd_err.duration_ms = Some(1500);
    let tip_err = decoration_tooltip(&cmd_err, now_ms);
    assert!(tip_err.contains("Command executed 2 mins ago, took 1.5s and failed (Exit Code 127)"));
}

#[test]
fn shell_integration_overview_ruler_lanes() {
    use super::shell_ui::{ruler_lanes, ruler_marker_rect};

    let lanes = ruler_lanes(10.0);
    assert_eq!(lanes.left_x, 1.0);
    assert_eq!(lanes.left_w, 3.0);
    assert_eq!(lanes.center_x, 4.0);
    assert_eq!(lanes.center_w, 3.0);
    assert_eq!(lanes.right_x, 7.0);
    assert_eq!(lanes.right_w, 3.0);

    // Non-zero exit -> right lane; success/unknown -> left lane; height clamped [6, 12].
    let (lx, _, lw, lh) = ruler_marker_rect(0, 100, 200.0, 10.0, false);
    assert_eq!(lx, lanes.left_x);
    assert_eq!(lw, lanes.left_w);
    assert_eq!(lh, 6.0);

    let (rx, _, rw, rh) = ruler_marker_rect(0, 5, 200.0, 10.0, true);
    assert_eq!(rx, lanes.right_x);
    assert_eq!(rw, lanes.right_w);
    assert_eq!(rh, 12.0);
}

#[test]
fn shell_integration_sticky_scroll_selection_and_hide_rules() {
    use super::shell_ui::compute_sticky_scroll;

    let mut screen = Screen::new(40, 10, 50);
    // Emit a command on line 0 with 15 lines of output so viewport scrolls past it.
    screen.advance(b"\x1b]633;A\x07$ \x1b]633;B\x07cargo test\x1b]633;E;cargo\\x20test;\x07\r\n\x1b]633;C\x07");
    for i in 0..15 {
        screen.advance(format!("out {i}\r\n").as_bytes());
    }
    screen.advance(b"\x1b]633;D;0\x07");

    // At top_line == 0 (at command start): hidden.
    assert!(compute_sticky_scroll(&screen, 0, 5, true).is_none());
    // Disabled: hidden.
    assert!(compute_sticky_scroll(&screen, 3, 5, false).is_none());
    // Scrolled past command start (top_line == 3): visible on line 0.
    let st = compute_sticky_scroll(&screen, 3, 5, true).expect("sticky scroll should show");
    assert_eq!(st.start_line, 0);
    assert_eq!(st.line_count, 1);
    assert_eq!(st.target_line, 0);
    assert!(!st.truncated);

    // Alt buffer: hidden.
    screen.advance(b"\x1b[?1049h");
    assert!(compute_sticky_scroll(&screen, 3, 5, true).is_none());
    screen.advance(b"\x1b[?1049l");

    // Ignored command ("clear"): hidden.
    let mut screen_ign = Screen::new(40, 10, 50);
    screen_ign.advance(b"\x1b]633;A\x07$ \x1b]633;B\x07clear\x1b]633;E;clear;\x07\r\n\x1b]633;C\x07");
    for i in 0..12 {
        screen_ign.advance(format!("line {i}\r\n").as_bytes());
    }
    assert!(compute_sticky_scroll(&screen_ign, 3, 5, true).is_none());

    // Pager detection: bottom line starts with ':' with cursorX 1 -> hidden.
    let mut screen_pager = Screen::new(40, 5, 50);
    screen_pager.advance(b"\x1b]633;A\x07$ \x1b]633;B\x07git log\x1b]633;E;git\\x20log;\x07\r\n\x1b]633;C\x07");
    for i in 0..6 {
        screen_pager.advance(format!("commit {i}\r\n").as_bytes());
    }
    screen_pager.advance(b":");
    let base_y = screen_pager.scrollback_len();
    assert!(compute_sticky_scroll(&screen_pager, base_y, 5, true).is_none());

    // Pager detection: bottom line starts with '(END)' with cursorX 5 -> hidden.
    screen_pager.advance(b"\r(END)");
    assert!(compute_sticky_scroll(&screen_pager, base_y, 5, true).is_none());
}

#[gpui::test]
fn shell_integration_settings_and_overflow_menu_order(cx: &mut TestAppContext) {
    use crate::panel::build_terminal_overflow_entries;
    use crate::settings::{DecorationsEnabled, parse_terminal_settings};

    let def = parse_terminal_settings("{}").unwrap();
    assert!(def.shell_integration_enabled);
    assert_eq!(def.shell_integration_decorations_enabled, DecorationsEnabled::Both);
    assert!(def.sticky_scroll_enabled);
    assert_eq!(def.sticky_scroll_max_line_count, 5);

    let custom = parse_terminal_settings(
        r#"{
            "terminal.integrated.shellIntegration.enabled": false,
            "terminal.integrated.shellIntegration.decorationsEnabled": "gutter",
            "terminal.integrated.stickyScroll.enabled": false,
            "terminal.integrated.stickyScroll.maxLineCount": 3
        }"#,
    )
    .unwrap();
    assert!(!custom.shell_integration_enabled);
    assert_eq!(custom.shell_integration_decorations_enabled, DecorationsEnabled::Gutter);
    assert!(!custom.sticky_scroll_enabled);
    assert_eq!(custom.sticky_scroll_max_line_count, 3);

    let labels: Vec<String> = cx
        .update(|cx| build_terminal_overflow_entries(cx, false))
        .into_iter()
        .map(|e| match e {
            crate::context_menu::MenuEntry::Action { label, .. } | crate::context_menu::MenuEntry::Toggle { label, .. } => label,
            crate::context_menu::MenuEntry::Separator => "---".to_string(),
            crate::context_menu::MenuEntry::Submenu { label, .. } => label,
        })
        .collect();
    assert_eq!(
        labels,
        vec![
            "Scroll to Previous Command",
            "Scroll to Next Command",
            "Clear Terminal",
            "Run Active File",
            "Run Selected Text",
            "Start Dictation",
            "---",
            "Go to Recent Directory...",
            "Run Recent Command...",
        ]
    );
}

#[gpui::test]
fn shell_integration_command_navigation_and_quick_picks(cx: &mut TestAppContext) {
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());

    // Populate screen with 3 commands separated by scrollback lines + 2 cwds.
    view.update(vcx, |v, cx| {
        v.instance.screen.resize(40, 6);
        v.instance.screen.advance(b"\x1b]633;P;Cwd=C:\\\\alpha\x07");
        v.instance.screen.advance(b"\x1b]633;A\x07$ \x1b]633;B\x07cmd1\x1b]633;E;cmd1;\x07\r\n\x1b]633;C\x07");
        for i in 0..8 {
            v.instance.screen.advance(format!("a{i}\r\n").as_bytes());
        }
        v.instance.screen.advance(b"\x1b]633;D;0\x07");
        v.instance.screen.advance(b"\x1b]633;P;Cwd=C:\\\\beta\x07");
        v.instance.screen.advance(b"\x1b]633;A\x07$ \x1b]633;B\x07cmd2\x1b]633;E;cmd2;\x07\r\n\x1b]633;C\x07");
        for i in 0..8 {
            v.instance.screen.advance(format!("b{i}\r\n").as_bytes());
        }
        v.instance.screen.advance(b"\x1b]633;D;1\x07");
        cx.notify();
    });
    vcx.run_until_parked();

    let scrollback = view.read_with(vcx, |v, _| v.instance.screen.scrollback_len());
    assert!(scrollback > 0);
    assert_eq!(view.read_with(vcx, |v, _| v.scroll_offset), 0);

    // Ctrl+Up jumps to previous command (cmd2), then Ctrl+Up again jumps to cmd1.
    vcx.simulate_keystrokes("ctrl-up");
    vcx.run_until_parked();
    let off1 = view.read_with(vcx, |v, _| v.scroll_offset);
    assert!(off1 > 0, "Ctrl+Up should scroll up to cmd2");

    vcx.simulate_keystrokes("ctrl-up");
    vcx.run_until_parked();
    let off2 = view.read_with(vcx, |v, _| v.scroll_offset);
    assert!(off2 > off1, "second Ctrl+Up should scroll up to cmd1");

    // Ctrl+Down jumps forward back to cmd2.
    vcx.simulate_keystrokes("ctrl-down");
    vcx.run_until_parked();
    let off3 = view.read_with(vcx, |v, _| v.scroll_offset);
    assert_eq!(off3, off1, "Ctrl+Down should return to cmd2");

    // Run Recent Command quick pick (Ctrl+Alt+R) lists cmd2 then cmd1; Enter sends cmd2\r.
    wb.update_in(vcx, |wb, window, cx| {
        wb.run_command("workbench.action.terminal.runRecentCommand", window, cx);
    });
    vcx.run_until_parked();
    let recent_cmds: Vec<String> = wb.read_with(vcx, |wb, _| {
        wb.quick.as_ref().unwrap().items.iter().map(|i| i.label.clone()).collect()
    });
    assert_eq!(recent_cmds, vec!["cmd2".to_string(), "cmd1".to_string()]);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(take_writes(&view, vcx), b"cmd2\r");

    // Go to Recent Directory quick pick (Ctrl+G) lists C:\beta then C:\alpha; Enter sends cd.
    wb.update_in(vcx, |wb, window, cx| {
        wb.run_command("workbench.action.terminal.goToRecentDirectory", window, cx);
    });
    vcx.run_until_parked();
    let recent_dirs: Vec<String> = wb.read_with(vcx, |wb, _| {
        wb.quick.as_ref().unwrap().items.iter().map(|i| i.label.clone()).collect()
    });
    assert_eq!(recent_dirs, vec![r"C:\beta".to_string(), r"C:\alpha".to_string()]);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(take_writes(&view, vcx), b"cd \"C:\\beta\"\r");

    cleanup_terminals(&wb, vcx);
}

#[test]
fn shell_integration_sticky_scroll_preserves_ansi_colors_and_attrs() {
    use super::element::{MINIMUM_CONTRAST_RATIO, ensure_contrast_ratio, sticky_scroll_row_styles};
    use super::shell_ui::compute_sticky_scroll;

    let theme = load_dark_2026();
    let mut screen = Screen::new(60, 8, 50);
    // Git Bash-style two-line prompt: green user@host, purple UCRT64, yellow path, cyan (main),
    // plus bold/italic/underline/dim + explicit blue bg on command line.
    screen.advance(
        b"\x1b]633;A\x07\x1b[32muser@host\x1b[0m \x1b[35mUCRT64\x1b[0m \x1b[33m~/repo\x1b[0m \x1b[36m(main)\x1b[0m\r\n$ \x1b]633;B\x07\x1b[1;3;4;2;44mcmd\x1b[0m\x1b]633;E;cmd;\x07\r\n\x1b]633;C\x07",
    );
    for i in 0..12 {
        screen.advance(format!("out {i}\r\n").as_bytes());
    }
    screen.advance(b"\x1b]633;D;0\x07");

    let sticky = compute_sticky_scroll(&screen, 3, 5, true).expect("sticky scroll should show");
    assert_eq!(sticky.start_line, 0);
    assert_eq!(sticky.line_count, 2);

    let sticky_bg = theme
        .color("terminalStickyScroll.background")
        .or_else(|| theme.color("terminal.background"))
        .or_else(|| theme.color("panel.background"))
        .unwrap();
    let expected_fg = |key: &str| {
        let raw = theme.color(key).unwrap();
        ensure_contrast_ratio(sticky_bg, raw, MINIMUM_CONTRAST_RATIO).unwrap_or(raw)
    };

    let row0 = sticky_scroll_row_styles(screen.line(sticky.start_line), &theme);
    assert_eq!(row0[0].1, 'u');
    assert_eq!(row0[0].2.fg, expected_fg("terminal.ansiGreen"));
    assert_eq!(row0[0].2.bg, None); // default bg stays transparent so overlay bg/hover shows through
    assert_eq!(row0[10].1, 'U');
    assert_eq!(row0[10].2.fg, expected_fg("terminal.ansiMagenta"));
    assert_eq!(row0[17].1, '~');
    assert_eq!(row0[17].2.fg, expected_fg("terminal.ansiYellow"));
    assert_eq!(row0[24].1, '(');
    assert_eq!(row0[24].2.fg, expected_fg("terminal.ansiCyan"));

    let row1 = sticky_scroll_row_styles(screen.line(sticky.start_line + 1), &theme);
    assert_eq!(row1[2].1, 'c');
    assert!(row1[2].2.bold);
    assert!(row1[2].2.italic);
    assert!(row1[2].2.underline);
    assert!(row1[2].2.dim);
    assert_eq!(row1[2].2.bg, theme.color("terminal.ansiBlue"));
}

#[gpui::test]
fn initial_hint_gating_dismissal_and_dont_show_setting(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_settings(dir.path(), &serde_json::json!({}));
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    let user_dir = dir.path().to_path_buf();
    wb.update(vcx, |wb, _| wb.user_dir_override = Some(user_dir));

    // Without OSC 633, hint must NOT appear.
    view.update(vcx, |v, cx| {
        v.apply_pty_events(vec![b"$ ".to_vec()], None, cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-initial-hint").is_none());

    // After OSC 633;A + "$ " + 633;B when focused and cursorX > 0, hint appears.
    view.update(vcx, |v, cx| {
        v.apply_pty_events(vec![b"\x1b]633;A\x07$ \x1b]633;B\x07".to_vec()], None, cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-initial-hint").is_some(), "hint should show after 633;B");
    assert!(vcx.debug_bounds("terminal-initial-hint-prose").is_some(), "normal >500px shows prose");

    // Any keydown dismisses the hint.
    vcx.simulate_keystrokes("a");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-initial-hint").is_none(), "keydown dismisses hint");

    // Reset and verify clicking "don't show" writes terminal.integrated.initialHint = false.
    view.update(vcx, |v, cx| {
        v.initial_hint_dismissed = false;
        cx.notify();
    });
    vcx.run_until_parked();
    let dont_show = vcx
        .debug_bounds("terminal-initial-hint-dont-show")
        .expect("don't show link should be visible");
    vcx.simulate_mouse_down(dont_show.center(), MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-initial-hint").is_none());
    let saved = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
    let parsed = crate::settings::parse_terminal_settings(&saved).unwrap();
    assert!(!parsed.initial_hint, "clicking don't show should write terminal.integrated.initialHint: false");

    // Does NOT appear after a command has finished (`commands.len() > 0`).
    let s_on = TerminalSettings { initial_hint: true, ..Default::default() };
    view.update(vcx, |v, cx| {
        v.settings = s_on;
        v.initial_hint_dismissed = false;
        v.apply_pty_events(
            vec![b"echo hi\r\n\x1b]633;C\x07hi\r\n\x1b]633;D;0\x07\x1b]633;A\x07$ \x1b]633;B\x07".to_vec()],
            None,
            cx,
        );
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("terminal-initial-hint").is_none(),
        "hint must not appear after first command finishes"
    );

    cleanup_terminals(&wb, vcx);
}

#[gpui::test]
fn initial_hint_hidden_when_setting_disabled_or_narrow(cx: &mut TestAppContext) {
    let settings = TerminalSettings { initial_hint: false, ..Default::default() };
    let (wb, view, vcx) = setup_headless_terminal(cx, settings);
    view.update(vcx, |v, cx| {
        v.apply_pty_events(vec![b"\x1b]633;A\x07$ \x1b]633;B\x07".to_vec()], None, cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-initial-hint").is_none(), "initial_hint == false hides hint");

    // Enable hint and check <=500px compact hides prose, <=240px hides hint entirely.
    view.update(vcx, |v, cx| {
        v.settings.initial_hint = true;
        v.bounds.size.width = px(400.0);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-initial-hint").is_some(), "compact 400px shows hint");
    assert!(vcx.debug_bounds("terminal-initial-hint-prose").is_none(), "compact <=500px hides prose");

    view.update(vcx, |v, cx| {
        v.bounds.size.width = px(220.0);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-initial-hint").is_none(), "<=240px hides hint");

    cleanup_terminals(&wb, vcx);
}

#[gpui::test]
fn suggest_widget_explicit_partial_navigation_refilter_details_and_loading(cx: &mut TestAppContext) {
    use edoctsur_terminal::completions::{Completion, CompletionKind};
    use std::rc::Rc;

    let mut settings = TerminalSettings::default();
    settings.suggest.quick_suggestions.commands = true;
    settings.suggest.quick_suggestions.arguments = true;
    let (wb, view, vcx) = setup_headless_terminal(cx, settings);

    let provider = Rc::new(|req: &edoctsur_terminal::completions::CompletionRequest| {
        let start = req
            .value
            .chars()
            .take(req.cursor)
            .collect::<Vec<_>>()
            .iter()
            .rposition(|c| c.is_whitespace())
            .map_or(0, |i| i + 1);
        let len = req.cursor.saturating_sub(start);
        vec![
            Completion {
                label: "checkout".into(),
                detail: Some("Switch branches".into()),
                documentation: Some("Updates files in the working tree.".into()),
                kind: CompletionKind::Method,
                replacement_start: start,
                replacement_len: len,
            },
            Completion {
                label: "cherry-pick".into(),
                detail: Some("Apply commits".into()),
                documentation: None,
                kind: CompletionKind::Method,
                replacement_start: start,
                replacement_len: len,
            },
        ]
    });

    view.update(vcx, |v, cx| {
        v.test_completion_provider = Some(provider.clone());
        v.apply_pty_events(vec![b"\x1b]633;A\x07$ \x1b]633;B\x07git ch".to_vec()], None, cx);
    });
    vcx.run_until_parked();

    // Auto-triggered by quickSuggestions: opens with partial selection on row 0.
    assert!(vcx.debug_bounds("terminal-suggest-widget").is_some());
    assert!(vcx.debug_bounds("terminal-suggest-row:0:partial").is_some(), "auto-trigger uses partial selection");

    // In partial selection before navigating, Enter passes through to the shell (\r), not accepting.
    take_writes(&view, vcx);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(take_writes(&view, vcx), b"\r", "Enter in partial selection passes to shell");

    // Tab accepts even in partial selection.
    vcx.simulate_keystrokes("tab");
    vcx.run_until_parked();
    assert_eq!(take_writes(&view, vcx), b"eckout", "Tab accepts in partial selection");
    assert!(vcx.debug_bounds("terminal-suggest-widget").is_none());

    // Explicit Ctrl+Space opens with full selection, so Enter accepts.
    vcx.simulate_keystrokes("ctrl-space");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-suggest-row:0:selected").is_some(), "Ctrl+Space uses full selection");
    assert_eq!(f32::from(vcx.debug_bounds("terminal-suggest-widget").unwrap().size.width), 430.0);

    // Ctrl+I / Ctrl+Space toggles details pane.
    vcx.simulate_keystrokes("ctrl-i");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-suggest-details").is_some(), "Ctrl+I opens details pane");
    vcx.simulate_keystrokes("ctrl-space");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-suggest-details").is_none(), "Ctrl+Space closes details pane");

    // Up before navigating hides widget and writes \x1b[A (upArrowNavigatesHistory == true).
    take_writes(&view, vcx);
    vcx.simulate_keystrokes("up");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-suggest-widget").is_none());
    assert_eq!(take_writes(&view, vcx), b"\x1b[A", "Up before navigation sends history up");

    // Re-open with Ctrl+Space, press Down (now navigated), then Enter accepts row 1 (cherry-pick).
    vcx.simulate_keystrokes("ctrl-space");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("down");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-suggest-row:1:selected").is_some());
    take_writes(&view, vcx);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(take_writes(&view, vcx), b"erry-pick");

    // Esc closes widget.
    vcx.simulate_keystrokes("ctrl-space");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-suggest-widget").is_some());
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-suggest-widget").is_none());

    // Typing refilters locally and closes on space or 0 matches.
    vcx.simulate_keystrokes("ctrl-space");
    vcx.run_until_parked();
    view.update(vcx, |v, cx| {
        v.apply_pty_events(vec![b"e".to_vec()], None, cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-suggest-widget").is_some(), "refilter keeps matching items");
    view.update(vcx, |v, cx| {
        v.apply_pty_events(vec![b" ".to_vec()], None, cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-suggest-widget").is_none(), "space closes widget");

    // Empty explicit invoke shows "No suggestions." and slow explicit invoke shows "Loading..." after 250ms.
    view.update(vcx, |v, _cx| {
        v.test_completion_provider = Some(Rc::new(|_| Vec::new()));
        v.test_completion_delay = Some(Duration::from_millis(500));
    });
    vcx.simulate_keystrokes("ctrl-space");
    vcx.run_until_parked();
    vcx.background_executor.advance_clock(Duration::from_millis(260));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-suggest-message").is_some(), "Loading... appears after 250ms");
    vcx.background_executor.advance_clock(Duration::from_millis(300));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-suggest-message").is_some(), "No suggestions. appears on empty explicit");

    cleanup_terminals(&wb, vcx);
}

#[gpui::test]
fn initial_hint_keycap_boxes_and_wrap_alignment(cx: &mut TestAppContext) {
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    // Push cursor near the right edge so the normal hint (>500px container) must wrap onto a second line.
    let cols = view.read_with(vcx, |v, _| v.instance.screen.cols()) as usize;
    let prompt = format!("\x1b]633;A\x07{}$ \x1b]633;B\x07", "x".repeat(cols.saturating_sub(30)));
    view.update(vcx, |v, cx| {
        v.apply_pty_events(vec![prompt.into_bytes()], None, cx);
    });
    vcx.run_until_parked();

    let hint = vcx.debug_bounds("terminal-initial-hint").expect("hint should be visible");
    let trigger = vcx.debug_bounds("terminal-initial-hint-trigger").expect("trigger should be visible");
    let ctrl = vcx.debug_bounds("keycap:Ctrl").expect("Ctrl should have its own keycap box");
    let space = vcx.debug_bounds("keycap:Space").expect("Space should have its own keycap box");
    assert!(
        ctrl.origin.x + ctrl.size.width < space.origin.x,
        "Ctrl and Space must be separate keycap boxes with '+' between"
    );

    let dont_show = vcx
        .debug_bounds("terminal-initial-hint-dont-show")
        .expect("don't show link should be visible");
    assert!(
        dont_show.origin.y > trigger.origin.y,
        "hint should wrap onto next line when it does not fit (trigger y={:?}, dont_show y={:?})",
        trigger.origin.y,
        dont_show.origin.y
    );
    assert!(
        dont_show.origin.x >= hint.origin.x,
        "wrapped line must align under hint's first character (hint x={:?}, dont_show x={:?})",
        hint.origin.x,
        dont_show.origin.x
    );

    // Verify word-by-word wrap breaks inside a phrase ("Start typing to dismiss or")
    // and that no wrapped line starts with a leading space.
    let word_selectors = [
        "terminal-initial-hint-trigger",
        "hint-word:suggestions",
        "hint-word:keycaps",
        "terminal-initial-hint-prose",
        "hint-word:typing",
        "hint-word:to",
        "hint-word:dismiss",
        "hint-word:or",
        "terminal-initial-hint-dont-show",
        "hint-word:show",
        "hint-word:this",
        "hint-word:again.",
    ];
    let bounds: Vec<(&str, gpui::Bounds<gpui::Pixels>)> = word_selectors
        .iter()
        .map(|&sel| (sel, vcx.debug_bounds(sel).unwrap_or_else(|| panic!("missing {sel}"))))
        .collect();

    let start_y = bounds[3].1.origin.y; // "Start"
    let or_y = bounds[7].1.origin.y; // "or"
    assert!(
        or_y > start_y,
        "narrow width must break between words inside 'Start typing to dismiss or' (Start y={start_y:?}, or y={or_y:?})"
    );

    let first_x = trigger.origin.x;
    for pair in bounds.windows(2) {
        let (prev_sel, prev) = pair[0];
        let (curr_sel, curr) = pair[1];
        if curr.origin.y > prev.origin.y {
            let dx = (f32::from(curr.origin.x) - f32::from(first_x)).abs();
            assert!(
                dx < 0.5,
                "wrapped line starting at {curr_sel} must align with first word (no leading space): first_x={first_x:?}, curr_x={:?}",
                curr.origin.x
            );
        } else {
            assert!(
                curr.origin.x > prev.origin.x + prev.size.width,
                "same-line words {prev_sel} and {curr_sel} must be separated by a space gap"
            );
        }
    }

    cleanup_terminals(&wb, vcx);
}

#[gpui::test]
fn suggest_status_bar_shows_selection_mode_and_eye_with_defaults(cx: &mut TestAppContext) {
    use edoctsur_terminal::completions::{Completion, CompletionKind};
    use std::rc::Rc;

    // Default settings: quickSuggestions all off, suggestOnTriggerCharacters false.
    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    view.update(vcx, |v, cx| {
        v.test_completion_provider = Some(Rc::new(|_| {
            vec![Completion {
                label: "git".into(),
                detail: None,
                documentation: None,
                kind: CompletionKind::Method,
                replacement_start: 0,
                replacement_len: 0,
            }]
        }));
        v.apply_pty_events(vec![b"\x1b]633;A\x07$ \x1b]633;B\x07".to_vec()], None, cx);
    });
    vcx.run_until_parked();

    vcx.simulate_keystrokes("ctrl-space");
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("terminal-suggest-selection-mode").is_some(),
        "Selection Mode label must be visible with default settings"
    );
    assert!(
        vcx.debug_bounds("terminal-suggest-toggle-on-type").is_some(),
        "Eye toggle button must be visible in status bar"
    );

    cleanup_terminals(&wb, vcx);
}

#[gpui::test]
fn panel_header_overflow_hides_items_and_opens_menu_when_narrow(cx: &mut TestAppContext) {
    use crate::context_menu::MenuEntry;

    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));

    // Wide width: all 5 view tabs fit, no view-tab overflow button shows.
    vcx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(900.0)));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("panel-tabs-overflow").is_none(),
        "wide panel must not show view-tab overflow button"
    );
    for sel in [
        "panel-tab:Problems",
        "panel-tab:Output",
        "panel-tab:Debug Console",
        "panel-tab:Terminal",
        "panel-tab:Ports",
    ] {
        assert!(vcx.debug_bounds(sel).is_some(), "wide panel must show {sel}");
    }

    // Switch to Terminal tab so all terminal title actions are active.
    assert!(
        vcx.debug_bounds("panel-actions-separator").is_none(),
        "Problems tab has no view actions so no toolbar separator should render"
    );
    let terminal_tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab");
    vcx.simulate_click(terminal_tab.center(), Modifiers::none());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("panel-tabs-overflow").is_none(),
        "wide Terminal panel must not show view-tab overflow button"
    );
    let wide_more = vcx.debug_bounds("panel-action:More Actions...").expect("wide More Actions");
    let wide_sep = vcx
        .debug_bounds("panel-actions-separator")
        .expect("wide Terminal panel must show separator between view and global actions");
    let wide_max = vcx.debug_bounds("panel-action:Maximize Panel").expect("wide Maximize Panel");
    assert!(
        wide_more.right() <= wide_sep.left() && wide_sep.right() <= wide_max.left(),
        "separator ({wide_sep:?}) must sit between More Actions ({wide_more:?}) and Maximize ({wide_max:?})"
    );

    // At ~430px panel width (sidebar hidden, 1.25x scale, 515px window -> ~430px panel, matching VS Code):
    // title actions keep priority over view tabs so NO view tab is visible (only "..." overflow),
    // while every terminal action, the separator, and global actions stay visible.
    wb.update(vcx, |wb, cx| {
        wb.layout.sidebar_visible = false;
        cx.set_global(UiScale(1.25));
        cx.notify();
    });
    vcx.simulate_resize(gpui::size(gpui::px(515.0), gpui::px(600.0)));
    vcx.run_until_parked();

    let panel_430 = vcx.debug_bounds("panel").expect("panel at ~430px");
    let panel_430_w = f32::from(panel_430.size.width);
    assert!(
        (410.0..=460.0).contains(&panel_430_w),
        "expected ~430px panel width, got {panel_430_w}"
    );
    for sel in [
        "panel-tab:Problems",
        "panel-tab:Output",
        "panel-tab:Debug Console",
        "panel-tab:Terminal",
        "panel-tab:Ports",
    ] {
        assert!(
            vcx.debug_bounds(sel).is_none(),
            "at ~430px panel no view tab should be visible, found {sel}"
        );
    }
    assert!(
        vcx.debug_bounds("panel-tabs-overflow").is_some(),
        "at ~430px panel view-tab overflow button must be visible"
    );
    for sel in [
        "panel-action:terminal-label",
        "panel-action:New Terminal",
        "panel-action:Launch Profile...",
        "panel-action:Split Terminal",
        "panel-action:Kill Terminal",
        "panel-action:More Actions...",
        "panel-actions-separator",
        "panel-action:Maximize Panel",
        "panel-action:Hide Panel",
    ] {
        assert!(
            vcx.debug_bounds(sel).is_some(),
            "at ~430px panel all actions and separator must stay visible, missing {sel}"
        );
    }
    let narrow_more = vcx.debug_bounds("panel-action:More Actions...").expect("More Actions");
    let narrow_sep = vcx.debug_bounds("panel-actions-separator").expect("separator");
    let narrow_max = vcx.debug_bounds("panel-action:Maximize Panel").expect("Maximize Panel");
    assert!(
        narrow_more.right() <= narrow_sep.left() && narrow_sep.right() <= narrow_max.left(),
        "separator ({narrow_sep:?}) must sit between More Actions ({narrow_more:?}) and Maximize ({narrow_max:?})"
    );

    // Restore 1.0x scale and sidebar, then narrow window so the panel is ~204px wide
    // (sidebar 300px + activity bar 44px + gaps).
    wb.update(vcx, |wb, cx| {
        wb.layout.sidebar_visible = true;
        cx.set_global(UiScale(1.0));
        cx.notify();
    });
    vcx.simulate_resize(gpui::size(gpui::px(560.0), gpui::px(600.0)));
    vcx.run_until_parked();

    let panel = vcx.debug_bounds("panel").expect("panel");
    let panel_right = f32::from(panel.right());

    // Even the active view tab ("Terminal") hides into the overflow button when too narrow.
    assert!(
        vcx.debug_bounds("panel-tab:Terminal").is_none(),
        "active Terminal tab must hide into overflow when panel is ~204px wide"
    );
    let tabs_overflow = vcx
        .debug_bounds("panel-tabs-overflow")
        .expect("narrow panel must show view-tab overflow button");

    // Nothing in the panel header may paint past the panel's right edge.
    let selectors = [
        "panel-tab:Problems",
        "panel-tab:Output",
        "panel-tab:Debug Console",
        "panel-tab:Terminal",
        "panel-tab:Ports",
        "panel-tabs-overflow",
        "panel-action:terminal-label",
        "panel-action:New Terminal",
        "panel-action:Launch Profile...",
        "panel-action:Split Terminal",
        "panel-action:Kill Terminal",
        "panel-action:More Actions...",
        "panel-actions-separator",
        "panel-action:Maximize Panel",
        "panel-action:Restore Panel",
        "panel-action:Hide Panel",
    ];
    for sel in selectors {
        if let Some(bounds) = vcx.debug_bounds(sel) {
            assert!(
                f32::from(bounds.right()) <= panel_right + 0.5,
                "{sel} right edge ({:?}) must not exceed panel right ({panel_right})",
                bounds.right()
            );
        }
    }

    // Clicking the view-tab overflow button opens a menu listing all hidden view tabs in order.
    vcx.simulate_click(tabs_overflow.center(), Modifiers::none());
    vcx.run_until_parked();
    let tab_menu_labels: Vec<String> = wb.read_with(vcx, |wb, _| {
        wb.context_menu
            .as_ref()
            .expect("clicking view-tab overflow must open context menu")
            .entries
            .iter()
            .filter_map(|e| match e {
                MenuEntry::Action { label, .. } => Some(label.clone()),
                _ => None,
            })
            .collect()
    });
    assert!(
        tab_menu_labels.contains(&"Problems".to_string())
            && tab_menu_labels.contains(&"Terminal".to_string())
            && tab_menu_labels.contains(&"Ports".to_string()),
        "overflow menu must list all hidden view tabs including active Terminal, got {tab_menu_labels:?}"
    );

    // Dismiss the view-tab overflow menu, then check "More Actions...".
    wb.update(vcx, |wb, cx| {
        wb.context_menu = None;
        cx.notify();
    });
    vcx.run_until_parked();

    // At narrow width, right-side terminal actions that didn't fit move into "More Actions...".
    let more_btn = vcx.debug_bounds("panel-action:More Actions...").expect("More Actions button");
    vcx.simulate_click(more_btn.center(), Modifiers::none());
    vcx.run_until_parked();
    let more_labels: Vec<String> = wb.read_with(vcx, |wb, _| {
        wb.context_menu
            .as_ref()
            .expect("clicking More Actions must open context menu")
            .entries
            .iter()
            .map(|e| match e {
                MenuEntry::Action { label, .. } | MenuEntry::Toggle { label, .. } => label.clone(),
                MenuEntry::Separator => "---".to_string(),
                MenuEntry::Submenu { label, .. } => label.clone(),
            })
            .collect()
    });
    assert!(
        more_labels.contains(&"Kill Terminal".to_string()) && more_labels.contains(&"Split Terminal".to_string()),
        "More Actions menu must include overflowed title actions, got {more_labels:?}"
    );
    assert!(
        more_labels.contains(&"Clear Terminal".to_string()),
        "More Actions menu must keep secondary terminal actions, got {more_labels:?}"
    );

    // Dismiss More Actions, then click a hidden view tab from the overflow menu to activate it.
    wb.update(vcx, |wb, cx| {
        wb.context_menu = None;
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.simulate_click(tabs_overflow.center(), Modifiers::none());
    vcx.run_until_parked();
    let first_item = vcx.debug_bounds("context-menu-item-0").expect("first overflow menu item");
    vcx.simulate_click(first_item.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(wb.read_with(vcx, |wb, _| wb.panel_tab), 0, "clicking Problems in overflow menu activates it");
    assert!(vcx.debug_bounds("panel-tab:Problems").is_some(), "newly active tab must stay visible");

    cleanup_terminals(&wb, vcx);
}

struct FakeSpeechProvider {
    sender: std::sync::Mutex<Option<async_channel::Sender<crate::speech::SpeechToTextEvent>>>,
    last_language: std::sync::Mutex<Option<String>>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl FakeSpeechProvider {
    fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            sender: std::sync::Mutex::new(None),
            last_language: std::sync::Mutex::new(None),
            cancelled: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        })
    }

    fn emit(&self, status: crate::speech::SpeechToTextStatus, text: Option<&str>) {
        let tx = self.sender.lock().unwrap().clone().expect("speech session started");
        tx.send_blocking(crate::speech::SpeechToTextEvent {
            status,
            text: text.map(str::to_string),
        })
        .unwrap();
    }

    fn cancel_count(&self) -> usize {
        self.cancelled.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl crate::speech::SpeechProvider for FakeSpeechProvider {
    fn display_name(&self) -> &str {
        "Fake Speech"
    }

    fn create_speech_to_text_session(
        &self,
        options: crate::speech::SpeechToTextSessionOptions,
    ) -> crate::speech::SpeechToTextSession {
        let (tx, rx) = async_channel::unbounded();
        *self.sender.lock().unwrap() = Some(tx);
        *self.last_language.lock().unwrap() = options.language;
        let cancelled = self.cancelled.clone();
        crate::speech::SpeechToTextSession::new(rx, move || {
            cancelled.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })
    }
}

#[gpui::test]
fn terminal_dictation_fake_provider_flow_and_menu_keybinding(cx: &mut TestAppContext) {
    use crate::context_menu::MenuEntry;
    use crate::panel::build_terminal_overflow_entries;
    use crate::speech::SpeechToTextStatus;

    let (wb, view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    let fake = FakeSpeechProvider::new();
    wb.update(vcx, |wb, _| {
        wb.speech.clear_providers();
        wb.speech.register_provider("fake", fake.clone());
    });
    view.update(vcx, |v, _| v.test_writes = Some(Vec::new()));

    // Overflow menu shows "Start Dictation" before dictation starts, and "Stop Dictation" with "Escape" once active.
    let start_entry = vcx.update(|_, cx| {
        build_terminal_overflow_entries(cx, false)
            .into_iter()
            .find_map(|e| match e {
                MenuEntry::Action { label, keys, .. } if label == "Start Dictation" => Some((label, keys)),
                _ => None,
            })
    });
    assert_eq!(start_entry, Some(("Start Dictation".to_string(), None)));

    // Start dictation via workbench command.
    wb.update_in(vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.terminal.startVoice", window, cx));
    });
    vcx.run_until_parked();
    assert_eq!(*fake.last_language.lock().unwrap(), Some("en-US".to_string()));

    // Started -> mic decoration appears and terminalDictationInProgress context key is true.
    fake.emit(SpeechToTextStatus::Started, None);
    vcx.run_until_parked();
    assert!(wb.read_with(vcx, |wb, _| wb.terminal_dictation_in_progress()));
    assert!(vcx.debug_bounds("terminal-voice-mic").is_some(), "mic decoration should render");
    let stop_entry = vcx.update(|_, cx| {
        build_terminal_overflow_entries(cx, true)
            .into_iter()
            .find_map(|e| match e {
                MenuEntry::Action { label, keys, .. } if label == "Stop Dictation" => Some((label, keys)),
                _ => None,
            })
    });
    assert_eq!(stop_entry, Some(("Stop Dictation".to_string(), Some("Escape".to_string()))));

    // Partial result -> ghost text renders, nothing written to PTY yet.
    fake.emit(SpeechToTextStatus::Recognizing, Some("Echo dollar sign home"));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("terminal-voice-ghost-text").is_some(), "ghost text should render");
    assert!(view.read_with(vcx, |v, _| v.test_writes.as_ref().unwrap().is_empty()));

    // Final result -> post-processed text with leading space written to PTY, ghost text cleared.
    fake.emit(SpeechToTextStatus::Recognized, Some("Echo dollar sign home."));
    vcx.run_until_parked();
    let written: Vec<String> = view.read_with(vcx, |v, _| {
        v.test_writes
            .as_ref()
            .unwrap()
            .iter()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect()
    });
    assert_eq!(written, vec![" echo $ home"]);
    assert!(vcx.debug_bounds("terminal-voice-ghost-text").is_none(), "ghost text cleared after Recognized");

    // Partial result followed by clicking the mic stops dictation and flushes staged text.
    fake.emit(SpeechToTextStatus::Recognizing, Some("Ls dash la"));
    vcx.run_until_parked();
    let mic_bounds = vcx.debug_bounds("terminal-voice-mic").expect("mic decoration visible");
    vcx.simulate_click(mic_bounds.center(), Modifiers::none());
    vcx.run_until_parked();

    assert!(!wb.read_with(vcx, |wb, _| wb.terminal_dictation_in_progress()));
    assert!(vcx.debug_bounds("terminal-voice-mic").is_none(), "mic decoration hidden after stop");
    assert_eq!(fake.cancel_count(), 1, "speech session cancelled on stop");
    let written: Vec<String> = view.read_with(vcx, |v, _| {
        v.test_writes
            .as_ref()
            .unwrap()
            .iter()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect()
    });
    assert_eq!(written, vec![" echo $ home", " ls - la"]);

    cleanup_terminals(&wb, vcx);
}

#[gpui::test]
fn editor_dictation_fake_provider_inserts_text(cx: &mut TestAppContext) {
    use crate::speech::SpeechToTextStatus;

    let (wb, _view, vcx) = setup_headless_terminal(cx, TerminalSettings::default());
    let fake = FakeSpeechProvider::new();
    let editor = wb.update_in(vcx, |wb, window, cx| {
        wb.speech.clear_providers();
        wb.speech.register_provider("fake", fake.clone());
        assert!(wb.run_command("workbench.action.files.newUntitledFile", window, cx));
        wb.area.active_view().cloned().expect("untitled editor")
    });
    vcx.run_until_parked();

    wb.update_in(vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.editorDictation.start", window, cx));
    });
    vcx.run_until_parked();

    fake.emit(SpeechToTextStatus::Started, None);
    fake.emit(SpeechToTextStatus::Recognizing, Some("hello"));
    vcx.run_until_parked();
    assert_eq!(editor.read_with(vcx, |e, _| e.state.buffer.line(0)), "hello");

    fake.emit(SpeechToTextStatus::Recognized, Some("hello world"));
    vcx.run_until_parked();
    assert_eq!(editor.read_with(vcx, |e, _| e.state.buffer.line(0)), "hello world ");

    wb.update_in(vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.editorDictation.stop", window, cx));
    });
    vcx.run_until_parked();
    assert!(!wb.read_with(vcx, |wb, _| wb.editor_dictation_in_progress()));
    assert_eq!(fake.cancel_count(), 1);

    cleanup_terminals(&wb, vcx);
}

#[gpui::test]
fn create_terminal_editor_and_default_location(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(
        cx,
        fake_cmd_settings(Some(("terminal.integrated.defaultLocation", serde_json::json!("editor")))),
    );

    // `workbench.action.createTerminalEditor` opens a terminal tab in the editor area and focuses it.
    wb.update_in(vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.createTerminalEditor", window, cx));
    });
    vcx.run_until_parked();

    let (first_tab_id, first_view) = wb.read_with(vcx, |wb, cx| {
        assert!(wb.terminals.is_empty(), "terminal editor must not create a panel terminal");
        assert_eq!(wb.area.model.tabs().len(), 1);
        let tab = &wb.area.model.tabs()[0];
        let (id, view) = wb.area.active_terminal().expect("active tab must be a terminal editor");
        assert_eq!(tab.id, id);
        assert_eq!(tab.title, view.read(cx).title());
        assert!(!view.read(cx).icon().is_empty());
        assert!(view.read(cx).instance.pty.is_some());
        (id, view.clone())
    });
    let focused = wb.update_in(vcx, |wb, window, cx| {
        let ctx = wb.context_keys(window, cx);
        assert!(ctx.get_bool("terminalEditorActive"));
        assert!(ctx.get_bool("terminalIsOpen"));
        first_view.focus_handle(cx).is_focused(window)
    });
    assert!(focused, "newly created terminal editor must receive focus");

    // `workbench.action.terminal.new` respects `terminal.integrated.defaultLocation: "editor"`.
    wb.update_in(vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.terminal.new", window, cx));
        assert!(wb.run_command("workbench.action.createTerminalEditorSide", window, cx));
    });
    vcx.run_until_parked();
    wb.read_with(vcx, |wb, _| {
        assert!(wb.terminals.is_empty());
        assert_eq!(wb.area.model.tabs().len(), 3);
    });

    // Closing a terminal editor tab kills its PTY.
    wb.update_in(vcx, |wb, window, cx| {
        wb.close_tab(first_tab_id, window, cx);
    });
    vcx.run_until_parked();
    assert!(first_view.read_with(vcx, |v, _| v.instance.pty.is_none()), "closing terminal editor must kill its PTY");

    wb.update(vcx, |wb, cx| wb.kill_all_terminals(cx));
    vcx.run_until_parked();
}

#[gpui::test]
fn move_terminal_panel_and_editor_keeps_same_pty(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));

    // Create two panel terminals so the panel tabs list is visible for drag-to-editor too.
    wb.update_in(vcx, |wb, window, cx| {
        wb.run_command("workbench.action.terminal.new", window, cx);
        wb.run_command("workbench.action.terminal.new", window, cx);
    });
    vcx.run_until_parked();

    let (second_id, second_view) = wb.read_with(vcx, |wb, cx| {
        assert_eq!(wb.terminals.instance_count(), 2);
        let v = wb.terminals.active_view().unwrap().clone();
        assert!(v.read(cx).instance.pty.is_some());
        (v.read(cx).instance.id, v)
    });

    // Move active panel terminal into editor area: same instance & live PTY.
    wb.update_in(vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.terminal.moveToEditor", window, cx));
    });
    vcx.run_until_parked();
    wb.read_with(vcx, |wb, cx| {
        assert_eq!(wb.terminals.instance_count(), 1);
        let (_, ed_view) = wb.area.active_terminal().expect("moved terminal must be active in editor area");
        assert_eq!(ed_view, &second_view);
        assert_eq!(ed_view.read(cx).instance.id, second_id);
        assert!(ed_view.read(cx).instance.pty.is_some(), "moving to editor must preserve live PTY");
    });

    // Move back into panel: same instance & live PTY.
    wb.update_in(vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.terminal.moveToTerminalPanel", window, cx));
    });
    vcx.run_until_parked();
    wb.read_with(vcx, |wb, cx| {
        assert!(wb.area.model.tabs().is_empty());
        assert_eq!(wb.terminals.instance_count(), 2);
        let panel_view = wb.terminals.active_view().expect("moved terminal must be active in panel");
        assert_eq!(panel_view, &second_view);
        assert_eq!(panel_view.read(cx).instance.id, second_id);
        assert!(panel_view.read(cx).instance.pty.is_some(), "moving back to panel must preserve live PTY");
    });

    // Drag first terminal tab from the panel tabs list into the editor area.
    let first_id = wb.read_with(vcx, |wb, cx| wb.terminals.groups[0].panes[0].read(cx).instance.id);
    let tab0 = vcx.debug_bounds("terminal-tab:0").expect("terminal tab row 0 should render");
    let panel_bounds = vcx.debug_bounds("panel").expect("panel should render");
    let editor_drop = point(panel_bounds.center().x, panel_bounds.origin.y - px(60.0));
    vcx.simulate_mouse_down(tab0.center(), MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(editor_drop, Some(MouseButton::Left), Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("editor-drop-overlay").is_some(), "dragging terminal tab over editor shows drop overlay");
    vcx.simulate_mouse_up(editor_drop, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();

    wb.read_with(vcx, |wb, cx| {
        assert_eq!(wb.terminals.instance_count(), 1);
        let (_, ed_view) = wb.area.active_terminal().expect("dragged terminal must land in editor area");
        assert_eq!(ed_view.read(cx).instance.id, first_id);
        assert!(ed_view.read(cx).instance.pty.is_some(), "dragging to editor must preserve live PTY");
    });

    wb.update(vcx, |wb, cx| wb.kill_all_terminals(cx));
    vcx.run_until_parked();
}

#[gpui::test]
fn new_terminal_window_opens_second_window_and_lifecycle(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let dir = tempfile::tempdir().unwrap();
    write_settings(dir.path(), &fake_cmd_settings(None));
    cx.update(|cx| {
        cx.set_global(ThemeGlobal(load_dark_2026()));
        cx.set_global(UiScale(1.0));
    });
    let main_win = cx.add_window(|window, cx| {
        let mut wb = Workbench::new(None, window, cx);
        wb.user_dir_override = Some(dir.path().to_path_buf());
        wb
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);

    // 1. Open New Terminal Window -> second window opens with a terminal editor.
    let _ = main_win.update(cx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.terminal.newInNewWindow", window, cx));
    });
    cx.run_until_parked();
    let windows = cx.windows();
    assert_eq!(windows.len(), 2, "newInNewWindow must open a second gpui window");
    let aux_handle = windows
        .into_iter()
        .find(|w| *w != gpui::AnyWindowHandle::from(main_win))
        .expect("auxiliary window handle")
        .downcast::<Workbench>()
        .expect("auxiliary window root is Workbench");

    let aux_term_1 = aux_handle
        .read_with(cx, |wb, cx| {
            assert!(wb.auxiliary, "second window must be marked auxiliary");
            let (_, v) = wb.area.active_terminal().expect("auxiliary window must host a terminal editor");
            assert!(v.read(cx).instance.pty.is_some());
            v.clone()
        })
        .unwrap();

    // Closing the auxiliary window without moving kills its terminal.
    let _ = aux_handle.update(cx, |wb, window, cx| {
        assert!(wb.should_close(window, cx));
        window.remove_window();
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    assert!(
        cx.update(|cx| aux_term_1.read(cx).instance.pty.is_none()),
        "closing auxiliary window must kill its terminal"
    );

    // 2. Open another auxiliary window, move its terminal to main panel -> aux window closes, PTY stays alive.
    let _ = main_win.update(cx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.terminal.newInNewWindow", window, cx));
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    let aux_handle_2 = cx
        .windows()
        .into_iter()
        .find(|w| *w != gpui::AnyWindowHandle::from(main_win))
        .unwrap()
        .downcast::<Workbench>()
        .unwrap();
    let moved_id = aux_handle_2
        .read_with(cx, |wb, cx| wb.area.active_terminal().unwrap().1.read(cx).instance.id)
        .unwrap();

    let _ = aux_handle_2.update(cx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.terminal.moveToTerminalPanel", window, cx));
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1, "moving last terminal out of auxiliary window closes it");
    let _ = main_win.read_with(cx, |wb, cx| {
        let v = wb.terminals.active_view().expect("main window panel must receive moved terminal");
        assert_eq!(v.read(cx).instance.id, moved_id);
        assert!(v.read(cx).instance.pty.is_some(), "moved terminal must survive auxiliary window close");
    });

    let _ = main_win.update(cx, |wb, _, cx| wb.kill_all_terminals(cx));
    cx.run_until_parked();
}

#[test]
fn auxiliary_window_bounds_follow_code_oss_rules() {
    use gpui::{Bounds, point, px, size};

    // Centered over a larger main window (`auxiliaryWindowService.ts:349-354`).
    let b = Workbench::auxiliary_window_bounds(Bounds::new(point(px(100.0), px(50.0)), size(px(1440.0), px(900.0))));
    assert_eq!(f32::from(b.origin.x), 100.0 + 720.0 - 512.0);
    assert_eq!(f32::from(b.origin.y), 50.0 + 450.0 - 384.0);
    assert_eq!(f32::from(b.size.width), 1024.0);
    assert_eq!(f32::from(b.size.height), 768.0);

    // Clamped to (0, 0) when main window is smaller than 1024x768.
    let b = Workbench::auxiliary_window_bounds(Bounds::new(point(px(20.0), px(10.0)), size(px(1000.0), px(750.0))));
    assert_eq!(f32::from(b.origin.x), 8.0);
    assert_eq!(f32::from(b.origin.y), 1.0);

    // Offset by +30/+30 when computed origin matches active window origin (`auxiliaryWindowService.ts:356-364`).
    let b = Workbench::auxiliary_window_bounds(Bounds::new(point(px(0.0), px(0.0)), size(px(1000.0), px(750.0))));
    assert_eq!(f32::from(b.origin.x), 30.0);
    assert_eq!(f32::from(b.origin.y), 30.0);
}

#[gpui::test]
fn auxiliary_terminal_window_compact_chrome_title_and_actions(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let dir = tempfile::tempdir().unwrap();
    write_settings(dir.path(), &fake_cmd_settings(None));
    cx.update(|cx| {
        cx.set_global(ThemeGlobal(load_dark_2026()));
        cx.set_global(UiScale(1.0));
    });
    let main_win = cx.add_window(|window, cx| {
        let mut wb = Workbench::new(None, window, cx);
        wb.user_dir_override = Some(dir.path().to_path_buf());
        wb
    });
    cx.run_until_parked();

    let _ = main_win.update(cx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.terminal.newInNewWindow", window, cx));
    });
    cx.run_until_parked();

    let aux_handle = cx
        .windows()
        .into_iter()
        .find(|w| *w != gpui::AnyWindowHandle::from(main_win))
        .expect("auxiliary window handle")
        .downcast::<Workbench>()
        .expect("auxiliary window root is Workbench");

    let mut aux_vcx = gpui::VisualTestContext::from_window(aux_handle.into(), cx);
    aux_vcx.run_until_parked();

    // Compact mode: no tab strip; custom titlebar has app icon, "<term> - edoctsur" title, and editor/layout actions.
    assert!(aux_vcx.debug_bounds("tab-strip").is_none(), "compact aux window must hide editor tab strip");
    assert!(aux_vcx.debug_bounds("aux-title-bar").is_some(), "aux window must render custom title bar");
    assert!(aux_vcx.debug_bounds("aux-app-icon").is_some(), "aux title bar must show app icon at left");
    assert!(aux_vcx.debug_bounds("aux-title-text").is_some(), "aux title bar must show centered window title");
    assert!(aux_vcx.debug_bounds("aux-action-new-terminal").is_some(), "aux title bar must show '+' new terminal button");
    assert!(aux_vcx.debug_bounds("aux-action-launch-profile").is_some(), "aux title bar must show 'v' profile dropdown");
    assert!(aux_vcx.debug_bounds("aux-action-compact").is_some(), "aux title bar must show compact mode toggle");
    assert!(aux_vcx.debug_bounds("aux-action-pin").is_some(), "aux title bar must show always-on-top pin toggle");
    assert!(aux_vcx.debug_bounds("aux-action-more").is_some(), "aux title bar must show '...' more actions");

    let _ = aux_handle.read_with(&aux_vcx, |wb, _| {
        assert!(wb.auxiliary);
        assert!(wb.auxiliary_compact);
        assert!(!wb.auxiliary_always_on_top);
        let term_title = wb.area.model.tabs()[0].title.clone();
        assert_eq!(wb.title(), format!("{term_title} - edoctsur"));
    });

    // Toggling Always on Top updates per-window state (and calls Win32 SetWindowPos on Windows).
    let _ = aux_handle.update(&mut aux_vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.toggleWindowAlwaysOnTop", window, cx));
        assert!(wb.auxiliary_always_on_top);
        assert!(wb.run_command("workbench.action.disableWindowAlwaysOnTop", window, cx));
        assert!(!wb.auxiliary_always_on_top);
        assert!(wb.run_command("workbench.action.enableWindowAlwaysOnTop", window, cx));
        assert!(wb.auxiliary_always_on_top);
        assert!(wb.run_command("workbench.action.toggleWindowAlwaysOnTop", window, cx));
        assert!(!wb.auxiliary_always_on_top);
    });
    let _ = main_win.read_with(cx, |wb, _| {
        assert!(!wb.auxiliary_always_on_top, "always-on-top state must remain per-window");
    });

    // Toggling compact mode off reveals the editor tab strip; toggling back hides it.
    let _ = aux_handle.update(&mut aux_vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.toggleCompactAuxiliaryWindow", window, cx));
    });
    aux_vcx.run_until_parked();
    assert!(aux_vcx.debug_bounds("tab-strip").is_some(), "turning off compact mode must show tab strip");

    let _ = aux_handle.update(&mut aux_vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.toggleCompactAuxiliaryWindow", window, cx));
    });
    aux_vcx.run_until_parked();
    assert!(aux_vcx.debug_bounds("tab-strip").is_none(), "turning compact mode back on must hide tab strip");

    // Opening a second terminal editor in the aux window exits compact mode and reveals the tab strip.
    let _ = aux_handle.update(&mut aux_vcx, |wb, window, cx| {
        assert!(wb.run_command("workbench.action.createTerminalEditor", window, cx));
    });
    aux_vcx.run_until_parked();
    assert!(aux_vcx.debug_bounds("tab-strip").is_some(), "second editor in aux window must exit compact mode");

    let _ = aux_handle.update(&mut aux_vcx, |wb, window, cx| {
        wb.kill_all_terminals(cx);
        window.remove_window();
    });
    cx.run_until_parked();
}
