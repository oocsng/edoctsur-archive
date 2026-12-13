//! The extension editor tab (`extensionEditor.ts`): header, actions, and the tabs below them.

use super::list::Entry;
use super::{copy, installed_global, item, menu_of, themes, unavailable};
use crate::app::Workbench;
use crate::colors::color;
use crate::context_menu::{MenuAction, MenuEntry};
use crate::editor_area::TabContent;
use crate::editor_view::EditorFont;
use crate::exthost::ExtHostGlobal;
use crate::find_widget::tooltip_text;
use crate::icons::icon;
use crate::markdown::{self, Block};
use crate::scale::ui_scale;
use edoctsur_extensions::{Extension, contributions};
use edoctsur_import::gallery::{self, Details, Fetch};
use gpui::{
    AnyElement, App, AppContext, Context, Div, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Point, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, img, prelude::FluentBuilder, px, rgba,
};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    Details,
    Features,
    Changelog,
    Dependencies,
    Pack,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Details => "Details",
            Tab::Features => "Features",
            Tab::Changelog => "Changelog",
            Tab::Dependencies => "Dependencies",
            Tab::Pack => "Extension Pack",
        }
    }
}

/// What relative image sources in a readme or changelog are relative to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Base {
    Url(String),
    Folder(PathBuf),
}

impl Base {
    /// Where the image at `src` is, or `None` when it may not be read: only what is beside the
    /// readme, never another host, scheme or folder above.
    pub(crate) fn image(&self, src: &str) -> Option<String> {
        let path = src.split(['?', '#']).next().unwrap_or_default();
        if path.is_empty() || path.starts_with(['/', '\\']) || path.contains(':') {
            return None;
        }
        let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| *p != ".").collect();
        // `%2e` is a dot to the server.
        if parts.iter().any(|p| *p == ".." || p.to_ascii_lowercase().contains("%2e")) {
            return None;
        }
        match self {
            Base::Url(base) => Some(format!("{base}{}", parts.join("/"))),
            Base::Folder(folder) => {
                let relative: PathBuf = parts.iter().collect();
                relative
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)))
                    .then(|| folder.join(relative).to_string_lossy().into_owned())
            }
        }
    }
}

#[derive(Debug, Default)]
#[cfg_attr(not(test), allow(dead_code))] // `actions` is what tests read; the buttons are built again to draw.
pub(crate) struct Header {
    pub(crate) name: String,
    pub(crate) publisher: String,
    pub(crate) verified: bool,
    pub(crate) installs: Option<String>,
    pub(crate) rating: Option<(f32, u32)>,
    pub(crate) description: String,
    /// Button labels in the order drawn.
    pub(crate) actions: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Feature {
    pub(crate) label: &'static str,
    pub(crate) headers: Vec<&'static str>,
    pub(crate) rows: Vec<Vec<String>>,
    pub(crate) markdown: String,
}

#[derive(Debug, Default)]
#[cfg_attr(not(test), allow(dead_code))] // Tests read the text; drawing uses the parsed blocks.
pub(crate) enum Body {
    #[default]
    Loading,
    Nothing(&'static str),
    Markdown { text: String, base: Base },
    Features(Vec<Feature>),
    Extensions(Vec<String>),
}

/// Titled lists of the right-hand column.
pub(crate) type Info = Vec<(&'static str, Vec<(String, String)>)>;

#[derive(Debug, Default)]
pub(crate) struct PageData {
    pub(crate) header: Header,
    pub(crate) tabs: Vec<&'static str>,
    pub(crate) body: Body,
    pub(crate) info: Info,
}

/// A readme or changelog, parsed once.
struct Document {
    text: String,
    base: Base,
    blocks: Vec<Block>,
}

/// What was read for a page, from the extension's folder first, else from Open VSX.
#[derive(Default)]
struct Loaded {
    details: Option<Details>,
    manifest: Option<Value>,
    readme: Option<Document>,
    changelog: Option<Document>,
    /// Image files by `src`.
    images: HashMap<String, PathBuf>,
    /// The folder's size and modification time.
    size: Option<u64>,
    modified: Option<SystemTime>,
}

/// One open editor, by extension id.
#[derive(Default)]
pub(crate) struct Editor {
    tab: Tab,
    /// The feature picked in the Features tab.
    feature: usize,
    /// The installed version `loaded` is of.
    of: Option<Option<String>>,
    loading: bool,
    loaded: Loaded,
}

struct Button {
    label: String,
    run: MenuAction,
    /// The arrow's entries.
    menu: Vec<MenuEntry>,
    prominent: bool,
    checked: Option<bool>,
}

fn button(label: impl Into<String>, run: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static) -> Button {
    Button { label: label.into(), run: Rc::new(run), menu: Vec::new(), prominent: false, checked: None }
}

fn find_file(dir: &Path, name: &str) -> Option<String> {
    let found = std::fs::read_dir(dir).ok()?.flatten().find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))?;
    std::fs::read_to_string(found.path()).ok()
}

fn folder_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir).into_iter().flatten().flatten().fold(0, |sum, entry| match entry.metadata() {
        Ok(m) if m.is_dir() => sum + folder_size(&entry.path()),
        Ok(m) => sum + m.len(),
        Err(_) => sum,
    })
}

fn image_sources(blocks: &[Block], out: &mut Vec<String>) {
    for block in blocks {
        match block {
            Block::Image { src, .. } => out.push(src.clone()),
            Block::Quote(inner) => image_sources(inner, out),
            Block::List { items, .. } => items.iter().for_each(|item| image_sources(item, out)),
            _ => {}
        }
    }
}

