use super::*;
use crate::exthost::lifecycle::handle_logger;
use crate::lsp::output::MAX_OUTPUT_LINES;
use edoctsur_exthost::uri::file_uri;
use gpui::{AppContext as _, TestAppContext};
use std::path::Path;

fn channels(cx: &mut TestAppContext) -> Entity<OutputChannels> {
    let oc = cx.new(|_| OutputChannels::new());
    cx.update(|cx| cx.set_global(OutputChannelsGlobal(oc.clone())));
    oc
}

fn logger_call(cx: &mut TestAppContext, method: &str, args: Vec<Value>) {
    let req = Request { req: 1, actor: "MainThreadLogger", method: method.into(), args, buffers: vec![] };
    cx.update(|cx| {
        handle_logger(&req, cx);
    });
}

fn register(cx: &mut TestAppContext, path: &Path, id: &str, name: &str, ext: Option<&str>, hidden: bool) {
    let mut dto = json!({"resource": file_uri(path), "id": id, "name": name, "hidden": hidden});
    if let Some(ext) = ext {
        dto["extensionId"] = json!(ext);
    }
    logger_call(cx, "$registerLogger", vec![dto]);
}

fn names(oc: &Entity<OutputChannels>, cx: &mut TestAppContext) -> Vec<String> {
    oc.read_with(cx, |c, _| c.channels().into_iter().map(|c| c.1).collect())
}

fn lines(oc: &Entity<OutputChannels>, id: &str, cx: &mut TestAppContext) -> Vec<String> {
    oc.update(cx, |c, _| {
        c.poll(id);
        c.lines(id).to_vec()
    })
}

#[gpui::test]
fn registered_loggers_become_channels(cx: &mut TestAppContext) {
    let oc = channels(cx);
    let dir = tempfile::tempdir().unwrap();
    let server = dir.path().join("server.log");
    register(cx, &dir.path().join("z.log"), "b.ext.z.log", "Zeta", Some("b.ext"), false);
    register(cx, &server, "a.ext.server.log", "Alpha Server", Some("a.ext"), false);
    register(cx, &dir.path().join("auth.log"), "auth", "Auth: GitHub", None, false);
    register(cx, &dir.path().join("h.log"), "1f2e", "Hidden", Some("a.ext"), true);
    register(cx, &dir.path().join("exthost.log"), "exthost", "Extension Host", None, false);
    // Extension channels first, then core; each group by label.
    assert_eq!(names(&oc, cx), ["Alpha Server", "Zeta", "Auth: GitHub", "Extension Host"]);

    logger_call(cx, "$setVisibility", vec![file_uri(&dir.path().join("h.log")), json!(true)]);
    assert!(names(&oc, cx).contains(&"Hidden".to_string()));
    logger_call(cx, "$setVisibility", vec![file_uri(&dir.path().join("h.log")), json!(false)]);
    assert!(!names(&oc, cx).contains(&"Hidden".to_string()));

    oc.update(cx, |c, _| c.set_active("a.ext.server.log"));
    logger_call(cx, "$deregisterLogger", vec![file_uri(&server)]);
    assert_eq!(names(&oc, cx), ["Zeta", "Auth: GitHub", "Extension Host"]);
    assert_eq!(oc.read_with(cx, |c, _| c.active_id().to_owned()), "b.ext.z.log");
}

#[gpui::test]
fn logger_channel_tails_its_file(cx: &mut TestAppContext) {
    let oc = channels(cx);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.log");
    let id = "a.ext.a.log";
    register(cx, &path, id, "A", Some("a.ext"), false);
    assert!(lines(&oc, id, cx).is_empty());

    std::fs::write(&path, "one\r\n\r\nthr").unwrap();
    assert_eq!(lines(&oc, id, cx), ["one", "", "thr"]);
    // A line, and a character, split across two reads.
    let mut bytes = b"one\r\n\r\nthree \xc3".to_vec();
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(lines(&oc, id, cx), ["one", "", "three "]);
    bytes.extend(b"\xa9\n");
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(lines(&oc, id, cx), ["one", "", "three \u{e9}"]);

    // Clear keeps the read position.
    oc.update(cx, |c, _| c.clear(id));
    assert!(lines(&oc, id, cx).is_empty());
    bytes.extend(b"four\n");
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(lines(&oc, id, cx), ["four"]);

    // Truncation or rotation starts over.
    std::fs::write(&path, "new\n").unwrap();
    assert_eq!(lines(&oc, id, cx), ["new"]);
}

