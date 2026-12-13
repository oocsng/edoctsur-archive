use super::list::{Entry, install_count, panes, rating_label};
use super::PaneData;
use crate::context_menu::MenuEntry;
use crate::editor_area::TabContent;
use crate::extensions::tests::{Fixture, code, manifest, put, setup, vsix};
use gpui::{Modifiers, MouseButton, TestAppContext, px};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub(super) const API: &str = "https://open-vsx.org/api";

pub(super) fn gallery_request(mut criteria: Vec<Value>, page_number: u32, page_size: u32, sort_by: u32) -> Value {
    criteria.push(json!({"filterType": 8, "value": "Microsoft.VisualStudio.Code"}));
    criteria.push(json!({"filterType": 12, "value": "4096"}));
    json!({
        "filters": [{
            "criteria": criteria,
            "pageNumber": page_number,
            "pageSize": page_size,
            "sortBy": sort_by,
            "sortOrder": 0,
        }],
        "assetTypes": [],
        "flags": 950,
    })
}

pub(super) fn gallery_item(name: &str) -> Value {
    json!({
        "extensionName": name,
        "displayName": format!("Ext {name}"),
        "shortDescription": "Does things.",
        "flags": "validated, public",
        "publisher": {"publisherName": "acme", "displayName": "acme", "isDomainVerified": true},
        "versions": [{"version": "1.0.0", "files": []}],
        "statistics": [
            {"statisticName": "install", "value": 1234567.0},
            {"statisticName": "averagerating", "value": 4.3},
            {"statisticName": "ratingcount", "value": 9.0},
        ]
    })
}

pub(super) fn gallery_response(total: usize, items: Vec<Value>) -> Value {
    json!({
        "results": [{
            "extensions": items,
            "resultMetadata": [{
                "metadataType": "ResultCount",
                "metadataItems": [{"name": "TotalCount", "count": total}],
            }]
        }]
    })
}

pub(super) fn search_request(query: &str, sort: &str) -> Value {
    let sort_by = match sort {
        "relevance" => 0,
        "timestamp" => 1,
        "title" => 2,
        "downloadCount" => 4,
        "publishedDate" => 10,
        "rating" => 12,
        other => panic!("unexpected sort {other}"),
    };
    let mut criteria = Vec::new();
    if !query.is_empty() {
        criteria.push(json!({"filterType": 10, "value": query}));
    }
    gallery_request(criteria, 1, 50, sort_by)
}

pub(super) fn item(name: &str) -> Value {
    json!({"namespace": "acme", "name": name, "displayName": format!("Ext {name}"), "description": "Does things.",
        "version": "1.0.0", "downloadCount": 1234567, "averageRating": 4.3, "reviewCount": 9, "verified": true, "files": {}})
}

impl Fixture<'_> {
    pub(super) fn page(&self, url: String, body: Value) {
        self.pages.lock().unwrap().insert(url, body.to_string().into_bytes());
    }

    pub(super) fn gallery_page(&self, req: &Value, body: Value) {
        let key = format!("POST {} {req}", edoctsur_import::gallery::EXTENSION_QUERY_URL);
        self.pages.lock().unwrap().insert(key, body.to_string().into_bytes());
    }

    pub(super) fn posted_total(&self) -> usize {
        self.posted.lock().unwrap().len()
    }

    pub(super) fn posted_matching(&self, req: &Value) -> usize {
        self.posted
            .lock()
            .unwrap()
            .iter()
            .filter(|(url, body)| url == edoctsur_import::gallery::EXTENSION_QUERY_URL && body == req)
            .count()
    }

    pub(super) fn results(&self, query: &str, sort: &str, names: &[&str]) {
        let items: Vec<Value> = names.iter().map(|n| gallery_item(n)).collect();
        let req = search_request(query, sort);
        self.gallery_page(&req, gallery_response(items.len(), items));
    }

    /// What the v2 query answers for `acme.<name>`: `(version, pre_release)`, newest first.
    pub(super) fn versions(&self, name: &str, versions: &[(&str, bool)]) {
        let list: Vec<Value> = versions
            .iter()
            .map(|(v, pre)| json!({"version": v, "preRelease": pre, "verified": true, "timestamp": "2026-01-01T00:00:00Z", "files": {
                "download": format!("{API}/acme/{name}/{v}.vsix"), "manifest": format!("{API}/acme/{name}/{v}.json")}}))
            .collect();
        for (v, _) in versions {
            let package = manifest(name, v, json!({}));
            let mut pages = self.pages.lock().unwrap();
            pages.insert(format!("{API}/acme/{name}/{v}.json"), package.clone().into_bytes());
            pages.insert(format!("{API}/acme/{name}/{v}.vsix"), vsix(&[("extension/package.json", &package)]));
        }
        let query = |platform: &str| format!("{API}/v2/-/query?extensionId=acme.{name}&includeAllVersions=true&targetPlatform={platform}&size=1000&offset=0");
        self.page(query("win32-x64"), json!({"totalSize": 0, "extensions": []}));
        self.page(query("universal"), json!({"totalSize": list.len(), "extensions": list}));
    }

    pub(super) fn open_view(&mut self) {
        self.wb.update_in(self.cx, |wb, window, cx| {
            wb.extensions.icon_cache = std::env::temp_dir().join("edoctsur-test-icons");
            wb.layout.sidebar_width = Some(300.0);
            assert!(wb.run_command("workbench.view.extensions", window, cx), "command unknown");
        });
        self.cx.run_until_parked();
    }

    /// Types into the focused search box and waits out the debounce.
    pub(super) fn query(&mut self, text: &str) {
        self.wb.update(self.cx, |wb, cx| wb.set_extensions_query(text, cx));
        self.cx.run_until_parked();
        self.cx.executor().advance_clock(Duration::from_millis(500));
        self.cx.run_until_parked();
    }

    pub(super) fn panes(&mut self) -> Vec<PaneData> {
        self.wb.update(self.cx, |wb, cx| wb.extension_panes(cx))
    }

    /// `(title, ids)` of each pane, built-ins left out.
    pub(super) fn rows(&mut self) -> Vec<(&'static str, Vec<String>)> {
        self.panes()
            .iter()
            .map(|p| (p.pane.title(), p.entries.iter().filter(|e| !e.id.starts_with("vscode.")).map(|e| e.id.clone()).collect()))
            .collect()
    }

    pub(super) fn entry(&mut self, id: &str) -> Entry {
        self.panes().iter().flat_map(|p| p.entries.iter()).find(|e| e.id == id).cloned().unwrap_or_else(|| panic!("no row {id}"))
    }

    pub(super) fn click(&mut self, selector: &'static str) {
        let bounds = self.cx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} not rendered"));
        self.cx.simulate_click(bounds.center(), Modifiers::none());
        self.cx.run_until_parked();
    }

    pub(super) fn shown(&mut self, selector: &'static str) -> bool {
        self.cx.debug_bounds(selector).is_some()
    }

    pub(super) fn menu(&mut self) -> Vec<(String, bool)> {
        self.wb.read_with(self.cx, |wb, _| {
            wb.context_menu.as_ref().expect("a menu is open").entries.iter()
                .map(|e| match e {
                    MenuEntry::Separator => ("-".into(), false),
                    MenuEntry::Action { label, enabled, .. } => (label.clone(), *enabled),
                    MenuEntry::Toggle { label, checked, enabled, .. } => (mark(label, *checked), *enabled),
                    MenuEntry::Submenu { label, .. } => (label.clone(), true),
                })
                .collect()
        })
    }

    pub(super) fn choose(&mut self, label: &str) {
        self.wb.update_in(self.cx, |wb, window, cx| {
            let menu = wb.context_menu.take().expect("a menu is open");
            let run = menu.entries.iter().filter_map(item_of).find(|(l, _)| l == label);
            run.unwrap_or_else(|| panic!("no menu item {label}")).1(wb, window, cx);
            cx.notify();
        });
        self.cx.run_until_parked();
    }

    pub(super) fn notifications(&mut self) -> Vec<String> {
        self.wb.read_with(self.cx, |wb, _| wb.notifications.items.iter().map(|n| n.message.clone()).collect())
    }

    pub(super) fn asked(&self, part: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|u| u.contains(part)).count()
    }

    pub(super) fn folder_recommending(&mut self, ids: &[&str]) {
        let folder = self.dir.path().join("project");
        std::fs::create_dir_all(folder.join(".vscode")).unwrap();
        let body = format!("// comment\n{}", json!({"recommendations": ids}));
        std::fs::write(folder.join(".vscode/extensions.json"), body).unwrap();
        self.wb.update(self.cx, |wb, cx| {
            wb.folder = Some(folder);
            cx.notify();
        });
    }
}

fn settings_pinned_off(f: &mut Fixture) {
    f.cx.update(|_, cx| {
        let off = json!({"extensions.autoUpdate": false});
        cx.set_global(crate::app::UserSettingsJson(off.as_object().cloned().unwrap()));
    });
}

pub(super) fn two(user: &Path, _: &Path) {
    put(user, "alpha", "1.0.0", json!({}));
    put(user, "beta", "1.0.0", json!({}));
}

#[test]
fn counts_and_ratings_format_as_code_oss() {
    assert_eq!(install_count(0), None);
    assert_eq!(install_count(1000).as_deref(), Some("1000"));
    assert_eq!(install_count(12_999).as_deref(), Some("12K"));
    assert_eq!(install_count(1_234_567).as_deref(), Some("1.2M"));
    assert_eq!(rating_label(4.3), "4.5");
    assert_eq!(rating_label(4.1), "4");
}