/// Reads everything a page shows; run off the UI thread.
fn load(id: &str, folder: Option<PathBuf>, ask: bool, cache: &Path, fetch: &Fetch<'_>) -> Loaded {
    let details = ask.then(|| gallery::details(id, fetch).ok()).flatten();
    let text_of = |url: &Option<String>| url.as_ref().and_then(|u| Some((gallery::text_asset(u, fetch).ok()?, u.clone())));
    let document = |file: &str, url: fn(&Details) -> &Option<String>| {
        let local = folder.as_ref().and_then(|dir| Some((find_file(dir, file)?, Base::Folder(dir.clone()))));
        let (text, base) = local.or_else(|| {
            let (text, url) = text_of(url(details.as_ref()?))?;
            let base = url.rsplit_once('/').map_or(url.clone(), |(dir, _)| format!("{dir}/"));
            Some((text, Base::Url(base)))
        })?;
        let blocks = markdown::parse_document(&text);
        Some(Document { text, base, blocks })
    };
    let readme = document("README.md", |d| &d.readme);
    let changelog = document("CHANGELOG.md", |d| &d.changelog);
    let manifest = match &folder {
        Some(_) => None,
        None => details.as_ref().and_then(|d| serde_json::from_str(&text_of(&d.manifest)?.0).ok()),
    };
    let mut images = HashMap::new();
    for document in [&readme, &changelog].into_iter().flatten() {
        let mut sources = Vec::new();
        image_sources(&document.blocks, &mut sources);
        for src in sources {
            let found = document.base.image(&src).and_then(|at| match &document.base {
                Base::Folder(_) => Some(PathBuf::from(at)).filter(|p| p.is_file()),
                Base::Url(_) => gallery::image_path(&at, cache, fetch).ok(),
            });
            if let Some(path) = found {
                images.insert(src, path);
            }
        }
    }
    Loaded {
        size: folder.as_deref().map(folder_size),
        modified: folder.as_ref().and_then(|d| d.metadata().ok()?.modified().ok()),
        details,
        manifest,
        readme,
        changelog,
        images,
    }
}

/// `toLocaleString` of a count.
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

fn ago(then_ms: u64) -> String {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    crate::terminal::shell_ui::format_from_now(then_ms, now)
}

fn published(timestamp: Option<&str>) -> Option<String> {
    let seconds = timestamp.and_then(crate::extensions::epoch_seconds)?;
    Some(ago(seconds.max(0) as u64 * 1000))
}

/// `JSON.stringify(default ?? getDefaultValue(type), null, 2)`.
fn default_of(schema: &Value) -> String {
    let value = schema.get("default").cloned().unwrap_or_else(|| {
        let kind = schema["type"].as_str().or_else(|| schema["type"][0].as_str());
        match kind {
            Some("boolean") => Value::Bool(false),
            Some("integer" | "number") => 0.into(),
            Some("string") => "".into(),
            Some("array") => Value::Array(Vec::new()),
            Some("object") => Value::Object(Default::default()),
            _ => Value::Null,
        }
    });
    serde_json::to_string_pretty(&value).unwrap_or_default()
}

fn table(label: &'static str, headers: &[&'static str], mut rows: Vec<Vec<String>>) -> Option<Feature> {
    rows.sort_by(|a, b| a.first().cmp(&b.first()));
    (!rows.is_empty()).then(|| Feature { label, headers: headers.to_vec(), rows, markdown: String::new() })
}

/// The Features tab's entries for what Contributions covers, by label.
fn features(id: &str, manifest: &Value) -> Vec<Feature> {
    let extension = Extension { id: id.to_string(), dir: PathBuf::new(), builtin: false, manifest: manifest.clone() };
    let found = contributions(std::slice::from_ref(&extension));
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();

    let settings = found.configuration.iter().flat_map(|c| &c.properties).map(|(key, schema)| {
        let description = schema.get("markdownDescription").unwrap_or(&schema["description"]);
        vec![key.clone(), text(description), default_of(schema)]
    });
    let overrides = found.configuration_defaults.iter().flat_map(|(key, value)| match key.strip_prefix('[') {
        Some(_) => {
            let languages = key.trim_matches(['[', ']']).split("][").collect::<Vec<_>>().join(", ");
            let inner = value.as_object().into_iter().flatten();
            inner.map(|(k, v)| vec![languages.clone(), k.clone(), serde_json::to_string_pretty(v).unwrap_or_default()]).collect()
        }
        None => vec![vec![String::new(), key.clone(), serde_json::to_string_pretty(value).unwrap_or_default()]],
    });

    // Keybindings of commands the extension doesn't declare are listed too, without a title.
    let mut ids: Vec<(String, String)> = found.commands.iter().map(|c| (c.command.clone(), c.title.clone())).collect();
    for binding in &found.keybindings {
        if !ids.iter().any(|(id, _)| *id == binding.command) {
            ids.push((binding.command.clone(), String::new()));
        }
    }
    let commands = ids.into_iter().map(|(command, title)| {
        let keys: Vec<String> = found.keybindings.iter().filter(|b| b.command == command).map(|b| crate::keymap::key_label(&b.key.to_ascii_lowercase().replace('+', "-"))).collect();
        let mut contexts: Vec<&str> = found
            .menus
            .iter()
            .filter(|(menu, items)| *menu != "commandPalette" && items.iter().any(|i| i.command == command))
            .map(|(menu, _)| menu.as_str())
            .collect();
        contexts.sort_unstable();
        let hidden = found
            .menus
            .get("commandPalette")
            .is_some_and(|items| items.iter().any(|i| i.command == command && i.when.as_deref() == Some("false")));
        if !hidden {
            contexts.insert(0, "commandPalette");
        }
        vec![command, title, keys.join(", "), contexts.join(", ")]
    });

    let colors = found.colors.iter().map(|c| {
        let contrast = c.high_contrast.clone().unwrap_or_default();
        vec![c.id.clone(), c.description.clone(), c.dark.clone(), c.light.clone(), contrast]
    });

    let mut themes = String::new();
    for (key, title) in [("themes", "Color Themes"), ("iconThemes", "File Icon Themes"), ("productIconThemes", "Product Icon Themes")] {
        let listed = manifest["contributes"][key].as_array().into_iter().flatten();
        let labels: String = listed.map(|t| format!("- {}\n", text(&t["label"]))).collect();
        if !labels.is_empty() {
            themes.push_str(&format!("### {title}\n\n{labels}\n"));
        }
    }

    let snippets = manifest["contributes"]["snippets"].as_array();
    let mark = |on: bool| if on { "\u{2714}\u{FE0E}" } else { "\u{2014}" }.to_string();
    let languages = found.languages.iter().map(|l| {
        let extensions = l.extensions.join(" ");
        let grammar = mark(found.grammars.iter().any(|g| g.language.as_deref() == Some(&l.id)));
        let snippet = mark(snippets.into_iter().flatten().any(|s| s["language"] == l.id.as_str()));
        vec![l.id.clone(), l.aliases.first().cloned().unwrap_or_default(), extensions, grammar, snippet]
    });

    let mut out: Vec<Feature> = [
        table("Colors", &["ID", "Description", "Dark Default", "Light Default", "High Contrast Default"], colors.collect()),
        table("Commands", &["ID", "Title", "Keyboard Shortcuts", "Menu Contexts"], commands.collect()),
        table("Programming Languages", &["ID", "Name", "File Extensions", "Grammar", "Snippets"], languages.collect()),
        table("Settings", &["ID", "Description", "Default"], settings.collect()),
        table("Settings Default Overrides", &["Languages", "Setting", "Override Value"], overrides.collect()),
        (!themes.is_empty()).then(|| Feature { label: "Themes", markdown: themes, ..Feature::default() }),
    ]
    .into_iter()
    .flatten()
    .collect();
    out.sort_by_key(|f| f.label);
    out
}

