//! Tests of the extension editor tab and the install commands.
use super::editor::{Base, Body, PageData, Tab};
use super::tests::{API, item};
use crate::extensions::tests::{Fixture, code, manifest, put, setup, vsix};
use gpui::{Modifiers, MouseButton, TestAppContext};
use serde_json::{Value, json};
use std::path::Path;

fn url(path: &str) -> String {
    format!("{API}/acme/gamma/{path}")
}

/// Open VSX's answers for `acme.gamma`, listed in Popular.
fn gallery_gamma(f: &mut Fixture, contributes: Value) {
    let mut gamma = item("gamma");
    gamma["files"] = json!({"readme": url("1.0.0/file/readme.md"), "changelog": url("1.0.0/file/changelog.md"),
        "manifest": url("1.0.0/file/package.json"), "download": url("1.0.0.vsix")});
    gamma["categories"] = json!(["Other"]);
    gamma["repository"] = json!("https://example.invalid/gamma.git");
    f.page(format!("{API}/acme/gamma"), gamma.clone());
    f.page(super::tests::search_url("", "downloadCount"), json!({"totalSize": 1, "offset": 0, "extensions": [gamma]}));
    f.versions("gamma", &[("1.0.0", false)]);
    let package = manifest("gamma", "1.0.0", json!({"contributes": contributes}));
    let mut pages = f.pages.lock().unwrap();
    pages.insert(url("1.0.0/file/package.json"), package.into_bytes());
    pages.insert(url("1.0.0/file/readme.md"), b"# Gamma\n\n![shot](images/shot.png)\n".to_vec());
    pages.insert(url("1.0.0/file/images/shot.png"), b"png".to_vec());
    pages.insert(url("1.0.0/file/changelog.md"), b"## 1.0.0\n\nFirst.".to_vec());
}

fn page(f: &mut Fixture, id: &str) -> PageData {
    let id = id.to_string();
    let page = f.wb.update(f.cx, |wb, cx| wb.extension_page(&id, cx));
    page.unwrap_or_else(|| panic!("no editor for {id}"))
}

fn active_title(f: &mut Fixture) -> Option<String> {
    f.wb.read_with(f.cx, |wb, _| {
        let model = &wb.area.model;
        model.active().and_then(|id| model.get(id)).map(|t| t.title.clone())
    })
}

fn run(f: &mut Fixture, command: &str) {
    f.wb.update_in(f.cx, |wb, window, cx| assert!(wb.run_command(command, window, cx), "{command} unknown"));
    f.cx.run_until_parked();
}

fn bounds(f: &mut Fixture, selector: &'static str) -> gpui::Bounds<gpui::Pixels> {
    f.cx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} not rendered"))
}

fn contributed() -> Value {
    json!({
        "commands": [{"command": "gamma.run", "title": "Run It", "category": "Gamma"}],
        "keybindings": [{"command": "gamma.run", "key": "ctrl+alt+g"}],
        "configuration": {"title": "Gamma", "properties": {
            "gamma.size": {"type": "number", "default": 4, "description": "How big."},
            "gamma.on": {"type": "boolean"},
        }},
    })
}

