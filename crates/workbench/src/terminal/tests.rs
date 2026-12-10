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
        window.focus(&view.focus_handle(cx), cx);
        wb.terminals.list.push(view);
        wb.terminals.created = true;
        wb.terminals.active = 0;
        wb
    });
    vcx.run_until_parked();
    let view = wb.read_with(vcx, |wb, _| wb.terminals.list[0].clone());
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
        while !wb.terminals.list.is_empty() {
            wb.kill_terminal(0, cx);
        }
    });
    vcx.run_until_parked();
}

#[gpui::test]
fn terminal_tab_creates_first_terminal(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    assert!(wb.read_with(vcx, |wb, _| wb.terminals.list.is_empty()));

    let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
    vcx.simulate_click(tab.center(), Modifiers::none());
    vcx.run_until_parked();

    let (count, title) = wb.read_with(vcx, |wb, cx| {
        let count = wb.terminals.list.len();
        let title = wb.terminals.list.first().map(|v| v.read(cx).instance.title.clone());
        (count, title)
    });
    cleanup_terminals(&wb, vcx);
    assert!(wb.update_in(vcx, |wb, window, cx| wb.context_keys(window, cx).get_bool("terminalHasBeenCreated")));
    assert_eq!(count, 1);
    assert_eq!(title.as_deref(), Some("Test Cmd"));
}

#[gpui::test]
fn output_reaches_screen(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
    vcx.simulate_click(tab.center(), Modifiers::none());
    vcx.run_until_parked();

    let view = wb.read_with(vcx, |wb, _| wb.terminals.list[0].clone());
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

    let view = wb.read_with(vcx, |wb, _| wb.terminals.list[0].clone());
    view.update(vcx, |v, _| {
        v.instance.pty.as_ref().expect("pty should be running").write(b"exit\r").unwrap();
    });

    let closed = wait_until(vcx, Duration::from_secs(5), |vcx| {
        wb.read_with(vcx, |wb, _| wb.terminals.list.is_empty())
    });
    cleanup_terminals(&wb, vcx);
    assert!(closed, "exit 0 should close the terminal and empty the list");
}

#[gpui::test]
fn exit_nonzero_keeps_message(cx: &mut TestAppContext) {
    let (_dir, wb, vcx) = setup_workbench_with_settings(cx, fake_cmd_settings(None));
    let tab = vcx.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
    vcx.simulate_click(tab.center(), Modifiers::none());
    vcx.run_until_parked();

    let view = wb.read_with(vcx, |wb, _| wb.terminals.list[0].clone());
    view.update(vcx, |v, _| {
        v.instance.pty.as_ref().expect("pty should be running").write(b"exit 3\r").unwrap();
    });

    let expected = format!(
        "The terminal process \"{} '/d', '/q', '/k'\" terminated with exit code: 3.",
        cmd_exe_path().display()
    );
    let got_msg = wait_until(vcx, Duration::from_secs(5), |vcx| {
        view.read_with(vcx, |v, _| v.instance.exit.is_some())
    });
    let (count, exit_msg) = wb.read_with(vcx, |wb, cx| {
        (wb.terminals.list.len(), view.read(cx).instance.exit.clone())
    });
    cleanup_terminals(&wb, vcx);
    assert!(got_msg, "expected exit message within 5s");
    assert_eq!(count, 1, "non-zero exit must keep the terminal open");
    assert_eq!(exit_msg.as_deref(), Some(expected.as_str()));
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
    let exit1 = wb1.read_with(vcx1, |wb, cx| wb.terminals.list.first().and_then(|v| v.read(cx).instance.exit.clone()));
    cleanup_terminals(&wb1, vcx1);
    assert_eq!(
        exit1.as_deref(),
        Some("The terminal process failed to launch: A native exception occurred during launch (Cannot create process, error code: 2).")
    );

    // 2. Missing cwd
    let bad_cwd = "C:\\nonexistent_edoctsur_cwd_999";
    let bad_cwd_settings = fake_cmd_settings(Some(("terminal.integrated.cwd", serde_json::json!(bad_cwd))));
    let (_dir2, wb2, vcx2) = setup_workbench_with_settings(cx, bad_cwd_settings);
    let tab2 = vcx2.debug_bounds("panel-tab:Terminal").expect("Terminal tab should render");
    vcx2.simulate_click(tab2.center(), Modifiers::none());
    vcx2.run_until_parked();
    let exit2 = wb2.read_with(vcx2, |wb, cx| wb.terminals.list.first().and_then(|v| v.read(cx).instance.exit.clone()));
    cleanup_terminals(&wb2, vcx2);
    assert_eq!(
        exit2.as_deref(),
        Some(format!("The terminal process failed to launch: Invalid starting directory \"{bad_cwd}\", review your terminal.integrated.cwd setting.").as_str())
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
    assert_eq!(take_writes(&view, vcx), b"\x1b[B\x1b[B\x1b[B");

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
    assert_eq!(take_writes(&view, vcx), b"\x1bOB\x1bOB\x1bOB");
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