/// Code-OSS "Runtime Status", for an extension the running host has.
fn runtime_status(id: &str, manifest: &Value, cx: &App) -> Option<Feature> {
    let host = cx.try_global::<ExtHostGlobal>()?.0.read(cx);
    if !host.hosts(id) || (manifest["main"].is_null() && manifest["browser"].is_null()) {
        return None;
    }
    let activation = match host.activation(id) {
        None => "Not yet activated".to_string(),
        Some(a) => match a.startup {
            true => format!("Activated on Startup: `{}ms`", a.call),
            false => format!("Activated by `{}` event: `{}ms`", a.event, a.call),
        },
    };
    let mut markdown = format!("### Activation\n\n{activation}");
    let errors = host.runtime_errors(id);
    if !errors.is_empty() {
        markdown.push_str(&format!("\n\n### Uncaught Errors ({})", errors.len()));
        errors.iter().for_each(|e| markdown.push_str(&format!("\n\n{e}")));
    }
    Some(Feature { label: "Runtime Status", markdown, ..Feature::default() })
}

impl Workbench {
    /// Opens or shows the editor of `id`; a single click on a row opens it as a preview.
    pub(crate) fn open_extension(&mut self, id: &str, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        let id = id.to_ascii_lowercase();
        let open = self.area.content.iter().find(|(_, c)| matches!(c, TabContent::Extension(of) if *of == id));
        match open.map(|(&tab, _)| tab) {
            Some(tab) => {
                if !preview {
                    self.area.model.pin(tab);
                }
                self.area.model.activate(tab);
            }
            None => {
                let name = self.extension_entry(&id, cx).display_name;
                let tab = self.area.model.open_custom_as(format!("Extension: {name}"), preview);
                self.area.content.insert(tab, TabContent::Extension(id.clone()));
            }
        }
        let editor = self.extensions.editors.entry(id.clone()).or_default();
        // A page Open VSX didn't answer for is asked about again.
        if !editor.loading && editor.loaded.details.is_none() {
            editor.of = None;
        }
        self.load_extension_page(&id, cx);
        self.tabs_changed(true, window, cx);
    }

    /// Loads a page's contents, again when another version has been installed.
    fn load_extension_page(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        let state = installed.read(cx);
        let found = state.all().iter().find(|e| e.id == id);
        let version = found.map(|e| Entry::installed(e).version);
        let folder = found.map(|e| e.dir.clone());
        let fetch = state.fetch();
        let cache = self.extensions.icon_cache.with_file_name("extension-images");
        let Some(editor) = self.extensions.editors.get_mut(id) else { return };
        // Installing what was read from Open VSX changes nothing on the page.
        if editor.loading || editor.of.as_ref().is_some_and(|of| of.is_none() || *of == version) {
            return;
        }
        editor.of = Some(version);
        editor.loading = true;
        let ask = unavailable(id).is_none();
        let id = id.to_string();
        if ask {
            self.fetch_listing(id.clone(), cx);
        }
        cx.spawn(async move |this, cx| {
            let wanted = id.clone();
            let loaded = cx.background_spawn(async move { load(&wanted, folder, ask, &cache, &*fetch) }).await;
            let _ = this.update(cx, |wb, cx| {
                let Some(editor) = wb.extensions.editors.get_mut(&id) else { return };
                editor.loaded = loaded;
                editor.loading = false;
                let title = format!("Extension: {}", wb.extension_entry(&id, cx).display_name);
                let tabs: Vec<u64> = wb
                    .area
                    .content
                    .iter()
                    .filter(|(_, c)| matches!(c, TabContent::Extension(of) if *of == id))
                    .map(|(&tab, _)| tab)
                    .collect();
                tabs.into_iter().for_each(|tab| wb.area.model.set_title(tab, &title));
                cx.notify();
            });
        })
        .detach();
    }