#[test]
fn queries_choose_panes() {
    let titles = |query: &str, installed: bool| panes(query, installed).iter().map(|p| p.title()).collect::<Vec<_>>();
    assert_eq!(titles("", true), ["Installed", "Recommended"]);
    assert_eq!(titles("", false), ["Popular", "Recommended"]);
    assert_eq!(titles("@sort:name", true), ["Installed", "Recommended"]);
    assert_eq!(titles("@installed", true), ["Installed"]);
    assert_eq!(titles("@installed foo", true), ["Installed"]);
    assert_eq!(titles("@enabled", true), ["Enabled"]);
    assert_eq!(titles("@disabled", true), ["Disabled"]);
    assert_eq!(titles("@updates", true), ["Available Updates", "Recently Updated"]);
    assert_eq!(titles("@outdated", true), ["Available Updates"]);
    assert_eq!(titles("@builtin", true), ["Features", "Themes", "Programming Languages"]);
    assert_eq!(titles("@builtin git", true), ["Builtin"]);
    assert_eq!(titles("@recommended", true), ["Workspace Recommendations", "Other Recommendations"]);
    assert_eq!(titles("indent", true), ["Marketplace"]);
    assert_eq!(titles("@popular", true), ["Marketplace"]);
    assert_eq!(titles("@recommended foo", true), ["Marketplace"]);
    assert_eq!(titles("@id:esbenp.prettier-vscode", true), ["Marketplace"]);
    assert_eq!(titles("foo @id:esbenp.prettier-vscode", true), ["Marketplace"]);
    assert_eq!(titles("@recentlyUpdated", true), ["Recently Updated"]);
    assert_eq!(titles("@recentlyUpdated alpha", true), ["Recently Updated"]);
    assert_eq!(titles("@workspaceUnsupported", true), ["Disabled in Restricted Mode", "Limited in Restricted Mode"]);
    assert_eq!(titles("@workspaceUnsupported:untrusted", true), ["Disabled in Restricted Mode", "Limited in Restricted Mode"]);
    assert_eq!(titles("@contribute:themes", true), ["Installed"]);
    assert_eq!(titles("@exe:git", true), ["Marketplace"]);
    assert_eq!(titles("@recommended:workspace", true), ["Marketplace"]);
    assert_eq!(titles("@recommended:all", true), ["Marketplace"]);
    assert_eq!(titles("@recommended:keymaps", true), ["Marketplace"]);
    assert_eq!(titles("@recommended:languages", true), ["Marketplace"]);
    assert_eq!(titles("@recommended:remotes", true), ["Marketplace"]);
    assert_eq!(titles("@featured", true), ["Marketplace"]);
    assert_eq!(titles("@tag:rust", true), ["Marketplace"]);
    assert_eq!(titles("@ext:py", true), ["Marketplace"]);
}

#[test]
fn old_versions_read_in_weeks_months_and_years() {
    let ago = |days: u64| crate::terminal::shell_ui::format_from_now(0, days * 24 * 60 * 60 * 1000);
    assert_eq!(ago(1), "1 day ago");
    assert_eq!(ago(14), "2 wks ago");
    assert_eq!(ago(90), "3 mos ago");
    assert_eq!(ago(800), "2 yrs ago");
}

#[gpui::test]
fn command_and_shortcut_open_the_view(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.cx.simulate_keystrokes("ctrl-shift-x");
    f.cx.run_until_parked();
    assert!(f.shown("sidebar-title:Extensions"));
    assert!(f.shown("ext-search"));
    f.cx.simulate_input("alp");
    let text = f.wb.read_with(f.cx, |wb, cx| wb.extensions.input.read(cx).text());
    assert_eq!(text, "alp", "the search box has the focus");
}

#[gpui::test]
fn empty_query_shows_sections(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    let mut beta = item("gamma");
    beta["files"] = json!({});
    f.page(format!("{API}/acme/gamma"), beta);
    f.folder_recommending(&["acme.gamma", "acme.alpha", "ms-python.vscode-pylance"]);
    f.open_view();

    assert_eq!(f.rows(), [("Installed", vec!["acme.alpha".to_string(), "acme.beta".into()]), ("Recommended", vec!["acme.gamma".into(), "ms-python.vscode-pylance".into()])]);
    assert!(f.shown("ext-section:Installed") && f.shown("ext-section:Recommended"));
    assert!(f.shown("ext-count:Installed") && f.shown("ext-row:acme.gamma"));
    assert_eq!(f.entry("ms-python.vscode-pylance").description, "Microsoft-only; use basedpyright (built in).");
    assert!(!f.shown("ext-install:ms-python.vscode-pylance"));
    assert!(f.shown("ext-install:acme.gamma"));
}

#[gpui::test]
fn nothing_installed_shows_popular(cx: &mut TestAppContext) {
    let mut f = setup(cx, |_, _| {});
    f.results("", "downloadCount", &["hot"]);
    f.open_view();
    assert_eq!(f.rows(), [("Popular", vec!["acme.hot".to_string()]), ("Recommended", vec![])]);
    assert!(f.shown("ext-section:Popular") && f.shown("ext-row:acme.hot"));
}

#[gpui::test]
fn at_filters(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.set_enabled("acme.beta", false);
    f.folder_recommending(&["acme.gamma"]);
    f.page(format!("{API}/acme/gamma"), item("gamma"));
    f.open_view();
    let alpha = || "acme.alpha".to_string();
    let beta = || "acme.beta".to_string();

    // Enabled ones first.
    f.query("@installed");
    assert_eq!(f.rows(), [("Installed", vec![alpha(), beta()])]);
    f.query("@installed bet");
    assert_eq!(f.rows(), [("Installed", vec![beta()])]);
    f.query("@enabled");
    assert_eq!(f.rows(), [("Enabled", vec![alpha()])]);
    f.query("@disabled");
    assert_eq!(f.rows(), [("Disabled", vec![beta()])]);
    f.query("@builtin");
    let panes = f.panes();
    assert_eq!(panes.len(), 3);
    assert!(panes.iter().all(|p| !p.entries.is_empty() && p.entries.iter().all(|e| e.id.starts_with("vscode."))));
    f.query("@recommended");
    assert_eq!(f.rows(), [("Workspace Recommendations", vec!["acme.gamma".to_string()]), ("Other Recommendations", vec![])]);
    f.query("@updates");
    assert_eq!(f.rows(), [("Available Updates", vec![]), ("Recently Updated", vec![])]);
    assert_eq!(f.posted_total(), 0, "local queries never reach the gallery");

    for (query, sort) in [
        ("x @sort:installs", "downloadCount"),
        ("x @sort:rating", "rating"),
        ("x @sort:name", "title"),
        ("x @sort:publishedDate", "publishedDate"),
        ("@popular", "downloadCount"),
        ("@recentlyPublished", "publishedDate"),
    ] {
        let text = if query.starts_with('x') { "x" } else { "" };
        f.results(text, sort, &["x"]);
        f.query(query);
        assert_eq!(f.posted_matching(&search_request(text, sort)), 1, "{query}");
        assert_eq!(f.rows(), [("Marketplace", vec!["acme.x".to_string()])], "{query}");
        f.query("");
    }
}

#[gpui::test]
fn typing_searches_gallery_debounced(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.results("indent", "relevance", &["indent"]);
    f.open_view();
    f.cx.simulate_input("indent");
    f.cx.executor().advance_clock(Duration::from_millis(499));
    f.cx.run_until_parked();
    assert_eq!(f.posted_total(), 0);
    f.cx.executor().advance_clock(Duration::from_millis(1));
    f.cx.run_until_parked();
    assert_eq!(f.posted_total(), 1, "one request for all six keystrokes");
    assert_eq!(f.rows(), [("Marketplace", vec!["acme.indent".to_string()])]);
    assert!(f.shown("ext-row:acme.indent") && !f.shown("ext-row:acme.alpha"));
}

#[gpui::test]
fn newer_query_drops_the_older_result(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.results("old", "relevance", &["old"]);
    f.results("new", "relevance", &["new"]);
    f.open_view();
    f.wb.update(f.cx, |wb, cx| {
        wb.extensions.input.update(cx, |i, cx| i.set_text("old", cx));
        wb.search_extensions(cx);
        wb.extensions.input.update(cx, |i, cx| i.set_text("new", cx));
        wb.search_extensions(cx);
    });
    f.cx.run_until_parked();
    assert_eq!(f.rows(), [("Marketplace", vec!["acme.new".to_string()])]);
}

#[gpui::test]
fn row_layout(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.results("row", "relevance", &["row"]);
    f.open_view();
    f.query("row");
    let at = |f: &mut Fixture, s: &'static str| f.cx.debug_bounds(s).unwrap_or_else(|| panic!("{s} not rendered"));
    let row = at(&mut f, "ext-row:acme.row");
    let icon = at(&mut f, "ext-icon:acme.row");
    let name = at(&mut f, "ext-name:acme.row");
    let installs = at(&mut f, "ext-installs:acme.row");
    let rating = at(&mut f, "ext-rating:acme.row");
    let description = at(&mut f, "ext-description:acme.row");
    let verified = at(&mut f, "ext-verified:acme.row");
    let publisher = at(&mut f, "ext-publisher:acme.row");
    let install = at(&mut f, "ext-install:acme.row");
    assert_eq!(row.size.height, px(72.));
    assert_eq!((icon.size.width, icon.size.height), (px(36.), px(36.)));
    assert_eq!(icon.left() - row.left(), px(16.));
    assert_eq!(name.left() - icon.right(), px(16.));
    // Header 20, description, footer 24 + 2: centred in the 72px row.
    assert_eq!(name.size.height, px(20.));
    assert!(installs.left() >= name.right() && rating.left() >= installs.right());
    assert_eq!(row.right() - rating.right(), px(10.), "header padding-right");
    assert_eq!(description.top(), name.bottom());
    assert_eq!(description.left(), name.left());
    assert!(publisher.top() >= description.bottom());
    assert_eq!(verified.left(), name.left(), "the badge comes before the publisher");
    assert!(publisher.left() >= verified.right());
    assert_eq!(row.right() - install.right(), px(2.), "footer padding-right");
    assert!(install.top() >= description.bottom());
}

#[gpui::test]
fn narrow_and_mini_side_bars_shrink_the_icon(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.open_view();
    let width = |f: &mut Fixture, w: f32| {
        f.wb.update(f.cx, |wb, cx| {
            wb.layout.sidebar_width = Some(w);
            cx.notify();
        });
        f.cx.run_until_parked();
        f.cx.debug_bounds("ext-icon:acme.alpha").map(|b| b.size.width)
    };
    assert_eq!(width(&mut f, 300.0), Some(px(36.)));
    assert_eq!(width(&mut f, 250.0), Some(px(24.)));
    assert_eq!(width(&mut f, 200.0), None);
}

fn pictured(user: &Path, _: &Path) {
    put(user, "alpha", "1.0.0", json!({"icon": "i.png"}));
    std::fs::write(user.join("acme.alpha-1.0.0/i.png"), b"png").unwrap();
    put(user, "beta", "1.0.0", json!({}));
}

#[gpui::test]
fn narrow_rows_keep_code_oss_icon_gaps(cx: &mut TestAppContext) {
    let mut f = setup(cx, pictured);
    f.open_view();
    let gap = |f: &mut Fixture, w: f32, [icon, name]: [&'static str; 2]| {
        f.wb.update(f.cx, |wb, cx| {
            wb.layout.sidebar_width = Some(w);
            cx.notify();
        });
        f.cx.run_until_parked();
        let (icon, name) = (f.cx.debug_bounds(icon).unwrap(), f.cx.debug_bounds(name).unwrap());
        name.origin.x - (icon.origin.x + icon.size.width)
    };
    const ALPHA: [&str; 2] = ["ext-icon:acme.alpha", "ext-name:acme.alpha"];
    assert_eq!(gap(&mut f, 300.0, ALPHA), px(16.));
    assert_eq!(gap(&mut f, 250.0, ALPHA), px(24.));
    assert_eq!(gap(&mut f, 250.0, ["ext-icon:acme.beta", "ext-name:acme.beta"]), px(8.));
}