#[gpui::test]
fn editor_header(cx: &mut TestAppContext) {
    let mut f = setup(cx, |_, _| {});
    gallery_gamma(&mut f, json!({}));
    f.open_view();
    f.click("ext-row:acme.gamma");
    assert_eq!(active_title(&mut f).as_deref(), Some("Extension: Ext gamma"));

    let header = page(&mut f, "acme.gamma").header;
    assert_eq!((header.name.as_str(), header.publisher.as_str(), header.verified), ("Ext gamma", "acme", true));
    assert_eq!(header.installs.as_deref(), Some("1,234,567"));
    assert_eq!(header.rating, Some((4.5, 9)));
    assert_eq!(header.description, "Does things.");
    assert_eq!(header.actions, ["Install"]);

    let icon = bounds(&mut f, "ext-editor-icon");
    let name = bounds(&mut f, "ext-editor-name");
    let publisher = bounds(&mut f, "ext-editor-publisher");
    let verified = bounds(&mut f, "ext-editor-verified");
    let installs = bounds(&mut f, "ext-editor-installs");
    let rating = bounds(&mut f, "ext-editor-rating");
    let description = bounds(&mut f, "ext-editor-description");
    let install = bounds(&mut f, "ext-action:Install");
    assert!(icon.right() <= name.left());
    assert!(name.bottom() <= publisher.top());
    assert!(publisher.left() < verified.left() && verified.right() < installs.left() && installs.right() < rating.left());
    assert!(publisher.bottom() <= description.top() && description.bottom() <= install.top());

    // Code-OSS shows the identifier beside the tabs, not in the header.
    let info = page(&mut f, "acme.gamma").info;
    assert_eq!(info[0].0, "Marketplace");
    assert_eq!(info[0].1[0], ("Identifier".to_string(), "acme.gamma".to_string()));
    assert_eq!(page(&mut f, "acme.gamma").tabs, ["Details", "Features", "Changelog"]);

    f.click("ext-action:Install");
    assert!(f.ids().contains(&"acme.gamma".to_string()));
    assert_eq!(page(&mut f, "acme.gamma").header.actions, ["Disable", "Uninstall", "Auto Update", "Manage"]);
    assert_eq!(page(&mut f, "acme.gamma").info[0].0, "Installation");
}

#[gpui::test]
fn details_renders_readme_with_relative_images(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "local", "1.0.0", json!({}));
        let dir = user.join("acme.local-1.0.0");
        std::fs::create_dir_all(dir.join("images")).unwrap();
        std::fs::write(dir.join("images/shot.png"), b"png").unwrap();
        std::fs::write(dir.join("README.md"), "![shot](images/shot.png) <img src=\"./images/shot.png\">").unwrap();
    });
    gallery_gamma(&mut f, json!({}));
    f.open_view();

    // Its own image cache: one left by an earlier run would be used instead of asking.
    let cache = f.dir.path().join("icons");
    f.wb.update(f.cx, |wb, _| wb.extensions.icon_cache = cache);
    f.query("@popular");
    f.click("ext-row:acme.gamma");
    let Body::Markdown { base, .. } = page(&mut f, "acme.gamma").body else { panic!("no readme") };
    assert_eq!(base, Base::Url(url("1.0.0/file/")));
    assert_eq!(f.asked("/1.0.0/file/images/shot.png"), 1);
    assert!(f.shown("ext-image:images/shot.png"));

    run_open(&mut f, "acme.local");
    let Body::Markdown { base, .. } = page(&mut f, "acme.local").body else { panic!("no readme") };
    let Base::Folder(folder) = base else { panic!("installed readmes read from the folder") };
    assert_eq!(folder, f.user_dir().join("acme.local-1.0.0"));
    assert!(f.shown("ext-image:images/shot.png") && f.shown("ext-image:./images/shot.png"));
}

fn run_open(f: &mut Fixture, id: &str) {
    let id = id.to_string();
    f.wb.update_in(f.cx, |wb, window, cx| wb.open_extension(&id, false, window, cx));
    f.cx.run_until_parked();
}

#[test]
fn readme_images_never_leave_their_base() {
    let folder = Base::Folder(Path::new("/ext").to_path_buf());
    assert_eq!(folder.image("../secret.png"), None);
    assert_eq!(folder.image("/etc/secret.png"), None);
    assert_eq!(folder.image("file:///secret.png"), None);
    assert_eq!(folder.image("https://example.invalid/a.png"), None);
    assert!(folder.image("./a/b.png").is_some());
    let gallery = Base::Url(url("1.0.0/file/"));
    assert_eq!(gallery.image("https://example.invalid/a.png"), None);
    assert_eq!(gallery.image("//example.invalid/a.png"), None);
    assert_eq!(gallery.image("../../../../other/a.png"), None);
}