#[gpui::test]
fn invalid_bytes_do_not_move_the_read_position(cx: &mut TestAppContext) {
    let oc = channels(cx);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.log");
    register(cx, &path, "a", "A", None, false);
    std::fs::write(&path, b"x\xff\n").unwrap();
    assert_eq!(lines(&oc, "a", cx), ["x\u{fffd}"]);
    std::fs::write(&path, b"x\xff\ny\n").unwrap();
    assert_eq!(lines(&oc, "a", cx), ["x\u{fffd}", "y"]);
}

#[gpui::test]
fn log_goes_to_the_loggers_channel(cx: &mut TestAppContext) {
    let oc = channels(cx);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.log");
    register(cx, &path, "a.ext.a.log", "A", Some("a.ext"), false);
    logger_call(cx, "$log", vec![file_uri(&path), json!([[4, "careful"]])]);
    let got = lines(&oc, "a.ext.a.log", cx);
    assert_eq!(got.len(), 1, "{got:?}");
    let re = regex::Regex::new(r"^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3} \[warning\] careful$").unwrap();
    assert!(re.is_match(&got[0]), "unexpected log format: {:?}", got[0]);
    let on_disk = std::fs::read_to_string(&path).expect("logger file written");
    assert_eq!(on_disk, format!("{}\n", got[0]));
    // Polling again does not duplicate the logged line.
    assert_eq!(lines(&oc, "a.ext.a.log", cx), got);
    assert!(lines(&oc, EXTENSION_HOST_CHANNEL, cx).is_empty());

    // donotUseFormatters writes raw text without timestamp/level prefix.
    let raw_path = dir.path().join("raw.log");
    logger_call(
        cx,
        "$createLogger",
        vec![file_uri(&raw_path), json!({"id": "raw.log", "name": "Raw", "donotUseFormatters": true})],
    );
    logger_call(cx, "$log", vec![file_uri(&raw_path), json!([[3, "plain text\n"]])]);
    assert_eq!(std::fs::read_to_string(&raw_path).unwrap(), "plain text\n");
    assert_eq!(lines(&oc, "raw.log", cx), ["plain text"]);
}

#[gpui::test]
fn logger_when_context_gates_channel(cx: &mut TestAppContext) {
    let oc = channels(cx);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cond.log");
    let dto = json!({
        "resource": file_uri(&path),
        "id": "cond.log",
        "name": "Conditional",
        "when": "myExt.showLog"
    });
    logger_call(cx, "$registerLogger", vec![dto]);
    assert!(!names(&oc, cx).contains(&"Conditional".to_string()));

    let mut ctx = crate::when::ContextKeys::new();
    ctx.set_bool("myExt.showLog", true);
    oc.update(cx, |c, _| c.sync_when(&ctx));
    assert!(names(&oc, cx).contains(&"Conditional".to_string()));

    ctx.set_bool("myExt.showLog", false);
    oc.update(cx, |c, _| c.sync_when(&ctx));
    assert!(!names(&oc, cx).contains(&"Conditional".to_string()));
}

#[gpui::test]
fn long_channel_keeps_lines_past_max_output_lines(cx: &mut TestAppContext) {
    let oc = channels(cx);
    let total = MAX_OUTPUT_LINES + 50;
    let id = oc.update(cx, |c, _| {
        let id = c.add("Long", ChannelSource::Memory);
        for i in 0..total {
            c.append(&id, &format!("line {i}"));
        }
        id
    });
    let got = lines(&oc, &id, cx);
    assert_eq!(got.len(), total);
    assert_eq!(got.first().map(String::as_str), Some("line 0"));
    assert_eq!(got.last().map(String::as_str), Some(format!("line {}", total - 1).as_str()));
}

#[gpui::test]
fn replace_reads_from_till(cx: &mut TestAppContext) {
    let oc = channels(cx);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.log");
    std::fs::write(&path, "old\n").unwrap();
    let id = oc.update(cx, |c, _| c.add("A", ChannelSource::LogFile { path: path.clone(), read_to: 0 }));
    assert_eq!(lines(&oc, &id, cx), ["old"]);
    std::fs::write(&path, "old\nfresh\n").unwrap();
    oc.update(cx, |c, _| c.update_log_file(&id, 2, Some(4)));
    assert_eq!(oc.read_with(cx, |c, _| c.lines(&id).to_vec()), ["fresh"]);
}