#[gpui::test]
fn a_lone_pane_joins_the_view_title(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.serve("root", "1.0.0", "2026-01-01T00:00:00Z", json!({}));
    f.results("root", "relevance", &["root"]);
    f.open_view();
    assert!(f.shown("sidebar-title:Extensions") && f.shown("ext-section:Installed"));
    f.query("root");
    assert!(f.shown("sidebar-title:Extensions: Marketplace"));
    assert!(!f.shown("ext-section:Marketplace") && f.shown("ext-row:acme.root"));
}

#[gpui::test]
fn install_button_runs_plan(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.serve("root", "1.0.0", "2026-01-01T00:00:00Z", json!({"extensionPack": ["github.copilot"]}));
    f.results("root", "relevance", &["root"]);
    f.open_view();
    f.query("root");
    f.wb.update_in(f.cx, |wb, window, cx| wb.install_extension("acme.root", false, window, cx));
    assert!(f.installed.read_with(f.cx, |s, _| s.is_installing("acme.root")));
    f.cx.run_until_parked();
    assert!(!f.installed.read_with(f.cx, |s, _| s.is_installing("acme.root")));
    assert!(f.shown("ext-manage:acme.root") && !f.shown("ext-install:acme.root"));
    assert!(f.notifications().iter().any(|n| n == "github.copilot: Microsoft-only."), "{:?}", f.notifications());
}

#[gpui::test]
fn a_failed_install_is_reported(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.results("gone", "relevance", &["gone"]);
    f.open_view();
    f.query("gone");
    f.click("ext-install:acme.gone");
    assert!(f.notifications().iter().any(|n| n.contains("Not found on Open VSX.")), "{:?}", f.notifications());
    assert!(f.shown("ext-install:acme.gone"));
}

#[gpui::test]
fn gear_menu_items(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "alpha", "1.0.0", json!({"contributes": {
            "configuration": {"title": "Alpha", "properties": {"alpha.on": {"type": "boolean", "default": true}}},
            "keybindings": [{"command": "alpha.go", "key": "ctrl+alt+g"}]}}));
    });
    f.open_view();
    f.click("ext-manage:acme.alpha");
    let items = |list: &[(&str, bool)]| list.iter().map(|(l, e)| (l.to_string(), *e)).collect::<Vec<_>>();
    assert_eq!(f.menu(), items(&[("Enable", false), ("-", false), ("Disable", true), ("-", false), ("✓ Auto Update", true), ("✓ Auto Update All (From Publisher)", false), ("-", false),
        ("Install Specific Version...", false), ("Uninstall", true),
        ("-", false), ("Copy", true), ("Copy Extension ID", true), ("-", false), ("Settings", true), ("Keyboard Shortcuts", true)]));

    f.choose("Copy Extension ID");
    assert_eq!(f.cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("acme.alpha"));
    f.click("ext-manage:acme.alpha");
    f.choose("Copy");
    assert_eq!(f.cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("Name: alpha\nId: acme.alpha\nDescription: \nVersion: 1.0.0\nPublisher: acme"));

    f.click("ext-manage:acme.alpha");
    f.choose("Settings");
    let results = f.wb.read_with(f.cx, |wb, cx| match wb.area.model.active().and_then(|id| wb.area.content.get(&id)) {
        Some(TabContent::Settings(ed)) => ed.read(cx).results(),
        _ => panic!("Settings is not open"),
    });
    assert_eq!(results, ["alpha.on"]);

    f.click("ext-manage:acme.alpha");
    f.choose("Disable");
    assert!(!f.installed.read_with(f.cx, |s, cx| s.is_enabled("acme.alpha", cx)));
    f.click("ext-manage:acme.alpha");
    assert_eq!(&f.menu()[..3], &items(&[("Enable", true), ("-", false), ("Disable", false)])[..]);
    f.choose("Uninstall");
    assert!(f.installed.read_with(f.cx, |s, _| s.all().iter().all(|e| e.id != "acme.alpha")));
}

#[gpui::test]
fn restart_required_shows_on_the_row_and_in_the_gear(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| put(user, "alpha", "1.0.0", code()));
    f.eh.update(f.cx, |s, cx| s.fire("*", cx));
    f.ready();
    f.eh.update(f.cx, |s, _| s.mark_activated("acme.alpha"));
    f.open_view();
    assert!(!f.shown("ext-restart:acme.alpha"));
    f.set_enabled("acme.alpha", false);
    assert!(f.shown("ext-restart:acme.alpha"));
    assert!(f.shown("activity-badge"), "restart required counts on the activity bar");
    f.click("ext-manage:acme.alpha");
    assert!(f.menu().contains(&("Restart Extensions".into(), true)));
}

#[gpui::test]
fn update_button_and_updates_query(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    settings_pinned_off(&mut f);
    f.serve("alpha", "2.0.0", "2026-01-01T00:00:00Z", json!({}));
    f.check_for_updates();
    f.open_view();
    assert!(f.shown("activity-badge"));
    assert!(f.shown("ext-update:acme.alpha") && !f.shown("ext-update:acme.beta"));
    f.query("@updates");
    assert_eq!(f.rows(), [("Available Updates", vec!["acme.alpha".to_string()]), ("Recently Updated", vec![])]);
    f.click("ext-update:acme.alpha");
    assert_eq!(f.rows(), [("Available Updates", vec![]), ("Recently Updated", vec!["acme.alpha".to_string()])]);
    assert!(!f.shown("activity-badge"));
}

#[gpui::test]
fn channel_switch_and_specific_version(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.versions("alpha", &[("2.0.0", true), ("1.0.0", false), ("0.9.0", false)]);
    f.page(format!("{API}/acme/alpha/win32-x64"), json!({"version": "2.0.0", "preRelease": true, "files": {"download": format!("{API}/acme/alpha/2.0.0.vsix"), "manifest": format!("{API}/acme/alpha/2.0.0.json")}}));
    f.open_view();
    f.click("ext-manage:acme.alpha");
    assert!(f.menu().contains(&("Switch to Pre-Release Version".into(), true)), "{:?}", f.menu());
    assert!(f.menu().contains(&("Install Specific Version...".into(), true)));
    assert!(f.shown("ext-verified:acme.alpha"));
    f.choose("Switch to Pre-Release Version");
    let version = |f: &mut Fixture| f.installed.read_with(f.cx, |s, _| s.all().iter().find(|e| e.id == "acme.alpha").unwrap().manifest["version"].clone());
    assert_eq!(version(&mut f), "2.0.0");
    f.click("ext-manage:acme.alpha");
    assert!(f.menu().contains(&("Switch to Release Version".into(), true)));

    f.choose("Install Specific Version...");
    let labels = f.wb.read_with(f.cx, |wb, _| {
        let quick = wb.quick.as_ref().expect("the version picker is open");
        quick.items.iter().map(|i| (i.label.clone(), i.description.clone().unwrap_or_default())).collect::<Vec<_>>()
    });
    assert_eq!(labels.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), ["2.0.0", "1.0.0", "0.9.0"]);
    assert!(labels[0].1.ends_with("ago (pre-release) (current)"), "{}", labels[0].1);
    f.cx.simulate_keystrokes("down down enter");
    f.cx.run_until_parked();
    assert_eq!(version(&mut f), "0.9.0");
    // A chosen version is pinned: it isn't auto updated.
    f.serve("alpha", "3.0.0", "2026-01-01T00:00:00Z", json!({}));
    f.check_for_updates();
    assert_eq!(version(&mut f), "0.9.0");
}

#[gpui::test]
fn right_click_on_a_gallery_row(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.results("g", "relevance", &["g"]);
    f.versions("g", &[("2.0.0", true), ("1.0.0", false)]);
    f.open_view();
    f.query("g");
    let row = f.cx.debug_bounds("ext-row:acme.g").expect("row");
    f.cx.simulate_mouse_down(row.center(), MouseButton::Right, Modifiers::none());
    f.cx.run_until_parked();
    let labels: Vec<String> = f.menu().into_iter().map(|m| m.0).collect();
    assert_eq!(labels, ["Install", "Install Pre-Release Version", "Install Specific Version...", "-", "Copy", "Copy Extension ID", "Copy Link"]);
    f.choose("Copy Link");
    assert_eq!(f.cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("https://open-vsx.org/extension/acme/g"));
}

#[gpui::test]
fn offline_error_row(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.open_view();
    // The gallery answered with an error.
    f.query("zzz");
    let message = |f: &mut Fixture| f.panes()[0].message.clone().map(|m| m.1).unwrap_or_default();
    assert_eq!(message(&mut f), "Error while fetching extensions. HTTP 404");
    assert!(f.shown("ext-message:Marketplace"));
    // No network at all.
    f.installed.update(f.cx, |s, _| {
        s.set_fetch(Arc::new(|_: &str| Err("io: host not found".into())));
        s.set_post(Arc::new(|_: &str, _: &[u8]| Err("io: host not found".into())));
    });
    f.query("qqq");
    assert_eq!(message(&mut f), "Unable to search the Marketplace when offline, please check your network connection.");
    f.query("alph");
    assert_eq!(message(&mut f), "Unable to search the Marketplace when offline, please check your network connection. Showing local extensions.");
    assert_eq!(f.rows(), [("Marketplace", vec!["acme.alpha".to_string()])]);
    f.query("");
    assert_eq!(f.rows()[0], ("Installed", vec!["acme.alpha".to_string(), "acme.beta".into()]));
}

#[gpui::test]
fn filter_and_clear_buttons(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.open_view();
    f.click("ext-filter");
    let labels: Vec<String> = f.menu().into_iter().map(|m| m.0).collect();
    assert_eq!(labels, ["Featured", "Most Popular", "Recommended", "Recently Published", "-", "Category", "-", "Installed", "Updates", "Built-in", "Enabled", "Disabled", "Workspace Unsupported", "-", "Sort By"]);
    f.choose("Enabled");
    f.cx.executor().advance_clock(Duration::from_millis(500));
    f.cx.run_until_parked();
    assert_eq!(f.rows()[0].0, "Enabled");
    f.click("ext-clear");
    assert_eq!(f.rows()[0].0, "Installed");
}

#[gpui::test]
fn uninstalling_a_dependency_asks_first(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "base", "1.0.0", json!({}));
        put(user, "user", "1.0.0", json!({"extensionDependencies": ["acme.base"]}));
    });
    f.open_view();
    let installed = |f: &mut Fixture| f.installed.read_with(f.cx, |s, _| s.all().iter().filter(|e| !e.builtin).count());
    let answer = |f: &mut Fixture, button: usize| {
        f.wb.update_in(f.cx, |wb, window, cx| wb.close_dialog(Some(button), window, cx));
        f.cx.run_until_parked();
    };
    f.click("ext-manage:acme.base");
    f.choose("Uninstall");
    answer(&mut f, 1);
    assert_eq!(installed(&mut f), 2);
    f.click("ext-manage:acme.base");
    f.choose("Uninstall");
    answer(&mut f, 0);
    assert_eq!(installed(&mut f), 0);
}