#[gpui::test]
fn features_tab_lists_contributions(cx: &mut TestAppContext) {
    let mut f = setup(cx, |_, _| {});
    gallery_gamma(&mut f, contributed());
    f.open_view();
    f.click("ext-row:acme.gamma");
    f.click("ext-tab:Features");
    let Body::Features(features) = page(&mut f, "acme.gamma").body else { panic!("no features") };
    assert_eq!(features.iter().map(|f| f.label).collect::<Vec<_>>(), ["Commands", "Settings"]);
    assert_eq!(features[0].headers, ["ID", "Title", "Keyboard Shortcuts", "Menu Contexts"]);
    assert_eq!(features[0].rows, [["gamma.run", "Run It", "Ctrl+Alt+G", "commandPalette"]]);
    assert_eq!(features[1].headers, ["ID", "Description", "Default"]);
    assert_eq!(features[1].rows, [["gamma.on", "", "false"], ["gamma.size", "How big.", "4"]]);
    assert!(f.shown("ext-feature:Commands") && f.shown("ext-feature:Settings"));
}

#[gpui::test]
fn changelog_tab(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| put(user, "local", "1.0.0", json!({"extensionDependencies": ["acme.other"]})));
    gallery_gamma(&mut f, json!({}));
    f.open_view();
    f.query("@popular");
    f.click("ext-row:acme.gamma");
    f.click("ext-tab:Changelog");
    let Body::Markdown { text, .. } = page(&mut f, "acme.gamma").body else { panic!("no changelog") };
    assert_eq!(text, "## 1.0.0\n\nFirst.");

    // No changelog file: no tab; no readme: Code-OSS's text.
    run_open(&mut f, "acme.local");
    let page = page(&mut f, "acme.local");
    assert_eq!(page.tabs, ["Details", "Features", "Dependencies"]);
    assert!(matches!(page.body, Body::Nothing("No README available.")), "{:?}", page.body);
}

#[gpui::test]
fn install_vsix_command(cx: &mut TestAppContext) {
    let mut f = setup(cx, |_, _| {});
    let file = f.dir.path().join("gamma.vsix");
    let other = f.dir.path().join("notes.txt");
    std::fs::write(&file, vsix(&[("extension/package.json", &manifest("gamma", "1.0.0", json!({})))])).unwrap();
    std::fs::write(&other, "not an extension").unwrap();
    f.wb.update(f.cx, |wb, _| wb.extensions.vsix_picked = vec![other.clone(), file.clone()]);
    run(&mut f, "workbench.extensions.action.installVSIX");
    assert!(f.ids().contains(&"acme.gamma".to_string()));
    assert_eq!(f.notifications(), ["Completed installing extension."], "the .txt was never read");

    let bad = f.dir.path().join("bad.vsix");
    std::fs::write(&bad, "junk").unwrap();
    f.wb.update(f.cx, |wb, _| wb.extensions.vsix_picked = vec![bad]);
    run(&mut f, "workbench.extensions.action.installVSIX");
    assert!(f.notifications().iter().any(|n| n.starts_with("bad.vsix: ")), "{:?}", f.notifications());
}

#[gpui::test]
fn explorer_offers_to_install_a_vsix(cx: &mut TestAppContext) {
    let mut f = setup(cx, |_, _| {});
    let folder = f.dir.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("gamma.vsix"), vsix(&[("extension/package.json", &manifest("gamma", "1.0.0", json!({})))])).unwrap();
    f.wb.update(f.cx, |wb, cx| {
        wb.folder = Some(folder.clone());
        wb.explorer = Some(crate::explorer::ExplorerState::new(folder.clone(), cx));
        wb.layout.sidebar_visible = true;
        wb.layout.sidebar_width = Some(300.0);
        cx.notify();
    });
    f.cx.run_until_parked();
    let row = bounds(&mut f, "explorer-row:gamma.vsix");
    f.cx.simulate_mouse_down(row.center(), MouseButton::Right, Modifiers::none());
    f.cx.run_until_parked();
    assert_eq!(f.menu(), [("Install Extension VSIX".to_string(), true)]);
    f.choose("Install Extension VSIX");
    assert!(f.ids().contains(&"acme.gamma".to_string()));
}