    /// The row data of `id`: the installed extension's, filled in with what Open VSX says.
    pub(super) fn extension_entry(&self, id: &str, cx: &App) -> Entry {
        let details = self.extensions.editors.get(id).and_then(|e| e.loaded.details.as_ref()).map(|d| Entry::gallery(d.ext.clone()));
        let listed = || {
            let rows = self.extensions.results.entries.iter();
            self.extensions.details.get(id).or_else(|| rows.clone().find(|e| e.id == id)).cloned()
        };
        let gallery = details.or_else(listed);
        let local = installed_global(cx).and_then(|i| i.read(cx).all().iter().find(|e| e.id == id).map(Entry::installed));
        let mut entry = match (local, gallery) {
            (Some(local), Some(gallery)) => Entry {
                publisher_name: gallery.publisher_name,
                verified: gallery.verified,
                downloads: gallery.downloads,
                rating: gallery.rating,
                reviews: gallery.reviews,
                deprecated: gallery.deprecated,
                icon_url: gallery.icon_url,
                ..local
            },
            (Some(entry), None) | (None, Some(entry)) => entry,
            (None, None) => {
                let publisher = crate::extensions::publisher_of(id).to_string();
                Entry {
                    id: id.to_string(),
                    display_name: id.to_string(),
                    description: unavailable(id).unwrap_or_default(),
                    publisher_name: publisher.clone(),
                    publisher,
                    unavailable: unavailable(id).is_some(),
                    ..Entry::default()
                }
            }
        };
        if let Some(name) = crate::extensions::publisher_names(cx).get(&entry.publisher.to_ascii_lowercase()) {
            entry.publisher_name = name.clone();
        }
        entry
    }

    /// The buttons under the description, in Code-OSS's order.
    fn extension_actions(&mut self, entry: &Entry, cx: &mut Context<Self>) -> Vec<Button> {
        let Some(installed) = installed_global(cx) else { return Vec::new() };
        let state = installed.read(cx);
        let id = entry.id.clone();
        if state.is_installing(&id) {
            return vec![button("Installing", |_, _, _| {})];
        }
        let versions: Vec<edoctsur_import::Meta> = self.extensions.listings.get(&id).map_or_else(Vec::new, |l| l.versions.clone());
        let specific = |id: &str| {
            let id = id.to_string();
            item("Install Specific Version...", true, move |wb, window, cx| wb.pick_extension_version(&id, window, cx))
        };
        let Some(found) = state.all().iter().find(|e| e.id == id) else {
            let known = self.extensions.editors.get(&id).is_some_and(|e| e.loaded.details.is_some());
            if entry.unavailable || !known {
                return Vec::new();
            }
            let (release, pre) = self.extension_channels(&id, cx);
            let target = id.clone();
            let label = if release { "Install" } else { "Install Pre-Release" };
            let mut install = button(label, move |wb, window, cx| wb.install_extension(&target, !release, window, cx));
            install.prominent = true;
            if release && pre {
                let target = id.clone();
                install.menu.push(item("Install Pre-Release Version", true, move |wb, window, cx| {
                    wb.install_extension(&target, true, window, cx)
                }));
            }
            return vec![install];
        };

        let mut out = Vec::new();
        let enabled = state.is_enabled(&id, cx);
        let gallery = self.extensions.editors.get(&id).is_some_and(|e| e.loaded.details.is_some());
        if state.needs_restart(&id, cx) {
            out.push(button("Restart Extensions", |wb, window, cx| {
                wb.run_command("workbench.action.restartExtensionHost", window, cx);
            }));
        }
        if let Some(meta) = state.outdated().iter().find(|m| m.id == id) {
            let target = id.clone();
            let mut update = button(format!("Update to v{}", meta.version), move |wb, window, cx| {
                wb.update_listed_extension(&target, window, cx)
            });
            update.prominent = true;
            out.push(update);
        }
        if enabled {
            for kind in themes::kinds(&id, cx) {
                let target = id.clone();
                out.push(button(kind.title(), move |wb, window, cx| wb.pick_theme(&target, kind, window, cx)));
            }
        }
        let has_folder = self.folder.is_some();
        let toggle = |label: &str, on: bool| {
            let target = id.clone();
            let mut toggle = button(label, move |wb, window, cx| wb.set_extension_enabled(&target, on, window, cx));
            if has_folder {
                let target = id.clone();
                toggle.menu.push(item(&format!("{label} (Workspace)"), true, move |wb, window, cx| {
                    wb.change_enablement(&target, on, true, window, cx)
                }));
            }
            toggle
        };
        if !enabled {
            out.push(toggle("Enable", true));
        }
        let pre_release = state.is_pre_release(&id, cx);
        if !found.builtin && versions.iter().any(|m| m.pre_release != pre_release) {
            let target = id.clone();
            let label = if pre_release { "Switch to Release Version" } else { "Switch to Pre-Release Version" };
            out.push(button(label, move |wb, window, cx| wb.switch_extension_channel(&target, !pre_release, window, cx)));
        }
        if enabled {
            out.push(toggle("Disable", false));
        }
        if !found.builtin {
            let target = id.clone();
            let mut uninstall = button("Uninstall", move |wb, window, cx| wb.uninstall_extension(&target, window, cx));
            if !versions.is_empty() {
                uninstall.menu.push(specific(&id));
            }
            out.push(uninstall);
            if gallery {
                let on = state.auto_update(&id, cx);
                let target = id.clone();
                let mut auto = button("Auto Update", move |_, _, cx| {
                    if let Some(installed) = installed_global(cx) {
                        installed.update(cx, |s, cx| s.set_auto_update(&target, !on, cx));
                    }
                });
                auto.checked = Some(on);
                out.push(auto);
            }
        }
        let target = entry.clone();
        out.push(button("Manage", move |wb, window, cx| {
            let at = window.mouse_position();
            wb.open_extension_menu(target.clone(), at, window, cx)
        }));
        out
    }