#[gpui::test]
fn scrolling_to_the_end_fetches_the_next_page(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    let items = |from: usize, to: usize| (from..to).map(|i| gallery_item(&format!("p{i}"))).collect::<Vec<_>>();
    let first = gallery_request(vec![json!({"filterType": 10, "value": "many"})], 1, 50, 0);
    let second = gallery_request(vec![json!({"filterType": 10, "value": "many"})], 2, 50, 0);
    f.gallery_page(&first, gallery_response(51, items(0, 50)));
    f.gallery_page(&second, gallery_response(51, items(50, 51)));
    f.open_view();
    f.query("many");
    assert_eq!(f.rows()[0].1.len(), 50);
    assert_eq!(f.posted_matching(&second), 0);
    f.wb.update(f.cx, |wb, cx| {
        wb.extensions.scroll_to(super::list::Pane::Marketplace, 49);
        cx.notify();
    });
    f.cx.run_until_parked();
    assert_eq!(f.posted_matching(&second), 1);
    assert_eq!(f.rows()[0].1.len(), 51);
}

#[gpui::test]
fn section_headers_collapse(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.open_view();
    let header = f.cx.debug_bounds("ext-section:Installed").expect("header");
    assert_eq!(header.size.height, px(28.), "Modern UI pane header, as the explorer's");
    f.click("ext-section:Installed");
    assert!(!f.shown("ext-row:acme.alpha"));
    f.click("ext-section:Installed");
    assert!(f.shown("ext-row:acme.alpha"));
}

// ---- follow-up: keybindings, pre-release, title menu, filters, suggestions, themes, enablement ----

impl Fixture<'_> {
    /// Loads what the installed extensions contribute, as startup does.
    fn contribute(&mut self) {
        let installed = self.installed.clone();
        self.cx.update(|_, cx| {
            let all = installed.read(cx).all().to_vec();
            cx.set_global(crate::app::ContributionsGlobal(edoctsur_extensions::contributions(&all)));
            crate::reload::apply_contributions(cx);
        });
        self.cx.run_until_parked();
    }

    /// Opens the gear menu of a row.
    fn gear(&mut self, selector: &'static str) {
        self.wb.update(self.cx, |wb, cx| {
            wb.context_menu = None;
            cx.notify();
        });
        self.cx.run_until_parked();
        self.click(selector);
    }

    fn labels(&mut self) -> Vec<String> {
        self.menu().into_iter().map(|(label, _)| label).filter(|l| l != "-").collect()
    }

    fn offered(&mut self, label: &str) -> Option<bool> {
        self.menu().into_iter().find(|(l, _)| l == label).map(|(_, on)| on)
    }

    /// The items of the open menu's `parent` submenu.
    pub(super) fn submenu(&mut self, parent: &str) -> Vec<String> {
        self.wb.read_with(self.cx, |wb, _| {
            let menu = wb.context_menu.as_ref().expect("a menu is open");
            let entries = menu.entries.iter().find_map(|e| match e {
                MenuEntry::Submenu { label, entries } if label == parent => Some(entries),
                _ => None,
            });
            entries.unwrap_or_else(|| panic!("no submenu {parent}")).iter().filter_map(item_of).map(|(label, _)| label).collect()
        })
    }

    fn choose_sub(&mut self, parent: &str, wanted: &str) {
        self.wb.update_in(self.cx, |wb, window, cx| {
            let menu = wb.context_menu.take().expect("a menu is open");
            let run = menu
                .entries
                .iter()
                .find_map(|e| match e {
                    MenuEntry::Submenu { label, entries } if label == parent => Some(entries),
                    _ => None,
                })
                .and_then(|entries| entries.iter().filter_map(item_of).find(|(label, _)| label == wanted));
            run.unwrap_or_else(|| panic!("no menu item {parent} > {wanted}")).1(wb, window, cx);
            cx.notify();
        });
        self.cx.run_until_parked();
    }

    pub(super) fn ids(&mut self) -> Vec<String> {
        self.rows().into_iter().flat_map(|(_, ids)| ids).collect()
    }

    fn is_on(&mut self, id: &str) -> bool {
        let installed = self.installed.clone();
        self.cx.update(|_, cx| installed.read(cx).is_enabled(id, cx))
    }

    fn open_folder(&mut self, name: &str) {
        let folder = self.dir.path().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        self.eh.update(self.cx, |s, _| s.set_folder(Some(folder.clone())));
        self.wb.update(self.cx, |wb, cx| {
            wb.folder = Some(folder);
            cx.notify();
        });
        self.cx.run_until_parked();
    }

    pub(super) fn typed(&mut self) -> String {
        self.wb.read_with(self.cx, |wb, cx| wb.extensions.input.read(cx).text())
    }

    fn details(&self, name: &str, latest_is_pre: bool, has_pre: bool, extra: Value) {
        let mut body = item(name);
        body["preRelease"] = json!(latest_is_pre);
        body["allVersions"] = json!({"latest": "x", "1.0.0": "x"});
        if has_pre {
            body["allVersions"]["pre-release"] = json!("x");
        }
        for (key, value) in extra.as_object().into_iter().flatten() {
            body[key] = value.clone();
        }
        self.page(format!("{API}/acme/{name}"), body);
    }
}

fn item_of(entry: &MenuEntry) -> Option<(String, crate::context_menu::MenuAction)> {
    match entry {
        MenuEntry::Action { label, run, .. } => Some((label.clone(), run.clone())),
        MenuEntry::Toggle { label, checked, run, .. } => Some((mark(label, *checked), run.clone())),
        _ => None,
    }
}

/// A toggle reads "✓ Label" while on.
fn mark(label: &str, checked: bool) -> String {
    if checked { format!("✓ {label}") } else { label.to_string() }
}

fn keyed(user: &Path, _: &Path) {
    put(user, "keys", "1.0.0", json!({"displayName": "Acme Keys", "contributes": {
        "commands": [{"command": "keys.run", "title": "Run Keys", "category": "Keys"}, {"command": "keys.idle", "title": "Idle"}],
        "keybindings": [{"command": "keys.run", "key": "ctrl+alt+9"}]}}));
}

#[gpui::test]
fn keyboard_shortcuts_gear_item_lists_the_extension_bindings(cx: &mut TestAppContext) {
    let mut f = setup(cx, keyed);
    f.contribute();
    f.open_view();
    f.gear("ext-manage:acme.keys");
    f.choose("Keyboard Shortcuts");
    let editor = f.wb.read_with(f.cx, |wb, _| {
        wb.area.content.values().find_map(|c| match c {
            TabContent::Keybindings(e) => Some(e.clone()),
            _ => None,
        })
    });
    let editor = editor.expect("the Keyboard Shortcuts editor");
    let rows: Vec<(String, Option<String>, Option<String>, &str)> = editor.read_with(f.cx, |e, _| {
        e.visible_rows().iter().map(|r| (r.command.clone(), r.label.clone(), r.keys.clone(), r.source.label())).collect()
    });
    assert_eq!(rows, [
        ("keys.run".to_string(), Some("Keys: Run Keys".to_string()), Some("ctrl-alt-9".to_string()), "Extension"),
        ("keys.idle".to_string(), Some("Idle".to_string()), None, "Extension"),
    ]);
    assert!(f.shown("keybinding-source:Acme Keys"), "the source column names the extension");
}

#[gpui::test]
fn rows_with_a_pre_release_get_the_install_dropdown(cx: &mut TestAppContext) {
    let mut f = setup(cx, |_, _| {});
    f.results("acme", "relevance", &["one", "two"]);
    f.details("one", false, true, json!({}));
    f.details("two", false, false, json!({}));
    f.open_view();
    f.query("acme");
    assert!(f.shown("ext-install:acme.two") && !f.shown("ext-install-more:acme.two"));
    f.click("ext-install-more:acme.one");
    assert_eq!(f.labels(), ["Install Release Version", "Install Pre-Release Version"]);
    assert_eq!((f.asked("/acme/one"), f.asked("/acme/two")), (1, 1), "one request per row, cached");
    assert_eq!(f.asked("/v2/-/query"), 0);
}

#[gpui::test]
fn an_extension_with_only_pre_releases_installs_the_pre_release(cx: &mut TestAppContext) {
    let mut f = setup(cx, |_, _| {});
    f.results("acme", "relevance", &["one"]);
    f.details("one", true, true, json!({}));
    f.page(
        format!("{API}/v2/-/query?extensionId=acme.one&includeAllVersions=true&size=20"),
        json!({"totalSize": 1, "extensions": [{"version": "2.0.0", "preRelease": true}]}),
    );
    f.open_view();
    f.query("acme");
    assert!(f.shown("ext-install-pre:acme.one") && !f.shown("ext-install-more:acme.one"));
}

#[gpui::test]
fn the_activity_item_focuses_the_search_box(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.click("activity:extensions");
    f.cx.simulate_input("alp");
    assert_eq!(f.typed(), "alp");
}

#[gpui::test]
fn title_more_menu_matches_code_oss(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.open_view();
    assert!(f.shown("ext-refresh"));
    f.click("ext-more");
    assert_eq!(f.labels(), [
        "Views", "Check for Extension Updates", "Update All Extensions", "Disable Auto Update for Extensions",
        "Enable All Extensions", "Disable All Installed Extensions", "Show Running Extensions", "Start Extension Bisect", "Install from VSIX...",
    ]);
    assert_eq!(f.offered("Update All Extensions"), Some(false));
    let anchor = f.wb.read_with(f.cx, |wb, _| wb.context_menu.as_ref().and_then(|m| m.anchor).map(|a| (a.owner, a.align_right)));
    assert_eq!(anchor, Some(("ext-more", false)), "drops left-aligned from the button");
    f.choose("Disable All Installed Extensions");
    assert!(!f.is_on("acme.alpha") && !f.is_on("acme.beta"));
    f.click("ext-more");
    f.choose("Enable All Extensions");
    assert!(f.is_on("acme.alpha") && f.is_on("acme.beta"));
    f.click("ext-more");
    f.choose("Check for Extension Updates");
    let dialog = f.wb.read_with(f.cx, |wb, _| wb.dialog.as_ref().map(|d| d.message.clone()));
    assert_eq!(dialog.as_deref(), Some("All extensions are up to date."));
    f.wb.update(f.cx, |wb, _| wb.dialog = None);
    f.query("@installed");
    f.click("ext-more");
    assert_eq!(f.labels()[0], "Check for Extension Updates", "no Views submenu outside the default view");
}