#[gpui::test]
fn install_by_id_rejects_garbage(cx: &mut TestAppContext) {
    let mut f = setup(cx, |_, _| {});
    run(&mut f, "edoctsur.installExtensionById");
    f.cx.simulate_input("not an id");
    f.cx.simulate_keystrokes("enter");
    f.cx.run_until_parked();
    assert_eq!(f.notifications(), ["Invalid extension id: not an id"]);
    assert_eq!(f.asked(""), 0, "nothing is asked of Open VSX");
}

#[gpui::test]
fn extensions_install_by_command(cx: &mut TestAppContext) {
    let mut f = setup(cx, |_, _| {});
    f.versions("gamma", &[("1.0.0", false)]);
    let mut gamma = item("gamma");
    gamma["files"] = json!({"download": url("1.0.0.vsix"), "manifest": url("1.0.0.json")});
    f.page(format!("{API}/acme/gamma"), gamma);
    let call = |f: &mut Fixture, arg: Value| {
        let task = f.wb.update_in(f.cx, |wb, window, cx| {
            crate::exthost::commands::execute("workbench.extensions.installExtension", vec![arg], wb, window, cx)
        });
        f.cx.run_until_parked();
        f.cx.foreground_executor().clone().block_on(task)
    };
    assert_eq!(call(&mut f, json!("acme.gamma")), Ok(Value::Null));
    assert!(f.ids().contains(&"acme.gamma".to_string()));
    assert_eq!(call(&mut f, json!("nope")), Err("Invalid extension id: nope".to_string()));
}

#[gpui::test]
fn show_and_update_commands(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| put(user, "alpha", "1.0.0", json!({})));
    run(&mut f, "workbench.extensions.action.installedExtensions");
    assert_eq!(f.typed(), "@installed ");
    run(&mut f, "workbench.extensions.action.showRecommendedExtensions");
    assert_eq!(f.typed(), "@recommended ");
    run(&mut f, "workbench.extensions.action.checkForUpdates");
    let dialog = f.wb.read_with(f.cx, |wb, _| wb.dialog.as_ref().map(|d| d.message.clone()));
    assert_eq!(dialog.as_deref(), Some("All extensions are up to date."));
    run(&mut f, "workbench.extensions.action.updateAllExtensions");
    for id in ["installVSIX", "installedExtensions", "showRecommendedExtensions", "checkForUpdates", "updateAllExtensions"] {
        let id = format!("workbench.extensions.action.{id}");
        assert!(crate::commands::COMMANDS.iter().any(|c| c.id == id), "{id} is not in the palette");
    }
}

#[test]
fn tabs_default_to_details() {
    assert_eq!(Tab::default(), Tab::Details);
}

#[gpui::test]
fn publisher_display_name_is_stored_at_install(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| put(user, "alpha", "1.0.0", json!({})));
    f.versions("gamma", &[("1.0.0", false)]);
    let mut gamma = item("gamma");
    // Only the extension's own URL names the publisher.
    gamma["namespaceDisplayName"] = json!("Acme Co");
    gamma["files"] = json!({"download": url("1.0.0.vsix"), "manifest": url("1.0.0.json")});
    f.page(format!("{API}/acme/gamma"), gamma);
    f.open_view();
    assert_eq!(f.entry("acme.alpha").publisher_name, "acme", "an old install shows the publisher id");

    f.installed.update(f.cx, |s, cx| s.install_id("acme.gamma", false, cx)).detach();
    f.cx.run_until_parked();
    let entry = f.entry("acme.gamma");
    assert_eq!((entry.publisher.as_str(), entry.publisher_name.as_str()), ("acme", "Acme Co"));
    assert_eq!(f.entry("acme.alpha").publisher_name, "Acme Co", "the name is the publisher's");

    f.click("ext-row:acme.gamma");
    assert_eq!(page(&mut f, "acme.gamma").header.publisher, "Acme Co");
    f.results("acme", "relevance", &["gamma"]);
    f.click("ext-editor-publisher");
    assert_eq!(f.typed(), "publisher:\"Acme Co\"");
    f.cx.executor().advance_clock(std::time::Duration::from_millis(500));
    f.cx.run_until_parked();
    assert_eq!(f.rows(), [("Marketplace", vec!["acme.gamma".to_string()])]);
}