    /// What the editor of `id` shows now.
    pub(crate) fn extension_page(&mut self, id: &str, cx: &mut Context<Self>) -> Option<PageData> {
        self.extensions.editors.get(id)?;
        let entry = self.extension_entry(id, cx);
        let actions = self.extension_actions(&entry, cx).into_iter().map(|b| b.label).collect();
        let installed = installed_global(cx)?;
        let state = installed.read(cx);
        let found = state.all().iter().find(|e| e.id == id);
        let editor = self.extensions.editors.get(id)?;
        let loaded = &editor.loaded;
        let manifest = found.map(|e| &e.manifest).or(loaded.manifest.as_ref());

        let dependencies = manifest.map(|m| strings(&m["extensionDependencies"])).unwrap_or_default();
        let pack = manifest.map(|m| strings(&m["extensionPack"])).unwrap_or_default();
        let is_pack_category = manifest.is_some_and(|m| strings(&m["categories"]).iter().any(|c| c.eq_ignore_ascii_case("extension packs")));
        let mut tabs = vec![Tab::Details];
        tabs.extend(manifest.map(|_| Tab::Features));
        tabs.extend(loaded.changelog.as_ref().map(|_| Tab::Changelog));
        tabs.extend((!dependencies.is_empty()).then_some(Tab::Dependencies));
        tabs.extend((!pack.is_empty() && !is_pack_category).then_some(Tab::Pack));

        let tab = Some(editor.tab).filter(|t| tabs.contains(t)).unwrap_or_default();
        let document = |found: &Option<Document>, none: &'static str| match found {
            Some(d) => Body::Markdown { text: d.text.clone(), base: d.base.clone() },
            None if editor.loading => Body::Loading,
            None => Body::Nothing(none),
        };
        let body = match tab {
            Tab::Details => document(&loaded.readme, "No README available."),
            Tab::Changelog => document(&loaded.changelog, "No Changelog available."),
            Tab::Features => {
                let mut all: Vec<Feature> = manifest.and_then(|m| runtime_status(id, m, cx)).into_iter().collect();
                all.extend(manifest.map(|m| features(id, m)).unwrap_or_default());
                if all.is_empty() { Body::Nothing("No features contributed.") } else { Body::Features(all) }
            }
            Tab::Dependencies => Body::Extensions(dependencies),
            Tab::Pack => Body::Extensions(pack),
        };

        let details = loaded.details.as_ref();
        let header = Header {
            name: entry.display_name.clone(),
            publisher: entry.publisher_name.clone(),
            verified: entry.verified,
            installs: (entry.downloads > 0).then(|| thousands(entry.downloads)),
            rating: entry.rating.filter(|_| entry.reviews > 0).map(|r| ((r * 2.0).round() / 2.0, entry.reviews)),
            description: entry.description.clone(),
            actions,
        };

        let listing = self.extensions.listings.get(id);
        let row = |name: &str, value: String| (name.to_string(), value);
        let mut info: Info = Vec::new();
        if let Some(found) = found {
            let mut rows = vec![row("Identifier", id.to_string())];
            if !found.builtin {
                rows.push(row("Version", entry.version.clone()));
            }
            if let Some(at) = loaded.modified.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()) {
                rows.push(row("Last Updated", ago(at.as_millis() as u64)));
            }
            if details.is_none() && !found.builtin && !editor.loading {
                rows.push(row("Source", if crate::extensions::is_vsix(id, cx) { "VSIX" } else { "Local" }.to_string()));
            }
            if let Some(size) = loaded.size {
                rows.push(row("Size", crate::editor_area::model::format_size(size)));
            }
            info.push(("Installation", rows));
        }
        if let Some(details) = details {
            let mut rows = Vec::new();
            if found.is_none() {
                rows.push(row("Identifier", id.to_string()));
                rows.push(row("Version", details.ext.version.clone()));
            }
            let first = listing.and_then(|l| l.versions.last()).and_then(|m| published(m.published.as_deref()));
            rows.extend(first.map(|when| row("Published", when)));
            rows.extend(published(Some(&details.updated)).map(|when| row("Last Released", when)));
            info.push(("Marketplace", rows));
        }
        let categories = manifest.map(|m| strings(&m["categories"])).unwrap_or_default();
        if !categories.is_empty() {
            info.push(("Categories", categories.into_iter().map(|c| (c, String::new())).collect()));
        }
        if let Some(details) = details {
            let page = super::gallery_link(&entry);
            let links = [
                ("Marketplace", Some(page)),
                ("Repository", details.repository.clone()),
                ("License", details.license_url.clone()),
                ("Homepage", details.homepage.clone()),
            ];
            let web = |url: &String| url.starts_with("https://") || url.starts_with("http://");
            info.push(("Resources", links.into_iter().filter_map(|(n, u)| Some(row(n, u.filter(web)?))).collect()));
        }

        Some(PageData { header, tabs: tabs.into_iter().map(Tab::label).collect(), body, info })
    }
}

/// An element tests can find.
fn part(selector: impl Into<SharedString>) -> Div {
    let selector: SharedString = selector.into();
    div().debug_selector(move || selector.to_string())
}