#[gpui::test]
fn install_from_vsix_installs_the_picked_file(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.open_view();
    let file = f.dir.path().join("gamma.vsix");
    std::fs::write(&file, vsix(&[("extension/package.json", &manifest("gamma", "1.0.0", json!({})))])).unwrap();
    f.wb.update(f.cx, |wb, _| wb.extensions.vsix_picked = vec![file]);
    f.click("ext-more");
    f.choose("Install from VSIX...");
    assert!(f.ids().contains(&"acme.gamma".to_string()));
}

#[gpui::test]
fn views_submenu_shows_and_hides_panes(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.open_view();
    let titles = |f: &mut Fixture| f.rows().iter().map(|r| r.0).collect::<Vec<_>>();
    f.click("ext-more");
    assert_eq!(f.submenu("Views"), ["✓ Installed", "✓ Recommended", "Enabled", "Disabled"]);
    f.choose_sub("Views", "Enabled");
    assert_eq!(titles(&mut f), ["Installed", "Recommended", "Enabled"]);
    f.click("ext-more");
    f.choose_sub("Views", "✓ Recommended");
    assert_eq!(titles(&mut f), ["Installed", "Enabled"]);
}

#[gpui::test]
fn category_filter_asks_open_vsx_and_filters_installed(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "paint", "1.0.0", json!({"categories": ["Themes"]}));
        put(user, "speak", "1.0.0", json!({"categories": ["Programming Languages"]}));
    });
    f.open_view();
    f.query("@installed @category:\"programming languages\"");
    assert_eq!(f.ids(), ["acme.speak"]);
    let themes_req = gallery_request(vec![json!({"filterType": 5, "value": "Themes"})], 1, 50, 0);
    f.gallery_page(&themes_req, gallery_response(1, vec![gallery_item("one")]));
    f.query("@category:themes");
    assert_eq!(f.posted_matching(&themes_req), 1);
    assert_eq!(f.ids(), ["acme.one"]);
    f.click("ext-filter");
    f.choose_sub("Category", "Snippets");
    assert_eq!(f.typed(), "@category:\"snippets\" ");
}

#[gpui::test]
fn deprecated_lists_what_open_vsx_marks_deprecated(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.details("alpha", false, false, json!({"deprecated": true}));
    f.details("beta", false, false, json!({"deprecated": false}));
    f.open_view();
    f.query("@deprecated");
    assert_eq!(f.ids(), ["acme.alpha"]);
}

#[gpui::test]
fn at_queries_are_suggested(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.open_view();
    f.cx.simulate_input("@inst");
    f.cx.run_until_parked();
    assert!(f.shown("ext-suggest:@installed "));
    f.cx.simulate_keystrokes("enter");
    f.cx.run_until_parked();
    assert_eq!(f.typed(), "@installed ");
    assert!(!f.shown("ext-suggest:@installed "));
    f.cx.simulate_input("@sort:");
    f.cx.run_until_parked();
    assert!(f.shown("ext-suggest:@sort:installs "));
    f.cx.simulate_keystrokes("down enter");
    f.cx.run_until_parked();
    assert_eq!(f.typed(), "@installed @sort:rating ");
    f.query("");
    f.cx.simulate_input("@");
    f.cx.run_until_parked();
    assert!(f.shown("ext-suggest:@updates "));
    f.cx.simulate_keystrokes("escape");
    f.cx.run_until_parked();
    assert!(!f.shown("ext-suggest:@updates "));
}