#[gpui::test]
fn activation_times_show_until_the_host_exits(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "alpha", "1.0.0", code());
    });
    f.eh.update(f.cx, |s, cx| s.fire("*", cx));
    f.cx.run_until_parked();
    f.ready();
    f.open_view();
    assert!(!f.shown("ext-activation:acme.alpha"));

    f.activated("acme.alpha", 12, 30);
    assert_eq!(f.eh.read_with(f.cx, |s, _| s.activation("acme.alpha").map(|a| a.total())), Some(42));
    assert!(f.shown("ext-activation:acme.alpha"));

    f.click("ext-row:acme.alpha");
    f.click("ext-tab:Features");
    let Body::Features(features) = page(&mut f, "acme.alpha").body else { panic!("no features") };
    assert_eq!(features[0].label, "Runtime Status");
    assert_eq!(features[0].markdown, "### Activation\n\nActivated on Startup: `30ms`");

    f.exit();
    assert!(!f.shown("ext-activation:acme.alpha"));
}

#[gpui::test]
fn an_empty_recommended_pane_stays_open_beside_installed_ones(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| put(user, "alpha", "1.0.0", json!({})));
    f.open_view();
    assert!(f.shown("ext-open:Recommended"));
}

#[gpui::test]
fn an_empty_recommended_pane_folds_when_nothing_is_installed(cx: &mut TestAppContext) {
    let mut f = setup(cx, |_, _| {});
    f.open_view();
    assert!(!f.shown("ext-open:Recommended"));
}

#[gpui::test]
fn running_extensions_lists_activated_by_time(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "alpha", "1.0.0", code());
        put(user, "beta", "1.0.0", code());
    });
    f.eh.update(f.cx, |s, cx| s.fire("*", cx));
    f.cx.run_until_parked();
    f.ready();
    f.activated("acme.alpha", 1, 2);
    f.activated("acme.beta", 10, 20);
    run(&mut f, "workbench.action.showRuntimeExtensions");
    assert_eq!(active_title(&mut f).as_deref(), Some("Running Extensions"));

    let listed = |f: &mut Fixture| f.wb.read_with(f.cx, |wb, cx| wb.running_extensions(cx));
    let rows = listed(&mut f);
    assert_eq!(
        rows.iter().map(|r| (r.id.as_str(), r.time.as_str())).collect::<Vec<_>>(),
        [("acme.beta", "Startup Activation: 30ms"), ("acme.alpha", "Startup Activation: 3ms")]
    );
    assert_eq!(rows[0].why, "Activated by acme.beta on start-up");
    let (beta, alpha) = (bounds(&mut f, "running-row:acme.beta"), bounds(&mut f, "running-row:acme.alpha"));
    assert!(beta.bottom() <= alpha.top());

    f.cx.simulate_mouse_down(beta.center(), MouseButton::Right, Modifiers::none());
    f.cx.run_until_parked();
    assert_eq!(f.menu(), [("Copy id (acme.beta)".to_string(), true), ("-".to_string(), false), ("Disable".to_string(), true)]);

    f.exit();
    assert!(listed(&mut f).is_empty());
}