impl Workbench {
    /// `width` is the editor area's, unscaled.
    pub(crate) fn render_extension_editor(&mut self, id: &str, width: f32, cx: &mut Context<Self>) -> AnyElement {
        self.load_extension_page(id, cx);
        let Some(page) = self.extension_page(id, cx) else { return div().into_any_element() };
        let entry = self.extension_entry(id, cx);
        let s = ui_scale(cx);
        let fg = color(cx, "editor.foreground");
        let line = color(cx, "panelSection.border");
        div()
            .size_full()
            .flex()
            .justify_center()
            .text_color(fg)
            .text_size(px(14. * s))
            .child(
                div()
                    .w(gpui::relative(0.95))
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_extension_header(&entry, &page.header, cx))
                    .child(self.render_extension_tabs(id, &page.tabs, cx).border_b_1().border_color(line))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .child(self.render_extension_body(id, &page.body, cx))
                            // `.narrow-width`: no column under 500px.
                            .when(width >= 500. && matches!(page.body, Body::Markdown { .. } | Body::Nothing(_) | Body::Loading), |d| {
                                d.child(self.render_extension_info(id, &page.info, cx))
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_extension_header(&mut self, entry: &Entry, header: &Header, cx: &mut Context<Self>) -> Div {
        let s = ui_scale(cx);
        let link = color(cx, "editor.foreground");
        let picture = match self.extension_icon(entry, cx) {
            Some(path) => img(path).size(px(128. * s)).into_any_element(),
            None => icon("extensions-large", 128. * s, color(cx, "icon.foreground")).into_any_element(),
        };
        let separated = |d: Div| d.ml(px(14. * s)).pl(px(14. * s)).border_l_1().border_color(rgba(0x808080b3));
        let (name, namespace) = (entry.publisher_name.clone(), entry.publisher.clone());
        let publisher = part("ext-editor-publisher")
            .id("ext-editor-publisher")
            .flex()
            .items_center()
            .gap(px(4. * s))
            .cursor_pointer()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(link)
            .tooltip(tooltip_text(format!("Publisher ({})", header.publisher)))
            .child(header.publisher.clone())
            .when(header.verified, |d| {
                let tint = color(cx, "extensionIcon.verifiedForeground");
                d.child(part("ext-editor-verified").child(icon("verified-filled", 16. * s, tint)))
            })
            .on_click(cx.listener(move |wb, _, window, cx| wb.search_publisher(&name, &namespace, window, cx)));
        let installs = header.installs.clone().map(|count| {
            separated(part("ext-editor-installs"))
                .flex()
                .items_center()
                .gap(px(3. * s))
                .child(icon("cloud-download", 14. * s, link))
                .child(count)
        });
        let rating = header.rating.map(|(stars, reviews)| {
            let gold = color(cx, "extensionIcon.starForeground");
            separated(part("ext-editor-rating"))
                .flex()
                .items_center()
                .children((1..=5).map(|i| {
                    let glyph = match stars - (i - 1) as f32 {
                        full if full >= 1.0 => "star-full",
                        half if half >= 0.5 => "star-half",
                        _ => "star-empty",
                    };
                    icon(glyph, 14. * s, gold)
                }))
                .child(div().ml(px(3. * s)).child(format!("({reviews})")))
        });
        let badge = |text: &'static str| div().ml(px(10. * s)).text_size(px(10. * s)).italic().child(text);
        let builtin = installed_global(cx).is_some_and(|i| i.read(cx).all().iter().any(|e| e.id == entry.id && e.builtin));
        let title = div()
            .flex()
            .items_center()
            .child(
                part("ext-editor-name")
                    .min_w_0()
                    .truncate()
                    .text_size(px(26. * s))
                    .line_height(px(30. * s))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(entry.deprecated, |d| d.line_through())
                    .child(header.name.clone()),
            )
            .children(builtin.then(|| badge("Built-in")));
        let actions = self.extension_actions(entry, cx);
        let buttons = actions.into_iter().map(|b| self.render_extension_action(entry, b, cx)).collect::<Vec<_>>();
        let status = match (entry.unavailable, entry.deprecated) {
            (true, _) => Some(entry.description.clone()),
            (false, true) => Some("This extension is deprecated as it is no longer being maintained.".to_string()),
            _ => None,
        };
        div()
            .flex_none()
            .flex()
            .pt(px(20. * s))
            .pb(px(12. * s))
            .pl(px(20. * s))
            .child(part("ext-editor-icon").flex_none().size(px(128. * s)).child(picture))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl(px(12. * s))
                    .flex()
                    .flex_col()
                    .child(title)
                    .child(
                        div()
                            .pt(px(6. * s))
                            .line_height(px(20. * s))
                            .flex()
                            .items_center()
                            .child(publisher)
                            .children(installs)
                            .children(rating),
                    )
                    .child(part("ext-editor-description").mt(px(10. * s)).truncate().child(header.description.clone()))
                    .child(div().mt(px(10. * s)).flex().flex_wrap().items_center().children(buttons))
                    .children(status.map(|text| {
                        let tint = color(cx, "problemsWarningIcon.foreground");
                        div().mt(px(6. * s)).flex().gap(px(4. * s)).child(icon("warning", 16. * s, tint)).child(text)
                    })),
            )
    }

    fn render_extension_action(&self, entry: &Entry, action: Button, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let Button { label, run, menu, prominent, checked } = action;
        let selector = format!("ext-action:{label}");
        let kind = if prominent { "extensionButton.prominent" } else { "extensionButton." };
        let themed = |name: &str| match prominent {
            true => color(cx, &format!("{kind}{name}")),
            false => color(cx, &format!("{kind}{}{}", name[..1].to_lowercase(), &name[1..])),
        };
        let (bg, fg, hover) = (themed("Background"), themed("Foreground"), themed("HoverBackground"));
        let base = part(selector)
            .id(SharedString::from(format!("ext-action:{label}")))
            .h(px(22. * s))
            .line_height(px(22. * s))
            .flex()
            .items_center()
            .gap(px(4. * s))
            .cursor_pointer()
            .on_click(cx.listener(move |wb, _, window, cx| run(wb, window, cx)));
        let row = div().mr(px(6. * s)).mb(px(4. * s)).flex().items_center();
        if label == "Manage" {
            let tool_hover = color(cx, "toolbar.hoverBackground");
            let gear = icon("gear", 16. * s, color(cx, "icon.foreground"));
            return row.child(base.rounded(px(5. * s)).px(px(3. * s)).hover(move |d| d.bg(tool_hover)).child(gear)).into_any_element();
        }
        if let Some(checked) = checked {
            let border = color(cx, "checkbox.border");
            let mark = div()
                .size(px(14. * s))
                .rounded(px(3. * s))
                .border_1()
                .border_color(border)
                .bg(color(cx, "checkbox.background"))
                .flex()
                .items_center()
                .justify_center()
                .children(checked.then(|| icon("check", 12. * s, color(cx, "checkbox.foreground"))));
            return row.child(base.child(mark).child(label)).into_any_element();
        }
        let split = !menu.is_empty();
        let id = entry.clone();
        let of = label.clone();
        row.child(
            base.px(px(5. * s))
                .rounded(px(4. * s))
                .when(split, |d| d.rounded_r(px(0.)))
                .border_1()
                .border_color(color(cx, "extensionButton.border"))
                .bg(bg)
                .text_color(fg)
                .hover(move |d| d.bg(hover))
                .child(label),
        )
        .when(split, |d| {
            d.child(
                part(format!("ext-action-more:{of}"))
                    .id(SharedString::from(format!("ext-action-more:{of}")))
                    .h(px(22. * s))
                    .flex()
                    .items_center()
                    .rounded_r(px(4. * s))
                    .border_1()
                    .border_color(color(cx, "extensionButton.border"))
                    .bg(bg)
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .child(div().w(px(1. * s)).h(px(14. * s)).bg(color(cx, "extensionButton.separator")))
                    .child(icon("chevron-down", 16. * s, fg))
                    .on_click(cx.listener(move |wb, ev: &gpui::ClickEvent, _, cx| {
                        wb.open_action_menu(&id, &of, ev.position(), cx)
                    })),
            )
        })
        .into_any_element()
    }

    fn open_action_menu(&mut self, entry: &Entry, label: &str, at: Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let found = self.extension_actions(entry, cx).into_iter().find(|b| b.label == label);
        if let Some(found) = found {
            self.show_context_menu(menu_of(vec![found.menu], at), cx);
        }
    }

    fn render_extension_tabs(&self, id: &str, tabs: &[&'static str], cx: &mut Context<Self>) -> Div {
        let s = ui_scale(cx);
        let current = self.extensions.editors.get(id).map_or(Tab::Details, |e| e.tab);
        let current = if tabs.contains(&current.label()) { current.label() } else { "Details" };
        let all = [Tab::Details, Tab::Features, Tab::Changelog, Tab::Dependencies, Tab::Pack];
        let shown = all.into_iter().filter(|t| tabs.contains(&t.label()));
        div().flex_none().h(px(36. * s)).pl(px(20. * s)).flex().items_end().children(shown.map(|tab| {
            let label = tab.label();
            let active = label == current;
            let id = id.to_string();
            part(format!("ext-tab:{label}"))
                .id(label)
                .px(px(10. * s))
                .pb(px(8. * s))
                .text_size(px(11. * s))
                .font_weight(FontWeight::BOLD)
                .cursor_pointer()
                .text_color(color(cx, if active { "panelTitle.activeForeground" } else { "panelTitle.inactiveForeground" }))
                .when(active, |d| d.border_b_1().border_color(color(cx, "panelTitle.activeBorder")))
                .child(label.to_uppercase())
                .on_click(cx.listener(move |wb, _, _, cx| {
                    if let Some(editor) = wb.extensions.editors.get_mut(&id) {
                        editor.tab = tab;
                        cx.notify();
                    }
                }))
        }))
    }

    fn render_extension_body(&mut self, id: &str, body: &Body, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = ui_scale(cx);
        let font = cx.try_global::<EditorFont>().cloned().unwrap_or_default();
        let scroll = div().id(SharedString::from(format!("ext-editor-body:{id}"))).flex_1().min_w_0().h_full().overflow_y_scroll().p(px(20. * s));
        let message = |text: &str| div().child(text.to_string()).into_any_element();
        let content = match body {
            Body::Loading => message("Loading..."),
            Body::Nothing(text) => message(text),
            Body::Markdown { .. } => {
                let loaded = self.extensions.editors.get(id).map(|e| (&e.loaded, e.tab));
                let found = loaded.and_then(|(l, tab)| {
                    let document = if tab == Tab::Changelog && l.changelog.is_some() { &l.changelog } else { &l.readme };
                    Some(markdown::render_document(&document.as_ref()?.blocks, l.images.clone(), &font, cx))
                });
                found.unwrap_or_else(|| div().into_any_element())
            }
            Body::Features(features) => self.render_extension_features(id, features, &font, cx),
            Body::Extensions(ids) => self.render_extension_list(ids, cx),
        };
        scroll.child(content)
    }

    fn render_extension_features(&mut self, id: &str, features: &[Feature], font: &EditorFont, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let picked = self.extensions.editors.get(id).map_or(0, |e| e.feature).min(features.len().saturating_sub(1));
        let hover = color(cx, "list.hoverBackground");
        let list = div().flex_none().w(px(200. * s)).flex().flex_col().children(features.iter().enumerate().map(|(i, feature)| {
            let id = id.to_string();
            part(format!("ext-feature:{}", feature.label))
                .id(feature.label)
                .h(px(22. * s))
                .line_height(px(22. * s))
                .pl(px(24. * s))
                .truncate()
                .cursor_pointer()
                .map(|d| match i == picked {
                    true => d.bg(color(cx, "list.activeSelectionBackground")).text_color(color(cx, "list.activeSelectionForeground")),
                    false => d.hover(move |d| d.bg(hover)),
                })
                .child(feature.label)
                .on_click(cx.listener(move |wb, _, _, cx| {
                    if let Some(editor) = wb.extensions.editors.get_mut(&id) {
                        editor.feature = i;
                        cx.notify();
                    }
                }))
        }));
        let view = features.get(picked).map(|feature| {
            let line = color(cx, "panelSection.border");
            let cells = |values: Vec<String>, head: bool| {
                div()
                    .flex()
                    .border_b_1()
                    .border_color(line)
                    .when(head, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .children(values.into_iter().map(|v| div().flex_1().min_w_0().px(px(10. * s)).py(px(4. * s)).child(v)))
            };
            let mut view = div()
                .flex_1()
                .min_w_0()
                .pl(px(20. * s))
                .flex()
                .flex_col()
                .child(div().text_size(px(26. * s)).font_weight(FontWeight::SEMIBOLD).pb(px(12. * s)).child(feature.label));
            if !feature.headers.is_empty() {
                view = view
                    .child(cells(feature.headers.iter().map(|h| h.to_string()).collect(), true))
                    .children(feature.rows.iter().map(|row| cells(row.clone(), false)));
            }
            if !feature.markdown.is_empty() {
                let blocks = markdown::parse_document(&feature.markdown);
                view = view.child(markdown::render_document(&blocks, HashMap::new(), font, cx));
            }
            view
        });
        div().flex().child(list).children(view).into_any_element()
    }

    /// The Dependencies and Extension Pack tabs: a click opens the extension.
    fn render_extension_list(&mut self, ids: &[String], cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        if ids.is_empty() {
            return div().child("No Dependencies").into_any_element();
        }
        let hover = color(cx, "list.hoverBackground");
        let mut rows = Vec::new();
        for id in ids {
            let id = id.to_ascii_lowercase();
            if unavailable(&id).is_none() {
                self.fetch_details(id.clone(), cx);
            }
            let entry = self.extension_entry(&id, cx);
            let picture = match self.extension_icon(&entry, cx) {
                Some(path) => img(path).size(px(36. * s)).into_any_element(),
                None => icon("extensions-large", 36. * s, color(cx, "icon.foreground")).into_any_element(),
            };
            let target = id.clone();
            rows.push(
                part(format!("ext-dependency:{id}"))
                    .id(SharedString::from(format!("ext-dependency:{id}")))
                    .flex()
                    .items_center()
                    .gap(px(12. * s))
                    .p(px(6. * s))
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .child(picture)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(entry.display_name.clone()))
                            .child(div().text_size(px(12. * s)).child(id.clone())),
                    )
                    .on_click(cx.listener(move |wb, _, window, cx| wb.open_extension(&target, false, window, cx))),
            );
        }
        div().flex().flex_col().children(rows).into_any_element()
    }

    /// The right-hand column.
    fn render_extension_info(&self, id: &str, info: &Info, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = ui_scale(cx);
        let link = color(cx, "textLink.foreground");
        let sections = info.iter().enumerate().map(|(n, (title, rows))| {
            let body = match *title {
                "Categories" => div().flex().flex_wrap().gap(px(4. * s)).children(rows.iter().map(|(name, _)| {
                    let query = format!("@category:\"{}\" ", name.to_lowercase());
                    div()
                        .id(SharedString::from(name.clone()))
                        .px(px(4. * s))
                        .py(px(2. * s))
                        .border_1()
                        .border_color(rgba(0x88888873))
                        .rounded(px(2. * s))
                        .cursor_pointer()
                        .child(name.clone())
                        .on_click(cx.listener(move |wb, _, window, cx| {
                            wb.show_extensions_view(window, cx);
                            wb.set_extensions_query(&query, cx);
                        }))
                })),
                "Resources" => div().flex().flex_col().children(rows.iter().map(|(name, url)| {
                    let (target, copied) = (url.clone(), url.clone());
                    div()
                        .id(SharedString::from(name.clone()))
                        .text_color(link)
                        .cursor_pointer()
                        .tooltip(tooltip_text(url.clone()))
                        .child(name.clone())
                        .on_click(move |_, _, cx| cx.open_url(&target))
                        .on_mouse_down(MouseButton::Right, cx.listener(move |wb, ev: &gpui::MouseDownEvent, _, cx| {
                            let entry = item("Copy Link", true, copy(copied.clone()));
                            wb.show_context_menu(menu_of(vec![vec![entry]], ev.position), cx);
                        }))
                })),
                _ => div().flex().flex_col().text_size(px(12.6 * s)).children(rows.iter().enumerate().map(|(i, (name, value))| {
                    div()
                        .flex()
                        .px(px(5. * s))
                        .py(px(2. * s))
                        .when(i % 2 == 0, |d| d.bg(rgba(0x8282820a)))
                        .child(div().w(gpui::relative(0.4)).child(name.clone()))
                        .child(div().w(gpui::relative(0.6)).min_w_0().truncate().child(value.clone()))
                })),
            };
            div()
                .flex()
                .flex_col()
                .pb(px(12. * s))
                .when(n > 0, |d| d.pt(px(12. * s)).border_t_1().border_color(rgba(0x80808038)))
                .child(div().text_size(px(16.8 * s)).pb(px(12. * s)).child(*title))
                .child(body)
        });
        div()
            .id(SharedString::from(format!("ext-editor-info:{id}")))
            .flex_none()
            .w(gpui::relative(0.25))
            .min_w(px(175. * s))
            .h_full()
            .overflow_y_scroll()
            .p(px(12. * s))
            .children(sections)
    }
}