fn themed(user: &Path, _: &Path) {
    put(user, "look", "1.0.0", json!({"contributes": {
        "themes": [{"label": "Acme Night", "uiTheme": "vs-dark", "path": "./night.json"}, {"label": "Acme Day", "uiTheme": "vs", "path": "./day.json"}],
        "iconThemes": [{"id": "acme-icons", "label": "Acme Icons", "path": "./icons.json"}]}}));
    let dir = user.join("acme.look-1.0.0");
    std::fs::write(dir.join("night.json"), r##"{"colors":{"editor.background":"#111111"}}"##).unwrap();
    std::fs::write(dir.join("day.json"), r##"{"colors":{"editor.background":"#eeeeee"}}"##).unwrap();
    std::fs::write(dir.join("icons.json"), r#"{"iconDefinitions":{}}"#).unwrap();
}

#[gpui::test]
fn theme_extensions_offer_their_pickers(cx: &mut TestAppContext) {
    let mut f = setup(cx, themed);
    f.contribute();
    let settings = f.dir.path().join("user");
    std::fs::create_dir_all(&settings).unwrap();
    f.wb.update(f.cx, |wb, _| wb.user_dir_override = Some(settings.clone()));
    f.open_view();
    f.gear("ext-manage:acme.look");
    assert_eq!(f.labels()[..2], ["Set Color Theme", "Set File Icon Theme"]);
    let background = |f: &mut Fixture| f.cx.update(|_, cx| crate::colors::color(cx, "editor.background"));
    let original = background(&mut f);
    f.choose("Set Color Theme");
    let picks = |f: &mut Fixture| f.wb.read_with(f.cx, |wb, _| {
        wb.quick.as_ref().map(|q| q.items.iter().map(|i| i.label.clone()).collect::<Vec<_>>())
    });
    assert_eq!(picks(&mut f), Some(vec!["Acme Night".to_string(), "Acme Day".to_string(), "Dark 2026".to_string()]));
    let first = background(&mut f);
    assert_ne!(first, original, "the focused theme is previewed");
    f.cx.simulate_keystrokes("down");
    f.cx.run_until_parked();
    assert_ne!(background(&mut f), first, "and so is the next");
    f.cx.simulate_keystrokes("escape");
    f.cx.run_until_parked();
    assert_eq!(background(&mut f), original, "escape restores");
    f.gear("ext-manage:acme.look");
    f.choose("Set File Icon Theme");
    f.cx.simulate_keystrokes("enter");
    f.cx.run_until_parked();
    let written = std::fs::read_to_string(settings.join("settings.json")).unwrap();
    assert!(written.contains(r#""workbench.iconTheme": "acme-icons""#), "{written}");
}

#[gpui::test]
fn auto_update_is_toggled_per_extension(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.open_view();
    f.gear("ext-manage:acme.alpha");
    assert_eq!(f.offered("✓ Auto Update"), Some(true));
    f.choose("✓ Auto Update");
    f.gear("ext-manage:acme.alpha");
    assert_eq!(f.offered("Auto Update"), Some(true));
    f.gear("ext-manage:acme.beta");
    assert_eq!(f.offered("✓ Auto Update"), Some(true), "the other one keeps it");
}

#[gpui::test]
fn enablement_can_be_kept_to_the_workspace(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.open_view();
    f.gear("ext-manage:acme.alpha");
    assert_eq!(f.offered("Disable (Workspace)"), None, "no folder, no workspace");
    f.open_folder("one");
    f.gear("ext-manage:acme.alpha");
    f.choose("Disable (Workspace)");
    assert!(!f.is_on("acme.alpha"));
    f.open_folder("two");
    assert!(f.is_on("acme.alpha"), "another workspace is untouched");
    f.gear("ext-manage:acme.alpha");
    f.choose("Disable");
    f.gear("ext-manage:acme.alpha");
    f.choose("Enable (Workspace)");
    assert!(f.is_on("acme.alpha"));
    f.open_folder("one");
    assert!(!f.is_on("acme.alpha"));
    f.gear("ext-manage:acme.alpha");
    f.choose("Enable");
    assert!(f.is_on("acme.alpha"));
}

fn answer(f: &mut Fixture, button: usize) {
    f.wb.update_in(f.cx, |wb, window, cx| wb.close_dialog(Some(button), window, cx));
    f.cx.run_until_parked();
}

fn asked_in_dialog(f: &mut Fixture) -> Option<(String, Option<String>)> {
    f.wb.read_with(f.cx, |wb, _| wb.dialog.as_ref().map(|d| (d.message.clone(), d.detail.clone())))
}

#[gpui::test]
fn auto_update_all_from_a_publisher(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.open_view();
    f.gear("ext-manage:acme.alpha");
    assert_eq!(f.offered("✓ Auto Update All (From Publisher)"), Some(false), "only a choice while auto update is off");
    settings_pinned_off(&mut f);
    f.gear("ext-manage:acme.alpha");
    f.choose("Auto Update All (From Publisher)");
    f.gear("ext-manage:acme.beta");
    assert_eq!(f.offered("✓ Auto Update All (From Publisher)"), Some(true));
    f.choose("✓ Auto Update");
    f.gear("ext-manage:acme.beta");
    assert_eq!(f.offered("Auto Update"), Some(true), "one of the publisher's can be left out");
    f.gear("ext-manage:acme.alpha");
    assert_eq!(f.offered("✓ Auto Update"), Some(true));
}

#[gpui::test]
fn the_updates_pane_title_updates_all(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    settings_pinned_off(&mut f);
    f.serve("alpha", "2.0.0", "2020-01-01T00:00:00Z", json!({}));
    f.serve("beta", "2.0.0", "2020-01-01T00:00:00Z", json!({}));
    f.check_for_updates();
    f.open_view();
    f.query("@outdated");
    assert!(f.shown("sidebar-title:Extensions: Available Updates"), "the lone pane's actions join the view title");
    f.click("ext-update-all");
    let versions = f.installed.read_with(f.cx, |s, _| {
        s.all().iter().filter(|e| !e.builtin).map(|e| e.manifest["version"].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>()
    });
    assert_eq!(versions, ["2.0.0", "2.0.0"]);
}

#[gpui::test]
fn workspace_recommendations_title_actions(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.details("gamma", false, false, json!({}));
    f.serve("gamma", "1.0.0", "2020-01-01T00:00:00Z", json!({}));
    f.open_view();
    f.folder_recommending(&["acme.gamma", "acme.alpha"]);
    f.query("@recommended");
    f.click("ext-install-recommended");
    assert!(f.installed.read_with(f.cx, |s, _| s.all().iter().any(|e| e.id == "acme.gamma")));
    f.click("ext-install-recommended");
    assert_eq!(f.notifications(), ["There are no extensions to install."]);

    f.open_folder("bare");
    f.query("@recommended ");
    f.click("ext-configure-recommended");
    let file = f.dir.path().join("bare/.vscode/extensions.json");
    assert!(std::fs::read_to_string(&file).unwrap().contains("\"recommendations\": ["));
    let open = f.wb.read_with(f.cx, |wb, cx| wb.area.active_view().and_then(|v| v.read(cx).path.clone()));
    assert_eq!(open, Some(file));
}

#[gpui::test]
fn sort_by_checks_the_current_sort(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.open_view();
    f.query("@installed @sort:rating");
    f.click("ext-filter");
    assert_eq!(f.submenu("Sort By"), ["Install Count", "✓ Rating", "Name", "Published Date", "Updated Date"]);
}

#[gpui::test]
fn installing_a_deprecated_extension_asks_first(cx: &mut TestAppContext) {
    let mut f = setup(cx, |_, _| {});
    f.serve("old", "1.0.0", "2020-01-01T00:00:00Z", json!({}));
    f.results("acme", "relevance", &["old"]);
    let replacement = json!({"displayName": "New One", "url": "https://open-vsx.org/extension/acme/new"});
    f.details("old", false, false, json!({"deprecated": true, "replacement": replacement,
        "files": {"download": format!("{API}/acme/old/1.0.0.vsix"), "manifest": format!("{API}/acme/old/1.0.0.json")}}));
    f.open_view();
    f.query("acme");
    let installed = |f: &mut Fixture| f.installed.read_with(f.cx, |s, _| s.all().iter().any(|e| e.id == "acme.old"));
    f.click("ext-install:acme.old");
    let (message, detail) = asked_in_dialog(&mut f).expect("asks first");
    assert_eq!(message, "Are you sure you want to install 'Ext old'?");
    assert_eq!(detail.as_deref(), Some("This extension is deprecated. Use the New One extension instead."));
    answer(&mut f, 2);
    assert!(!installed(&mut f));
    f.click("ext-install:acme.old");
    answer(&mut f, 1);
    let editor = f.wb.read_with(f.cx, |wb, _| wb.area.model.active().and_then(|id| wb.area.model.get(id)).map(|t| t.title.clone()));
    assert_eq!((editor.as_deref(), installed(&mut f)), (Some("Extension: acme.new"), false), "Open New One");
    f.query("acme");
    f.click("ext-install:acme.old");
    answer(&mut f, 0);
    assert!(installed(&mut f));
}

#[gpui::test]
fn installing_a_theme_extension_opens_its_picker(cx: &mut TestAppContext) {
    let f = setup(cx, |_, _| {});
    let contributes = json!({"contributes": {"themes": [{"label": "Acme Night", "uiTheme": "vs-dark", "path": "./night.json"}]}});
    f.serve("look", "1.0.0", "2020-01-01T00:00:00Z", contributes);
    f.wb.update_in(f.cx, |wb, window, cx| wb.install_extension("acme.look", false, window, cx));
    f.cx.run_until_parked();
    let first = f.wb.read_with(f.cx, |wb, _| wb.quick.as_ref().and_then(|q| q.items.first().map(|i| i.label.clone())));
    assert_eq!(first.as_deref(), Some("Acme Night"));
}

#[gpui::test]
fn disabling_auto_update_for_all_forgets_the_choices(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    let settings = f.dir.path().join("user");
    std::fs::create_dir_all(&settings).unwrap();
    f.wb.update(f.cx, |wb, _| wb.user_dir_override = Some(settings.clone()));
    f.open_view();
    f.click("ext-more");
    f.choose("Disable Auto Update for Extensions");
    answer(&mut f, 0);
    let written = std::fs::read_to_string(settings.join("settings.json")).unwrap();
    assert!(written.contains(r#""extensions.autoUpdate": "off""#), "{written}");
    f.gear("ext-manage:acme.alpha");
    assert_eq!(f.offered("Auto Update"), Some(true));
}

#[gpui::test]
fn keybindings_filter_by_extension_name_and_source(cx: &mut TestAppContext) {
    let mut f = setup(cx, keyed);
    f.contribute();
    let rows = |f: &mut Fixture, query: &str| {
        f.wb.update_in(f.cx, |wb, window, cx| wb.open_keybindings_filtered(query, window, cx));
        f.cx.run_until_parked();
        let rows = f.wb.read_with(f.cx, |wb, cx| {
            wb.area.content.values().find_map(|c| match c {
                TabContent::Keybindings(e) => Some(e.read(cx).visible_rows().iter().map(|r| (r.command.clone(), r.source.label())).collect::<Vec<_>>()),
                _ => None,
            })
        });
        rows.expect("the editor")
    };
    let commands: Vec<String> = rows(&mut f, "@ext:\"Acme Keys\"").into_iter().map(|r| r.0).collect();
    assert_eq!(commands, ["keys.run", "keys.idle"]);
    // As Code-OSS, built-in extensions' commands are extension ones too.
    let all = rows(&mut f, "@source:extension");
    assert!(all.iter().all(|r| r.1 == "Extension") && all.iter().any(|r| r.0 == "keys.run"));
}

#[test]
fn suggestions_include_new_filters() {
    let all = super::list::suggestions("@");
    for expected in ["@featured ", "@workspaceUnsupported ", "@contribute:", "@tag:", "@ext:", "@id:", "@recentlyUpdated "] {
        assert!(all.iter().any(|s| s == expected), "missing {expected} in {all:?}");
    }
    for omitted in ["@restartRequired ", "@mcp ", "@agentPlugins "] {
        assert!(!all.iter().any(|s| s.eq_ignore_ascii_case(omitted)), "unexpected {omitted} in {all:?}");
    }
    assert!(super::list::suggestions("@id:a.b @id").contains(&"@id:".to_string()));
    assert!(super::list::suggestions("@tag:foo @t").contains(&"@tag:".to_string()));
    let contributes = super::list::suggestions("@contribute:");
    assert!(contributes.contains(&"@contribute:themes ".to_string()), "{contributes:?}");
    assert!(contributes.contains(&"@contribute:commands ".to_string()), "{contributes:?}");
    assert!(contributes.contains(&"@contribute:languages ".to_string()), "{contributes:?}");
    assert!(contributes.contains(&"@contribute:configuration ".to_string()), "{contributes:?}");
    assert_eq!(super::list::suggestions("@contribute:th"), ["@contribute:themes "]);
}

#[gpui::test]
fn id_filter_lists_exact_local_and_gallery_extensions(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    let remote_req = gallery_request(vec![json!({"filterType": 7, "value": "acme.remote"})], 1, 1, 0);
    let missing_req = gallery_request(vec![json!({"filterType": 7, "value": "acme.missing"})], 1, 1, 0);
    f.gallery_page(&remote_req, gallery_response(1, vec![gallery_item("remote")]));
    f.gallery_page(&missing_req, gallery_response(0, vec![]));
    f.open_view();

    f.query("@id:acme.alpha");
    assert_eq!(f.rows(), [("Marketplace", vec!["acme.alpha".to_string()])]);
    assert_eq!(f.posted_total(), 0);
    assert_eq!(f.asked("/acme/alpha"), 0);

    f.query("@id:acme.remote");
    assert_eq!(f.rows(), [("Marketplace", vec!["acme.remote".to_string()])]);
    assert_eq!(f.posted_matching(&remote_req), 1);

    f.query("unrelated text @id:acme.alpha @id:ACME.ALPHA @id:acme.remote");
    assert_eq!(f.rows(), [("Marketplace", vec!["acme.alpha".to_string(), "acme.remote".to_string()])]);
    assert_eq!(f.posted_matching(&remote_req), 2);

    f.query("@id:acme.missing");
    assert_eq!(f.rows(), [("Marketplace", vec![])]);
    assert_eq!(f.panes()[0].message.as_ref().map(|m| m.1.as_str()), Some("No extensions found."));
    assert_eq!(f.posted_matching(&missing_req), 1);
}

#[gpui::test]
fn recently_updated_filter_lists_recent_updates_only(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    settings_pinned_off(&mut f);
    f.serve("alpha", "2.0.0", "2026-01-01T00:00:00Z", json!({}));
    f.check_for_updates();
    f.open_view();

    f.query("@recentlyUpdated");
    assert_eq!(f.rows(), [("Recently Updated", vec![])]);
    assert_eq!(f.panes()[0].message.as_ref().map(|m| m.1.as_str()), Some("No extensions found."));

    f.wb.update_in(f.cx, |wb, window, cx| wb.update_all_extensions(window, cx));
    f.cx.run_until_parked();
    f.query("@recentlyUpdated");
    assert_eq!(f.rows(), [("Recently Updated", vec!["acme.alpha".to_string()])]);
    f.query("@recentlyUpdated bet");
    assert_eq!(f.rows(), [("Recently Updated", vec![])]);
    assert_eq!(f.asked("/-/search"), 0);
}

#[gpui::test]
fn workspace_unsupported_filter_splits_disabled_and_limited(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "unsup", "1.0.0", json!({"main": "./index.js"}));
        put(user, "dep-unsup", "1.0.0", json!({"main": "./index.js", "capabilities": {"untrustedWorkspaces": {"supported": true}}, "extensionDependencies": ["acme.unsup"]}));
        put(user, "limited", "1.0.0", json!({"main": "./index.js", "capabilities": {"untrustedWorkspaces": {"supported": "limited"}}}));
        put(user, "trusted-ok", "1.0.0", json!({"main": "./index.js", "capabilities": {"untrustedWorkspaces": {"supported": true}}}));
        put(user, "theme-only", "1.0.0", json!({}));
    });
    f.open_view();

    f.query("@workspaceUnsupported");
    assert_eq!(f.rows(), [
        ("Disabled in Restricted Mode", vec!["acme.dep-unsup".to_string(), "acme.unsup".to_string()]),
        ("Limited in Restricted Mode", vec!["acme.limited".to_string()]),
    ]);
    f.query("@workspaceUnsupported:untrusted");
    assert_eq!(f.rows(), [
        ("Disabled in Restricted Mode", vec!["acme.dep-unsup".to_string(), "acme.unsup".to_string()]),
        ("Limited in Restricted Mode", vec![]),
    ]);
    f.query("@workspaceUnsupported:untrustedPartial");
    assert_eq!(f.rows(), [
        ("Disabled in Restricted Mode", vec![]),
        ("Limited in Restricted Mode", vec!["acme.limited".to_string()]),
    ]);
    f.query("@workspaceUnsupported lim");
    assert_eq!(f.rows(), [
        ("Disabled in Restricted Mode", vec![]),
        ("Limited in Restricted Mode", vec!["acme.limited".to_string()]),
    ]);
    assert_eq!(f.asked("/-/search"), 0);
}

#[gpui::test]
fn contribute_filter_matches_contributed_features(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "keys", "1.0.0", json!({"contributes": {"commands": [{"command": "k.go", "title": "Go"}]}}));
        put(user, "paint", "1.0.0", json!({"contributes": {"themes": [{"label": "P", "uiTheme": "vs-dark", "path": "./p.json"}]}}));
        put(user, "plain", "1.0.0", json!({}));
    });
    f.open_view();

    f.query("@contribute:commands");
    assert_eq!(f.rows(), [("Installed", vec!["acme.keys".to_string()])]);
    f.query("@contribute:themes");
    assert_eq!(f.rows(), [("Installed", vec!["acme.paint".to_string()])]);
    f.query("@contribute:nonexistent");
    assert_eq!(f.rows(), [("Installed", vec![])]);
    assert_eq!(f.panes()[0].message.as_ref().map(|m| m.1.as_str()), Some("No extensions found."));
    assert_eq!(f.asked("/-/search"), 0);
}

#[gpui::test]
fn recommended_variants_and_exe_filter(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.details("gamma", false, false, json!({}));
    f.folder_recommending(&["acme.gamma", "acme.alpha"]);
    f.open_view();

    f.query("@recommended:workspace");
    assert_eq!(f.rows(), [("Marketplace", vec!["acme.gamma".to_string(), "acme.alpha".to_string()])]);
    f.query("@recommended:all");
    assert_eq!(f.rows(), [("Marketplace", vec!["acme.gamma".to_string()])]);
    for empty_query in ["@recommended:keymaps", "@recommended:languages", "@recommended:remotes", "@exe:git", "@exe:\"git\""] {
        f.query(empty_query);
        assert_eq!(f.rows(), [("Marketplace", vec![])], "{empty_query}");
        assert_eq!(f.panes()[0].message.as_ref().map(|m| m.1.as_str()), Some("No extensions found."), "{empty_query}");
    }
    assert_eq!(f.asked("/-/search"), 0);
}

#[gpui::test]
fn tag_ext_and_featured_gallery_criteria(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    let tag_rust = gallery_request(vec![json!({"filterType": 1, "value": "rust"})], 1, 50, 0);
    let tag_and_text = gallery_request(
        vec![json!({"filterType": 1, "value": "data science"}), json!({"filterType": 10, "value": "lint"})],
        1,
        50,
        0,
    );
    let featured = gallery_request(vec![json!({"filterType": 9})], 1, 50, 0);
    let ext_py = gallery_request(vec![json!({"filterType": 10, "value": "ext:py"})], 1, 50, 0);
    f.gallery_page(&tag_rust, gallery_response(1, vec![gallery_item("rs")]));
    f.gallery_page(&tag_and_text, gallery_response(1, vec![gallery_item("ds")]));
    f.gallery_page(&featured, gallery_response(1, vec![gallery_item("feat")]));
    f.gallery_page(&ext_py, gallery_response(1, vec![gallery_item("py")]));
    f.open_view();

    f.query("@tag:rust");
    assert_eq!(f.posted_matching(&tag_rust), 1);
    assert_eq!(f.rows(), [("Marketplace", vec!["acme.rs".to_string()])]);

    f.query("lint @tag:\"data science\"");
    assert_eq!(f.posted_matching(&tag_and_text), 1);
    assert_eq!(f.rows(), [("Marketplace", vec!["acme.ds".to_string()])]);

    f.query("@featured");
    assert_eq!(f.posted_matching(&featured), 1);
    assert_eq!(f.rows(), [("Marketplace", vec!["acme.feat".to_string()])]);

    f.query("@ext:py");
    assert_eq!(f.posted_matching(&ext_py), 1);
    assert_eq!(f.rows(), [("Marketplace", vec!["acme.py".to_string()])]);
}

#[gpui::test]
fn restart_required_notification_banner(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "alpha", "1.0.0", code());
        put(user, "beta", "1.0.0", code());
    });
    f.eh.update(f.cx, |s, cx| s.fire("*", cx));
    f.ready();
    f.eh.update(f.cx, |s, _| {
        s.mark_activated("acme.alpha");
        s.mark_activated("acme.beta");
    });
    f.open_view();
    assert!(!f.shown("ext-notification"));

    // Disabling a running extension shows Code-OSS's notification container, not the old link row.
    f.set_enabled("acme.alpha", false);
    assert!(!f.shown("ext-restart-required"), "old link row must be gone");
    assert!(f.shown("ext-notification"), "notification banner must show");
    assert!(f.shown("ext-notification-show"));
    assert!(f.shown("ext-notification-action"));
    assert!(f.shown("ext-notification-dismiss"));

    // "Show" searches @restartrequired and keeps the banner visible.
    f.wb.update(f.cx, |wb, cx| {
        let query = wb.extensions_notification(cx).expect("a notification").query_string();
        wb.set_extensions_query(&query, cx);
    });
    f.cx.executor().advance_clock(Duration::from_millis(500));
    f.cx.run_until_parked();
    let input = f.wb.read_with(f.cx, |wb, cx| wb.extensions.input.read(cx).text());
    assert_eq!(input, "@restartrequired");
    assert_eq!(f.rows(), [("Restart Required", vec!["acme.alpha".to_string()])]);
    assert!(f.shown("ext-notification"));

    // Marketplace search hides the banner; clearing brings it back.
    f.query("rust");
    assert!(!f.shown("ext-notification"));
    f.query("");
    assert!(f.shown("ext-notification"));

    // Dismissing stores the key and hides the banner until the set of extensions changes.
    f.click("ext-notification-dismiss");
    assert!(!f.shown("ext-notification"));
    f.set_enabled("acme.beta", false);
    assert!(f.shown("ext-notification"), "new key restartRequired:acme.alpha-acme.beta re-shows banner");

    // Clicking "Show" then "Restart Extensions" restarts the host, hides banner, and clears @restartrequired.
    f.wb.update(f.cx, |wb, cx| {
        let query = wb.extensions_notification(cx).expect("a notification").query_string();
        wb.set_extensions_query(&query, cx);
    });
    f.cx.executor().advance_clock(Duration::from_millis(500));
    f.cx.run_until_parked();
    assert_eq!(f.rows(), [("Restart Required", vec!["acme.alpha".to_string(), "acme.beta".to_string()])]);
    f.click("ext-notification-action");
    f.ready();
    f.cx.run_until_parked();
    assert!(!f.shown("ext-notification"));
    let input_after = f.wb.read_with(f.cx, |wb, cx| wb.extensions.input.read(cx).text());
    assert_eq!(input_after, "");
}