/// Real host and the installed Code Spell Checker. Needs `ACCEPT_EXT_DIR` (an extensions folder
/// holding it), `EDOCTSUR_CODE_OSS`, and a throwaway `APPDATA` whose
/// `edoctsur/User/settings.json` sets `"cSpell.logLevel": "Debug"` (it logs nothing below errors
/// otherwise). Run with `--ignored --nocapture`.
#[gpui::test]
#[ignore]
fn accept_code_spell_checker(cx: &mut TestAppContext) {
    use crate::app::Workbench;
    use crate::colors::ThemeGlobal;
    use crate::exthost::{ExtHostGlobal, ExtHostService, ExtensionsGlobal};
    let dir = PathBuf::from(std::env::var("ACCEPT_EXT_DIR").unwrap());
    let (mut exts, _) = edoctsur_extensions::scan(&[(dir, false)]);
    exts.retain(|e| e.id == "streetsidesoftware.code-spell-checker");
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("note.md");
    std::fs::write(&file, "This is a mispeled wrod.\n").unwrap();

    cx.executor().allow_parking();
    let oc = channels(cx);
    let eh = cx.new(|_| ExtHostService::new());
    let theme = crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json");
    cx.update(|cx| {
        cx.set_global(ThemeGlobal(edoctsur_theme::Theme::load(&theme, "vs-dark").unwrap()));
        cx.set_global(crate::scale::UiScale(1.0));
        cx.set_global(ExtensionsGlobal(exts));
        cx.set_global(ExtHostGlobal(eh.clone()));
    });
    let root = folder.path().to_path_buf();
    let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(Some(root), window, cx));
    wb.update_in(vcx, |wb, window, cx| {
        wb.open_path(file.clone(), false, window, cx);
        wb.layout.panel_visible = true;
        wb.panel_tab = 1;
        cx.notify();
    });
    eh.update(vcx, |s, cx| s.fire("*", cx));
    eh.update(vcx, |s, cx| s.fire("onStartupFinished", cx));
    let wait = |vcx: &mut gpui::VisualTestContext, secs| {
        let started = std::time::Instant::now();
        while started.elapsed() < std::time::Duration::from_secs(secs) {
            vcx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    };
    wait(vcx, 30);
    let client = "streetsidesoftware.code-spell-checker.Code Spell Checker.log";
    let server = "streetsidesoftware.code-spell-checker.Code Spell Checker Server.log";
    let count = |vcx: &mut gpui::VisualTestContext, id: &str| {
        oc.update(vcx, |c, _| {
            c.poll(id);
            c.lines(id).len()
        })
    };
    println!("at startup: client {} server {}", count(vcx, client), count(vcx, server));
    wb.update_in(vcx, |wb, _, cx| wb.show_output_channel(client, cx));
    wait(vcx, 3);
    // Restarting the server is what makes the extension log on the client side.
    let restart = |vcx: &mut gpui::VisualTestContext| {
        wb.update_in(vcx, |wb, window, cx| {
            crate::exthost::commands::execute_and_notify("cSpell.restart", Vec::new(), wb, window, cx)
        });
        wait(vcx, 10);
    };
    let path = oc.read_with(vcx, |c, _| c.logger_of(client).expect("client logger").path.clone());
    restart(vcx);
    let info = count(vcx, client);
    vcx.update(|_, cx| crate::output_view::set_log_level(&path, 5, cx));
    restart(vcx);
    let error = count(vcx, client);
    vcx.update(|_, cx| crate::output_view::set_log_level(&path, 3, cx));
    restart(vcx);
    let back = count(vcx, client);
    println!("client: after restart {info}, at level Error {error}, back at Info {back}; server {}", count(vcx, server));
    assert!(info > 0, "the client channel fills");
    assert_eq!(error, info, "$setLogLevel Error drops info lines");
    assert!(back > error, "$setLogLevel Info lets them through again");
    assert!(count(vcx, server) > 0, "the server channel fills");
}