#[gpui::test]
fn auto_restart_suppresses_restart_notification(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| put(user, "alpha", "1.0.0", code()));
    f.cx.update(|_, cx| {
        let on = json!({"extensions.autoRestart": true});
        cx.set_global(crate::app::UserSettingsJson(on.as_object().cloned().unwrap()));
    });
    f.eh.update(f.cx, |s, cx| s.fire("*", cx));
    f.ready();
    f.eh.update(f.cx, |s, _| s.mark_activated("acme.alpha"));
    f.open_view();
    f.set_enabled("acme.alpha", false);
    assert!(!f.shown("ext-notification"), "extensions.autoRestart suppresses restart notification");
    assert!(!f.shown("activity-badge"), "extensions.autoRestart suppresses restart badge");
}

#[gpui::test]
fn deprecated_notification_priority_and_show(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "alpha", "1.0.0", code());
        put(user, "beta", "1.0.0", code());
    });
    f.details("alpha", false, false, json!({"deprecated": true}));
    f.details("beta", false, false, json!({"deprecated": false}));
    f.eh.update(f.cx, |s, cx| s.fire("*", cx));
    f.ready();
    f.eh.update(f.cx, |s, _| s.mark_activated("acme.beta"));
    f.open_view();
    // Populate details via @deprecated, then return to default view.
    f.query("@deprecated");
    f.query("");
    assert!(f.shown("ext-notification"), "enabled deprecated extension shows warning notification");
    assert!(f.shown("ext-notification-show"));
    assert!(!f.shown("ext-notification-action"), "deprecated notification has no action button");

    // "Show" searches @id:acme.alpha and lists acme.alpha while keeping banner visible.
    f.wb.update(f.cx, |wb, cx| {
        let query = wb.extensions_notification(cx).expect("a notification").query_string();
        wb.set_extensions_query(&query, cx);
    });
    f.cx.executor().advance_clock(Duration::from_millis(500));
    f.cx.run_until_parked();
    let input = f.wb.read_with(f.cx, |wb, cx| wb.extensions.input.read(cx).text());
    assert_eq!(input, "@id:acme.alpha");
    assert_eq!(f.rows()[0].1, vec!["acme.alpha".to_string()]);
    assert!(f.shown("ext-notification"));

    // Restart required has higher priority than deprecated; dismissing it does not fall through.
    f.query("");
    f.set_enabled("acme.beta", false);
    assert!(f.shown("ext-notification-action"), "restart required takes priority over deprecated");
    f.click("ext-notification-dismiss");
    assert!(!f.shown("ext-notification"), "dismissing top notification hides banner without falling through");
}

#[gpui::test]
fn row_dimming_waits_for_restart_and_marks_deprecated(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "alpha", "1.0.0", code());
        put(user, "beta", "1.0.0", code());
    });
    f.details("alpha", false, false, json!({"deprecated": false}));
    f.details("beta", false, false, json!({"deprecated": true}));
    f.eh.update(f.cx, |s, cx| s.fire("*", cx));
    f.ready();
    // Only alpha is activated; beta is not running.
    f.eh.update(f.cx, |s, _| s.mark_activated("acme.alpha"));
    f.open_view();
    f.query("@deprecated");
    f.query("");

    f.set_enabled("acme.alpha", false);
    f.set_enabled("acme.beta", false);
    assert!(!f.shown("ext-disabled:acme.alpha"), "running disabled extension stays undimmed until restart");
    assert!(f.shown("ext-disabled:acme.beta"), "non-running disabled extension dims immediately");
    assert!(f.shown("ext-deprecated:acme.beta"), "deprecated installed extension carries deprecated marker");

    // After restarting the extension host, alpha is no longer running and dims.
    f.wb.update_in(f.cx, |wb, window, cx| {
        wb.run_command("workbench.action.restartExtensionHost", window, cx);
    });
    f.ready();
    f.cx.run_until_parked();
    assert!(f.shown("ext-disabled:acme.alpha"), "disabled extension dims after restart");
}

#[gpui::test]
fn restart_required_query_lists_only_extensions_needing_restart(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "alpha", "1.0.0", code());
        put(user, "beta", "1.0.0", code());
    });
    f.eh.update(f.cx, |s, cx| s.fire("*", cx));
    f.ready();
    f.eh.update(f.cx, |s, _| s.mark_activated("acme.alpha"));
    f.open_view();
    f.set_enabled("acme.alpha", false);
    f.query("@RestartRequired");
    assert_eq!(f.rows(), [("Restart Required", vec!["acme.alpha".to_string()])]);
    f.query("@restartrequired beta");
    assert_eq!(f.rows(), [("Restart Required", vec![])]);
}

#[gpui::test]
fn disallowed_extensions_disabled_notified_and_install_refused(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "alpha", "1.0.0", code());
        put(user, "beta", "1.0.0", code());
    });
    f.cx.update(|_, cx| {
        let cfg = json!({"extensions.allowed": {"acme.alpha": true, "acme.beta": false}});
        cx.set_global(crate::app::UserSettingsJson(cfg.as_object().cloned().unwrap()));
        crate::extensions::apply_change(cx);
    });
    f.cx.run_until_parked();
    assert!(f.is_on("acme.alpha"));
    assert!(!f.is_on("acme.beta"), "disallowed extension must be disabled");
    let published: Vec<String> = f.cx.update(|_, cx| {
        cx.global::<crate::exthost::ExtensionsGlobal>().0.iter().map(|e| e.id.clone()).collect()
    });
    assert!(published.contains(&"acme.alpha".to_string()));
    assert!(!published.contains(&"acme.beta".to_string()), "disallowed extension must not be published/activated");

    f.open_view();
    let note = f.wb.update(f.cx, |wb, cx| wb.extensions_notification(cx)).expect("disallowed notification");
    assert_eq!(note.key, "disallowedExtensions:acme.beta");
    assert_eq!(note.message, "Some extensions are disabled because they are configured not to be allowed.");
    assert_eq!(note.severity, crate::notifications::Severity::Warning);
    assert!(f.shown("ext-notification"));
    assert!(f.shown("ext-disabled:acme.beta"));
    assert!(f.shown("ext-status:acme.beta"));
    assert!(!f.shown("ext-status:acme.alpha"));

    // Details editor shows disabled status and hides Enable/Disable.
    f.wb.update_in(f.cx, |wb, window, cx| wb.open_extension("acme.beta", false, window, cx));
    f.cx.run_until_parked();
    assert!(f.shown("ext-editor-status"));

    // Installing a disallowed extension is refused with Code-OSS's message.
    f.serve("gamma", "1.0.0", "2026-01-01T00:00:00Z", json!({}));
    let err = f.installed.update(f.cx, |s, cx| s.install_id("acme.gamma", false, cx));
    f.cx.run_until_parked();
    let res = futures::FutureExt::now_or_never(err).expect("done");
    assert_eq!(
        res.unwrap_err(),
        format!("This extension cannot be installed because it is not in the [allowed list]({})", crate::extensions::ALLOWED_SETTINGS_LINK)
    );
}

#[gpui::test]
fn incompatible_and_invalid_extensions_disabled_and_notified(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "compat", "1.0.0", code());
        put(user, "future", "2.0.0", json!({"main": "./out/ext.js", "activationEvents": ["*"], "engines": {"vscode": "^2.0.0"}}));
        put(user, "decl", "1.0.0", json!({"engines": {"vscode": "^2.0.0"}}));
    });
    assert!(f.is_on("acme.compat"));
    assert!(f.is_on("acme.decl"), "declarative extension without main/browser skips engine version check");
    assert!(!f.is_on("acme.future"), "incompatible code extension must be disabled");
    let published: Vec<String> = f.cx.update(|_, cx| {
        cx.global::<crate::exthost::ExtensionsGlobal>().0.iter().map(|e| e.id.clone()).collect()
    });
    assert!(!published.contains(&"acme.future".to_string()));

    f.open_view();
    let note = f.wb.update(f.cx, |wb, cx| wb.extensions_notification(cx)).expect("incompatible notification");
    assert_eq!(note.key, "incompatibleExtensions:acme.future@2.0.0");
    assert_eq!(note.message, "Some extensions are disabled due to version incompatibility. Review and update them.");
    assert_eq!(note.severity, crate::notifications::Severity::Warning);
    assert!(f.shown("ext-notification"));
    assert!(f.shown("ext-disabled:acme.future"));
    assert!(f.shown("ext-status:acme.future"));

    // Invalid manifest (not an engine version mismatch) shows "Invalid extensions detected. Review them.".
    let mut f2 = setup(cx, |user, _| {
        put(user, "badver", "not-semver", json!({}));
    });
    assert!(!f2.is_on("acme.badver"));
    f2.open_view();
    let note2 = f2.wb.update(f2.cx, |wb, cx| wb.extensions_notification(cx)).expect("invalid notification");
    assert_eq!(note2.key, "invalidExtensions:acme.badver@not-semver");
    assert_eq!(note2.message, "Invalid extensions detected. Review them.");
    assert_eq!(note2.severity, crate::notifications::Severity::Warning);
}

#[gpui::test]
fn disallowed_and_invalid_priority_gear_and_gallery_ui(cx: &mut TestAppContext) {
    let mut f = setup(cx, |user, _| {
        put(user, "alpha", "1.0.0", code());
        put(user, "future", "2.0.0", json!({"main": "./out/ext.js", "activationEvents": ["*"], "engines": {"vscode": "^2.0.0"}}));
        put(user, "useroff", "1.0.0", code());
    });
    // User-disabled extension stays DisabledByUser, not DisabledByAllowlist.
    f.set_enabled("acme.useroff", false);
    f.cx.update(|_, cx| {
        let cfg = json!({"extensions.allowed": {"acme.future": true}});
        cx.set_global(crate::app::UserSettingsJson(cfg.as_object().cloned().unwrap()));
        crate::extensions::apply_change(cx);
    });
    f.cx.run_until_parked();
    // Built-in extensions are never disabled by extensions.allowed.
    let builtin_on = f.installed.read_with(f.cx, |s, cx| {
        s.all().iter().filter(|e| e.builtin).all(|e| s.is_enabled(&e.id, cx))
    });
    assert!(builtin_on, "built-in extensions must remain enabled under extensions.allowed");

    f.open_view();
    // Priority: disallowed > incompatible.
    let notes = f.wb.read_with(f.cx, |wb, cx| wb.compute_extensions_notifications(cx));
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0].key, "disallowedExtensions:acme.alpha");
    assert_eq!(notes[1].key, "incompatibleExtensions:acme.future@2.0.0");

    // Gear menu disables Enable and Disable for disallowed and invalid extensions.
    f.gear("ext-manage:acme.alpha");
    assert_eq!(f.offered("Enable"), Some(false));
    assert_eq!(f.offered("Disable"), Some(false));
    f.gear("ext-manage:acme.future");
    assert_eq!(f.offered("Enable"), Some(false));
    assert_eq!(f.offered("Disable"), Some(false));

    // Details editor shows exact Code-OSS status strings.
    let alpha_entry = f.wb.read_with(f.cx, |wb, cx| wb.extension_entry("acme.alpha", cx));
    let future_entry = f.wb.read_with(f.cx, |wb, cx| wb.extension_entry("acme.future", cx));
    let alpha_status = f.wb.read_with(f.cx, |wb, cx| wb.extension_editor_status(&alpha_entry, cx));
    let future_status = f.wb.read_with(f.cx, |wb, cx| wb.extension_editor_status(&future_entry, cx));
    assert_eq!(
        alpha_status.as_deref(),
        Some(format!("This extension is disabled because it is not in the [allowed list]({})", crate::extensions::ALLOWED_SETTINGS_LINK).as_str())
    );
    assert_eq!(
        future_status.as_deref(),
        Some(format!("Extension is not compatible with Code {}. Extension requires: ^2.0.0.", edoctsur_extensions::CODE_OSS_VERSION).as_str())
    );

    // Uninstalled disallowed gallery row shows warning icon and refusal status in editor.
    f.results("blocked", "relevance", &["blocked"]);
    f.query("blocked");
    assert!(f.shown("ext-status:acme.blocked"));
    let blocked_entry = f.wb.read_with(f.cx, |wb, cx| wb.extension_entry("acme.blocked", cx));
    let blocked_status = f.wb.read_with(f.cx, |wb, cx| wb.extension_editor_status(&blocked_entry, cx));
    assert_eq!(
        blocked_status.as_deref(),
        Some("This extension cannot be installed because it is not in the [allowed list](command:workbench.action.openSettings?%5B%7B%22query%22%3A%22%40id%3Aextensions.allowed%22%7D%5D)")
    );
}

#[gpui::test]
fn allowlist_status_link_opens_settings_at_extensions_allowed(cx: &mut TestAppContext) {
    let f = setup(cx, |user, _| {
        put(user, "beta", "1.0.0", code());
    });
    f.cx.update(|_, cx| {
        let cfg = json!({"extensions.allowed": {"acme.beta": false}});
        cx.set_global(crate::app::UserSettingsJson(cfg.as_object().cloned().unwrap()));
        crate::extensions::apply_change(cx);
    });
    f.cx.run_until_parked();
    f.wb.update_in(f.cx, |wb, window, cx| wb.open_extension("acme.beta", false, window, cx));
    f.cx.run_until_parked();

    let status_bounds = f.cx.debug_bounds("ext-editor-status").expect("ext-editor-status rendered");
    // Click near the right end of the status line where the "allowed list" markdown link sits.
    let link_pt = gpui::point(status_bounds.right() - px(16.), status_bounds.center().y);
    f.cx.simulate_click(link_pt, Modifiers::none());
    f.cx.run_until_parked();

    let results = f.wb.read_with(f.cx, |wb, cx| match wb.area.model.active().and_then(|id| wb.area.content.get(&id)) {
        Some(TabContent::Settings(ed)) => ed.read(cx).results(),
        _ => panic!("Settings editor did not open on allowlist link click"),
    });
    assert_eq!(results, ["extensions.allowed"]);
}

#[gpui::test]
fn installed_order_holds_across_enable_disable_until_requery(cx: &mut TestAppContext) {
    let mut f = setup(cx, two);
    f.open_view();
    let alpha = || "acme.alpha".to_string();
    let beta = || "acme.beta".to_string();
    assert_eq!(f.rows()[0], ("Installed", vec![alpha(), beta()]));

    // Disabling does not re-sort the Installed list immediately.
    f.set_enabled("acme.alpha", false);
    assert_eq!(f.rows()[0], ("Installed", vec![alpha(), beta()]));

    // Refresh re-queries and re-sorts: enabled first.
    f.click("ext-refresh");
    assert_eq!(f.rows()[0], ("Installed", vec![beta(), alpha()]));

    // Re-enabling keeps the current order until the view re-queries.
    f.set_enabled("acme.alpha", true);
    assert_eq!(f.rows()[0], ("Installed", vec![beta(), alpha()]));

    // Search change re-queries and re-sorts alphabetically.
    f.query("@installed");
    assert_eq!(f.rows()[0], ("Installed", vec![alpha(), beta()]));

    // Disabling again holds order until extension host restarts.
    f.set_enabled("acme.alpha", false);
    assert_eq!(f.rows()[0], ("Installed", vec![alpha(), beta()]));
    f.wb.update_in(f.cx, |wb, window, cx| {
        wb.run_command("workbench.action.restartExtensionHost", window, cx);
    });
    f.cx.run_until_parked();
    assert_eq!(f.rows()[0], ("Installed", vec![beta(), alpha()]));
}
