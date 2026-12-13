//! The Extensions side bar view: what its panes list and what its buttons and menus do.
pub(crate) mod editor;
pub(crate) mod features;
pub(crate) mod running;
#[cfg(test)]
mod editor_tests;
pub(crate) mod list;
mod row;
#[cfg(test)]
mod tests;
pub(crate) mod themes;
mod title;

use crate::app::Workbench;
use crate::context_menu::{ContextMenu, MenuAction, MenuEntry};
use crate::dialog::show_dialog;
use crate::editor_area::TabContent;
use crate::extensions::{
    EnablementState, InstalledExtensions, InstalledGlobal, auto_restart, auto_update_all,
    dismissed_notifications, epoch_seconds, publisher_names, publisher_of,
    set_dismissed_notifications,
};
use crate::notifications::Severity;
use crate::quick_input::{QuickAction, QuickItem};
use crate::text_input::{TextInput, TextInputEvent};
use edoctsur_extensions::Extension;
use edoctsur_import::gallery;
use edoctsur_import::{ExtAction, Listing, classify};
use gpui::{
    EntityId,     App, AppContext, ClipboardItem, Context, Entity, Focusable, Pixels, Point, Subscription, Task,
    UniformListScrollHandle, Window,
};
use list::{Entry, Pane};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

const PLACEHOLDER: &str = "Search Extensions in Marketplace";
const PAGE: u32 = 50;
/// Code-OSS `ExtensionsViewPaneContainer.searchDelayer`.
const DEBOUNCE: Duration = Duration::from_millis(500);
const OFFLINE: &str =
    "Unable to search the Marketplace when offline, please check your network connection.";

#[derive(Clone)]
pub(crate) struct PaneData {
    pub(crate) pane: Pane,
    pub(crate) entries: Rc<Vec<Entry>>,
    pub(crate) message: Option<(Severity, String)>,
}

/// Code-OSS `IExtensionsNotification`: the single highest-priority banner shown under the search box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExtensionNotification {
    pub(crate) key: String,
    pub(crate) message: &'static str,
    pub(crate) severity: Severity,
    pub(crate) extensions: Vec<String>,
    pub(crate) query: Option<&'static str>,
    pub(crate) action: Option<&'static str>,
}

impl ExtensionNotification {
    pub(crate) fn query_string(&self) -> String {
        self.query.map(str::to_string).unwrap_or_else(|| {
            self.extensions
                .iter()
                .map(|id| format!("@id:{id}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum GalleryAsk {
    Search(gallery::QueryParams),
    Ids(Vec<String>),
}

/// The Open VSX results behind the Marketplace and Popular panes.
#[derive(Default)]
struct Results {
    asked: Option<GalleryAsk>,
    entries: Vec<Entry>,
    total: u32,
    offset: u32,
    loading: bool,
    error: Option<String>,
    /// Dropping it drops a search a newer one replaced.
    task: Option<Task<()>>,
}

pub struct ExtensionsViewState {
    /// Test stand-in for the file picker of "Install from VSIX...".
    #[cfg(test)]
    pub(crate) vsix_picked: Vec<PathBuf>,
    pub(crate) input: Entity<TextInput>,
    pub(crate) icon_cache: PathBuf,
    /// What the panes show; trails the search box by the debounce.
    query: String,
    debounce: Option<Task<()>>,
    results: Results,
    /// Open extension editors, by id.
    editors: HashMap<String, editor::Editor>,
    /// The Features tab's list, unscaled: as dragged, and the most the tab last had room for.
    pub(crate) feature_list_width: f32,
    pub(crate) feature_list_max: f32,
    /// The "Install Extension by ID..." box, while it is the one open.
    pub(crate) id_input: Option<EntityId>,
    /// `(display name, namespace)` of the publisher last clicked, for `publisher:"name"`.
    publisher_clicked: Option<(String, String)>,
    /// `recommendations` of the folder's `.vscode/extensions.json`, and the folder they are from.
    recommended: (Option<PathBuf>, Vec<String>),
    /// Recommended extensions that aren't installed, as Open VSX describes them.
    details: HashMap<String, Entry>,
    /// Versions of the extensions on screen or asked about.
    listings: HashMap<String, Listing>,
    /// Recommended and listed ids already asked for.
    asked: HashSet<String>,
    /// Gallery icon url to its cached file.
    icons: HashMap<String, Option<PathBuf>>,
    collapsed: HashSet<Pane>,
    /// `(release, pre_release)` of the Open VSX rows that have been on screen.
    channels: HashMap<String, (bool, bool)>,
    /// The "@" suggestions: closed until the text changes, and the focused one.
    suggest_closed: bool,
    suggest_focus: usize,
    /// The user settings a theme preview replaced.
    pub(crate) before_preview: Option<serde_json::Map<String, serde_json::Value>>,
    selected: Option<(Pane, String)>,
    scroll: HashMap<Pane, UniformListScrollHandle>,
    /// Installed list order captured on view query; held across enable/disable until re-query.
    installed_order: Vec<String>,
    /// Extension host generation when `installed_order` was captured.
    installed_order_gen: u64,
    loaded: bool,
    _installed_changed: Option<Subscription>,
    _typed: Subscription,
}

impl ExtensionsViewState {
    #[cfg(test)]
    fn scroll_to(&self, pane: Pane, row: usize) {
        self.scroll[&pane].scroll_to_item(row, gpui::ScrollStrategy::Top);
    }

    pub fn new(cx: &mut Context<Workbench>) -> Self {
        // Room at the end for the clear and filter buttons.
        let input = cx.new(|cx| TextInput::new(PLACEHOLDER, cx).sized(28.0, 46.0));
        let typed = cx.subscribe(&input, |wb, _, _: &TextInputEvent, cx| wb.extensions_typed(cx));
        // Repaints the view and the activity badge when extensions change.
        let changed = installed_global(cx).map(|installed| {
            cx.observe(&installed, |wb: &mut Workbench, _, cx| {
                if wb.extensions_visible() {
                    wb.load_extensions_view(cx);
                }
                cx.notify();
            })
        });
        Self {
            #[cfg(test)]
            vsix_picked: Vec::new(),
            input,
            icon_cache: crate::exthost::data_dir().join("CachedExtensionAssets"),
            query: String::new(),
            debounce: None,
            results: Results::default(),
            editors: HashMap::new(),
            feature_list_width: features::LIST_WIDTH,
            feature_list_max: features::LIST_WIDTH,
            id_input: None,
            publisher_clicked: None,
            recommended: (None, Vec::new()),
            details: HashMap::new(),
            listings: HashMap::new(),
            asked: HashSet::new(),
            icons: HashMap::new(),
            collapsed: HashSet::new(),
            channels: HashMap::new(),
            suggest_closed: false,
            suggest_focus: 0,
            before_preview: None,
            selected: None,
            scroll: HashMap::new(),
            installed_order: Vec::new(),
            installed_order_gen: 0,
            loaded: false,
            _installed_changed: changed,
            _typed: typed,
        }
    }
}

pub(crate) fn installed_global(cx: &App) -> Option<Entity<InstalledExtensions>> {
    cx.try_global::<InstalledGlobal>().map(|g| g.0.clone())
}

fn recommendations(folder: Option<&PathBuf>) -> Vec<String> {
    let Some(text) = folder.and_then(|f| std::fs::read_to_string(f.join(".vscode/extensions.json")).ok()) else {
        return Vec::new();
    };
    let json = edoctsur_import::parse_jsonc(&text).unwrap_or_default();
    let mut seen = HashSet::new();
    json["recommendations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| Some(id.as_str()?.to_ascii_lowercase()))
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

/// Why Open VSX isn't asked for `id`, if it isn't.
fn unavailable(id: &str) -> Option<String> {
    match classify(id) {
        ExtAction::Install => None,
        ExtAction::Covered(builtin) => Some(format!("Built in ({builtin}).")),
        ExtAction::MicrosoftOnly(Some(instead)) => Some(format!("Microsoft-only; use {instead}.")),
        ExtAction::MicrosoftOnly(None) => Some("Microsoft-only.".into()),
    }
}

fn gallery_link(entry: &Entry) -> String {
    format!("https://open-vsx.org/extension/{}/{}", entry.publisher, entry.name)
}

/// Code-OSS `copyExtension`.
fn copy_text(entry: &Entry, from_gallery: bool) -> String {
    let mut text = format!(
        "Name: {}\nId: {}\nDescription: {}\nVersion: {}\nPublisher: {}",
        entry.display_name, entry.id, entry.description, entry.version, entry.publisher
    );
    if from_gallery {
        text.push_str(&format!("\nOpen VSX Link: {}", gallery_link(entry)));
    }
    text
}

fn copy(text: String) -> impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) {
    move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
}

fn item(
    label: &str,
    enabled: bool,
    run: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> MenuEntry {
    let run: MenuAction = Rc::new(run);
    MenuEntry::Action { label: label.into(), keys: None, enabled, run }
}

fn toggle_item(
    label: &str,
    checked: bool,
    enabled: bool,
    run: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> MenuEntry {
    let run: MenuAction = Rc::new(run);
    MenuEntry::Toggle { label: label.into(), keys: None, checked, enabled, run }
}

fn menu_of(groups: Vec<Vec<MenuEntry>>, at: Point<Pixels>) -> ContextMenu {
    let mut entries = Vec::new();
    for group in groups.into_iter().filter(|g| !g.is_empty()) {
        if !entries.is_empty() {
            entries.push(MenuEntry::Separator);
        }
        entries.extend(group);
    }
    ContextMenu { at, entries, above: false, open_submenu: None, anchor: None }
}

impl Workbench {
    /// `workbench.view.extensions`.
    pub(crate) fn show_extensions_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.activity = 4;
        self.show_references = false;
        self.layout.sidebar_visible = true;
        let focus = self.extensions.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn extensions_visible(&self) -> bool {
        self.layout.sidebar_visible && self.activity == 4 && !self.show_references
    }

    /// Fetches what the panes on screen need and don't have yet.
    pub(crate) fn load_extensions_view(&mut self, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        self.extensions.loaded = true;
        if self.extensions.recommended.0 != self.folder {
            self.extensions.recommended = (self.folder.clone(), recommendations(self.folder.as_ref()));
        }
        let user: Vec<String> = installed.read(cx).all().iter().filter(|e| !e.builtin).map(|e| e.id.clone()).collect();
        let all_local: HashSet<String> = installed.read(cx).all().iter().map(|e| e.id.clone()).collect();
        let query = self.extensions.query.clone();
        let panes = list::panes(&query, !user.is_empty());
        let ids = list::extract_ids(&query);
        let rec_kind = list::recommended_query(&query);
        let is_recommended = rec_kind.is_some() || query.trim().eq_ignore_ascii_case("@recommended");
        let recommended = list::text_of(&query).is_empty() || is_recommended;
        if !ids.is_empty() {
            let ask = GalleryAsk::Ids(ids.clone());
            if self.extensions.results.asked.as_ref() != Some(&ask) {
                self.extensions.results = Results { asked: Some(ask), ..Results::default() };
                let missing: Vec<String> = ids.into_iter().filter(|id| !all_local.contains(id)).collect();
                self.fetch_by_ids(missing, cx);
            }
        } else if panes.iter().any(|p| p.lists_gallery()) && !is_recommended {
            let ask = GalleryAsk::Search(list::gallery_query(&query));
            if self.extensions.results.asked.as_ref() != Some(&ask) {
                self.extensions.results = Results { asked: Some(ask), ..Results::default() };
                self.fetch_results(cx);
            }
        }
        // Only Open VSX knows which installed ones are deprecated.
        if panes.contains(&Pane::Deprecated) {
            for id in &user {
                self.fetch_details(id.clone(), cx);
            }
        }
        if recommended {
            for id in self.extensions.recommended.1.clone() {
                if !user.contains(&id) && unavailable(&id).is_none() {
                    self.fetch_details(id, cx);
                }
            }
        }
        for id in user {
            self.fetch_listing(id, cx);
        }
    }

    fn extensions_typed(&mut self, cx: &mut Context<Self>) {
        (self.extensions.suggest_closed, self.extensions.suggest_focus) = (false, 0);
        cx.notify();
        if self.extensions.input.read(cx).text().trim().is_empty() {
            self.extensions.debounce = None;
            return self.search_extensions(cx);
        }
        self.extensions.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let _ = this.update(cx, |wb, cx| wb.search_extensions(cx));
        }));
    }

    /// Puts `query` in the search box as if it had been typed.
    pub(crate) fn set_extensions_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.extensions.input.update(cx, |input, cx| input.set_text_at_end(query, cx));
        self.extensions_typed(cx);
    }

    /// Shows the panes of the text in the box, asking Open VSX again.
    pub(crate) fn search_extensions(&mut self, cx: &mut Context<Self>) {
        self.extensions.query = self.extensions.input.read(cx).text().trim().to_string();
        self.extensions.results = Results::default();
        self.extensions.installed_order.clear();
        self.load_extensions_view(cx);
        cx.notify();
    }

    /// The next page of the current search.
    fn fetch_results(&mut self, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        let Some(GalleryAsk::Search(mut params)) = self.extensions.results.asked.clone() else { return };
        let post = installed.read(cx).post();
        let offset = self.extensions.results.offset;
        let page_number = offset / PAGE + 1;
        // Open VSX can't search by publisher, so its namespace is searched and the rest dropped.
        // shortcut: only one page of that search; page through `/api/{namespace}` if it isn't enough.
        let publisher = list::publisher_filter(&self.extensions.query).map(|name| self.publisher_id(name, cx));
        if let Some(namespace) = &publisher {
            params.text = namespace.clone();
        }
        self.extensions.results.loading = true;
        self.extensions.results.task = Some(cx.spawn(async move |this, cx| {
            let page = cx
                .background_spawn(async move { gallery::query(&params, page_number, PAGE, &*post) })
                .await;
            let _ = this.update(cx, |wb, cx| {
                let results = &mut wb.extensions.results;
                results.loading = false;
                match page {
                    Ok((mut found, total)) => {
                        results.offset += PAGE;
                        // An empty page ends the list, whatever the total claims.
                        results.total = if found.is_empty() { 0 } else { total.unwrap_or(0) };
                        if let Some(namespace) = &publisher {
                            found.retain(|e| e.publisher.eq_ignore_ascii_case(namespace));
                            results.total = 0;
                        }
                        for entry in found.into_iter().map(Entry::gallery) {
                            if !results.entries.iter().any(|e| e.id == entry.id) {
                                results.entries.push(entry);
                            }
                        }
                        results.error = None;
                    }
                    Err(error) => results.error = Some(error),
                }
                cx.notify();
            });
        }));
    }

    /// Code-OSS `queryByIds`: fetches exact gallery metadata for IDs not installed locally.
    fn fetch_by_ids(&mut self, missing: Vec<String>, cx: &mut Context<Self>) {
        if missing.is_empty() {
            return;
        }
        let Some(installed) = installed_global(cx) else { return };
        let post = installed.read(cx).post();
        self.extensions.results.loading = true;
        self.extensions.results.task = Some(cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_spawn(async move { gallery::by_ids(&missing, &*post) })
                .await;
            let _ = this.update(cx, |wb, cx| {
                let results = &mut wb.extensions.results;
                results.loading = false;
                match fetched {
                    Ok(found) => {
                        results.entries = found.into_iter().map(Entry::gallery).collect();
                        results.error = None;
                    }
                    Err(error) => {
                        results.entries.clear();
                        results.error = Some(error);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn publisher_id(&self, name: &str, cx: &App) -> String {
        let clicked = self.extensions.publisher_clicked.iter().cloned().map(|(name, id)| (id, name));
        clicked
            .chain(publisher_names(cx))
            .find(|(_, shown)| shown.eq_ignore_ascii_case(name))
            .map_or_else(|| name.to_string(), |(id, _)| id)
    }

    /// Code-OSS `openSearch(\`publisher:"…"\`)`, what the publisher's name does in the editor.
    pub(crate) fn search_publisher(&mut self, name: &str, namespace: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_modal(window, cx);
        self.extensions.publisher_clicked = Some((name.to_string(), namespace.to_string()));
        self.show_extensions_view(window, cx);
        self.set_extensions_query(&format!("publisher:\"{name}\""), cx);
    }

    /// Called as the list nears its end.
    fn fetch_more_results(&mut self, cx: &mut Context<Self>) {
        let results = &self.extensions.results;
        if !results.loading && results.error.is_none() && results.offset < results.total {
            self.fetch_results(cx);
        }
    }

    fn fetch_details(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        if self.extensions.details.contains_key(&id) || !self.extensions.asked.insert(format!("details {id}")) {
            return;
        }
        let fetch = installed.read(cx).fetch();
        cx.spawn(async move |this, cx| {
            let wanted = id.clone();
            let found = cx.background_spawn(async move { gallery::details(&wanted, &*fetch) }).await;
            let _ = this.update(cx, |wb, cx| {
                match found {
                    Ok(details) => {
                        wb.extensions.details.insert(id, Entry::gallery(details.ext));
                        cx.notify();
                    }
                    // Asked again the next time it is needed.
                    Err(_) => {
                        wb.extensions.asked.remove(&format!("details {id}"));
                    }
                }
            });
        })
        .detach();
    }

    fn listing_task(&mut self, id: &str, cx: &mut Context<Self>) -> Option<Task<()>> {
        let installed = installed_global(cx)?;
        let fetch = installed.read(cx).fetch();
        let id = id.to_string();
        Some(cx.spawn(async move |this, cx| {
            let wanted = id.clone();
            let listing = cx.background_spawn(async move { edoctsur_import::listing(&wanted, &*fetch) }).await;
            let _ = this.update(cx, |wb, cx| match listing {
                Ok(listing) => {
                    wb.extensions.listings.insert(id, listing);
                    cx.notify();
                }
                Err(_) => {
                    wb.extensions.asked.remove(&id);
                }
            });
        }))
    }

    fn fetch_listing(&mut self, id: String, cx: &mut Context<Self>) {
        if self.extensions.asked.insert(id.clone())
            && let Some(task) = self.listing_task(&id, cx)
        {
            task.detach();
        }
    }

    /// The icon to draw, downloading a gallery one into the cache on first sight.
    fn extension_icon(&mut self, entry: &Entry, cx: &mut Context<Self>) -> Option<PathBuf> {
        if entry.icon_file.is_some() {
            return entry.icon_file.clone();
        }
        let url = entry.icon_url.clone()?;
        if let Some(known) = self.extensions.icons.get(&url) {
            return known.clone();
        }
        let fetch = installed_global(cx)?.read(cx).fetch();
        self.extensions.icons.insert(url.clone(), None);
        let (id, version, cache) = (entry.id.clone(), entry.version.clone(), self.extensions.icon_cache.clone());
        cx.spawn(async move |this, cx| {
            let from = url.clone();
            let path = cx
                .background_spawn(async move { gallery::icon_path(&id, &version, &from, &cache, &*fetch) })
                .await;
            let _ = this.update(cx, |wb, cx| {
                wb.extensions.icons.insert(url, path.ok());
                cx.notify();
            });
        })
        .detach();
        None
    }

    fn recommendation(&self, id: &str, user: &[&Extension]) -> Option<Entry> {
        if let Some(found) = user.iter().find(|e| e.id == id) {
            return Some(Entry::installed(found));
        }
        match unavailable(id) {
            Some(why) => Some(Entry {
                id: id.to_string(),
                display_name: id.to_string(),
                description: why,
                unavailable: true,
                ..Entry::default()
            }),
            None => self.extensions.details.get(id).cloned(),
        }
    }

    /// Code-OSS `computeExtensionsNotifications`, in its exact priority order for the kinds
    /// our data can produce: disallowed, invalid/incompatible, restart required (when
    /// `extensions.autoRestart` is off), deprecated.
    pub(crate) fn compute_extensions_notifications(&self, cx: &App) -> Vec<ExtensionNotification> {
        let Some(installed) = installed_global(cx) else { return Vec::new() };
        let state = installed.read(cx);
        let mut notifications = Vec::new();

        let mut disallowed: Vec<String> = state
            .all()
            .iter()
            .filter(|e| state.enablement_state(&e.id, cx) == EnablementState::DisabledByAllowlist)
            .map(|e| e.id.to_ascii_lowercase())
            .collect();
        disallowed.sort();
        if !disallowed.is_empty() {
            let message = if crate::policy::has_policy(cx, "extensions.allowed") {
                crate::policy::DISALLOWED_BY_POLICY_NOTIFICATION
            } else {
                "Some extensions are disabled because they are configured not to be allowed."
            };
            notifications.push(ExtensionNotification {
                key: format!("disallowedExtensions:{}", disallowed.join("-")),
                message,
                severity: Severity::Warning,
                extensions: disallowed,
                query: None,
                action: None,
            });
        }

        let mut invalid: Vec<&Extension> = state
            .all()
            .iter()
            .filter(|e| state.enablement_state(&e.id, cx) == EnablementState::DisabledByInvalidExtension)
            .collect();
        if !invalid.is_empty() {
            invalid.sort_by(|a, b| a.id.cmp(&b.id));
            let incompatible = invalid.iter().any(|e| {
                e.manifest["engines"]["vscode"]
                    .as_str()
                    .is_some_and(|v| !edoctsur_import::engine::is_engine_valid(v))
            });
            let ids: Vec<String> = invalid.iter().map(|e| e.id.to_ascii_lowercase()).collect();
            let suffix = invalid
                .iter()
                .map(|e| format!("{}@{}", e.id.to_ascii_lowercase(), e.manifest["version"].as_str().unwrap_or("")))
                .collect::<Vec<_>>()
                .join("-");
            if incompatible {
                notifications.push(ExtensionNotification {
                    key: format!("incompatibleExtensions:{suffix}"),
                    message: "Some extensions are disabled due to version incompatibility. Review and update them.",
                    severity: Severity::Warning,
                    extensions: ids,
                    query: None,
                    action: None,
                });
            } else {
                notifications.push(ExtensionNotification {
                    key: format!("invalidExtensions:{suffix}"),
                    message: "Invalid extensions detected. Review them.",
                    severity: Severity::Warning,
                    extensions: ids,
                    query: None,
                    action: None,
                });
            }
        }

        if !auto_restart(cx) {
            let mut restart: Vec<String> = state
                .all()
                .iter()
                .filter(|e| state.needs_restart(&e.id, cx))
                .map(|e| e.id.to_ascii_lowercase())
                .collect();
            restart.sort();
            if !restart.is_empty() {
                notifications.push(ExtensionNotification {
                    key: format!("restartRequired:{}", restart.join("-")),
                    message: "All extensions require a restart to apply updates.",
                    severity: Severity::Info,
                    extensions: restart,
                    query: Some("@restartrequired"),
                    action: Some("Restart Extensions"),
                });
            }
        }

        let mut deprecated: Vec<String> = state
            .all()
            .iter()
            .filter(|e| self.extensions.details.get(&e.id).is_some_and(|d| d.deprecated) && state.is_enabled(&e.id, cx))
            .map(|e| e.id.to_ascii_lowercase())
            .collect();
        deprecated.sort();
        if !deprecated.is_empty() {
            notifications.push(ExtensionNotification {
                key: format!("deprecatedExtensions:{}", deprecated.join("-")),
                message: "Deprecated extensions detected. Review them and migrate to alternatives.",
                severity: Severity::Warning,
                extensions: deprecated,
                query: None,
                action: None,
            });
        }

        notifications
    }

    /// Code-OSS `updateExtensionsNotificaiton` / `getExtensionsNotification`: prunes stale
    /// dismissed keys and returns the first computed notification if it has not been dismissed.
    pub(crate) fn extensions_notification(&self, cx: &mut App) -> Option<ExtensionNotification> {
        let computed = self.compute_extensions_notifications(cx);
        let mut kept = Vec::new();
        let mut shown = None;
        if let Some(first) = computed.first() {
            for key in dismissed_notifications(cx) {
                if computed.iter().any(|n| n.key == key) {
                    kept.push(key);
                }
            }
            if !kept.contains(&first.key) {
                shown = Some(first.clone());
            }
        }
        set_dismissed_notifications(&kept, cx);
        shown
    }

    pub(crate) fn dismiss_extensions_notification(&mut self, key: String, cx: &mut Context<Self>) {
        let mut keys = dismissed_notifications(cx);
        if !keys.contains(&key) {
            keys.push(key);
        }
        set_dismissed_notifications(&keys, cx);
        if self.extensions_notification(cx).is_none()
            && list::is_restart_required_query(&self.extensions.input.read(cx).text())
        {
            self.set_extensions_query("", cx);
        }
        cx.notify();
    }

    /// The panes of the current query and what each lists.
    pub(crate) fn extension_panes(&mut self, cx: &mut Context<Self>) -> Vec<PaneData> {
        let Some(installed) = installed_global(cx) else { return Vec::new() };
        let state = installed.read(cx);
        let query = self.extensions.query.as_str();
        let text = list::text_of(query);
        let (value, sort) = list::split_sort(query);
        let (rest, included_cats, excluded_cats) = list::split_categories(&value);
        let has_category = !included_cats.is_empty() || !excluded_cats.is_empty();
        let in_category = |e: &Extension| {
            if !has_category {
                return true;
            }
            let own: Vec<&str> = e.manifest["categories"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).collect();
            if own.is_empty() {
                return included_cats.iter().any(|c| c.eq_ignore_ascii_case("none"));
            }
            if excluded_cats.iter().any(|ex| own.iter().any(|c| c.eq_ignore_ascii_case(ex))) {
                return false;
            }
            included_cats.is_empty() || included_cats.iter().any(|inc| own.iter().any(|c| c.eq_ignore_ascii_case(inc)))
        };
        let names = publisher_names(cx);
        let outdated: HashSet<&str> = state.outdated().iter().map(|m| m.id.as_str()).collect();
        let recent = state.recently_updated(cx);
        let mut user: Vec<&Extension> = state.all().iter().filter(|e| !e.builtin).collect();
        if let Some(sort_key) = sort.as_deref() {
            user.sort_by_cached_key(|e| {
                let name = Entry::installed(e).display_name.to_lowercase();
                let listing = self.extensions.listings.get(&e.id);
                let by = match sort_key {
                    "name" => 0,
                    "installs" => u64::MAX - listing.map_or(0, |l| l.downloads),
                    "rating" => 100 - (listing.and_then(|l| l.rating).unwrap_or(0.0) * 10.0) as u64,
                    _ => 0,
                };
                (by, name)
            });
        } else {
            // Code-OSS `extensionsViews.ts`: default installed order is computed on query
            // (search change, refresh, install/uninstall, exthost restart), not on enable/disable.
            let exthost_gen = cx
                .try_global::<crate::exthost::ExtHostGlobal>()
                .map_or(0, |g| g.0.read(cx).generation());
            let set_changed = user.len() != self.extensions.installed_order.len()
                || !user.iter().all(|e| self.extensions.installed_order.contains(&e.id));
            if self.extensions.installed_order.is_empty()
                || self.extensions.installed_order_gen != exthost_gen
                || set_changed
            {
                user.sort_by_cached_key(|e| {
                    let name = Entry::installed(e).display_name.to_lowercase();
                    let by = (
                        state.enablement_state(&e.id, cx) != EnablementState::DisabledByInvalidExtension,
                        !(outdated.contains(e.id.as_str()) && state.is_enabled(&e.id, cx)),
                        !state.needs_restart(&e.id, cx),
                        !state.is_enabled(&e.id, cx),
                    );
                    (by, name)
                });
                self.extensions.installed_order = user.iter().map(|e| e.id.clone()).collect();
                self.extensions.installed_order_gen = exthost_gen;
            } else {
                let rank: HashMap<&str, usize> = self
                    .extensions
                    .installed_order
                    .iter()
                    .enumerate()
                    .map(|(i, id)| (id.as_str(), i))
                    .collect();
                user.sort_by_key(|e| rank.get(e.id.as_str()).copied().unwrap_or(usize::MAX));
            }
        }
        let rows = |keep: &dyn Fn(&Extension) -> bool| -> Vec<Entry> {
            user.iter()
                .filter(|e| keep(e) && in_category(e))
                .map(|e| Entry::installed(e))
                .filter(|e| e.matches(&text))
                .collect()
        };
        let builtins = |keep: &dyn Fn(&[&str]) -> bool| -> Vec<Entry> {
            let mut found: Vec<Entry> = state
                .all()
                .iter()
                .filter(|e| e.builtin && in_category(e))
                .filter(|e| {
                    let categories: Vec<&str> =
                        e.manifest["categories"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).collect();
                    keep(&categories)
                })
                .map(Entry::installed)
                .filter(|e| e.matches(&text))
                .collect();
            found.sort_by_cached_key(|e| e.display_name.to_lowercase());
            found
        };
        let ids = &self.extensions.recommended.1;
        let recommended = || ids.iter().filter_map(|id| self.recommendation(id, &user));
        let query_ids = list::extract_ids(query);
        let rec_kind = list::recommended_query(query);
        let feature_id = list::contribute_feature(query);
        let ws_unsup = list::workspace_unsupported(query);
        let results = &self.extensions.results;
        let mut shown = list::panes(query, !user.is_empty());
        if rest.is_empty() && !has_category {
            let toggled = title::toggled_views(cx);
            if !user.is_empty() {
                shown.extend([Pane::Enabled, Pane::Disabled]);
            }
            shown.retain(|pane| title::view_shown(pane.title(), &toggled));
        }
        let single = shown.len() == 1;
        shown
            .into_iter()
            .map(|pane| {
                let mut message = None;
                let mut entries = match pane {
                    Pane::Installed if feature_id.is_some() => {
                        let fid = feature_id.unwrap();
                        let mut found: Vec<Entry> = state
                            .all()
                            .iter()
                            .filter(|e| features::has_feature(e, fid))
                            .map(Entry::installed)
                            .collect();
                        found.sort_by_cached_key(|e| e.display_name.to_lowercase());
                        found
                    }
                    Pane::Installed => rows(&|_| true),
                    Pane::Enabled => rows(&|e| state.is_enabled(&e.id, cx)),
                    Pane::Disabled => rows(&|e| !state.is_enabled(&e.id, cx)),
                    Pane::Updates => rows(&|e| outdated.contains(e.id.as_str())),
                    Pane::RecentlyUpdated => {
                        let mut found = rows(&|e| recent.contains_key(&e.id) && !outdated.contains(e.id.as_str()));
                        if sort.is_none() {
                            found.sort_by_key(|e| std::cmp::Reverse(recent.get(&e.id).copied()));
                        }
                        found
                    }
                    Pane::Features => builtins(&|c| !c.contains(&"Themes") && !c.contains(&"Programming Languages")),
                    Pane::Themes => builtins(&|c| c.contains(&"Themes")),
                    Pane::Languages => builtins(&|c| c.contains(&"Programming Languages")),
                    Pane::Builtin => {
                        let lower = query.to_ascii_lowercase();
                        let only_enabled = lower.split_whitespace().any(|w| w == "@enabled");
                        let only_disabled = lower.split_whitespace().any(|w| w == "@disabled");
                        let mut found: Vec<Entry> = state
                            .all()
                            .iter()
                            .filter(|e| e.builtin && in_category(e))
                            .filter(|e| (!only_enabled || state.is_enabled(&e.id, cx)) && (!only_disabled || !state.is_enabled(&e.id, cx)))
                            .map(Entry::installed)
                            .filter(|e| e.matches(&text))
                            .collect();
                        found.sort_by_cached_key(|e| e.display_name.to_lowercase());
                        found
                    }
                    Pane::Recommended => recommended().filter(|r| !user.iter().any(|e| e.id == r.id)).collect(),
                    Pane::WorkspaceRecommendations => recommended().collect(),
                    Pane::OtherRecommendations => Vec::new(),
                    Pane::RestartRequired => {
                        let mut found: Vec<Entry> = state
                            .all()
                            .iter()
                            .filter(|e| state.needs_restart(&e.id, cx) && in_category(e))
                            .map(Entry::installed)
                            .filter(|e| e.matches(&text))
                            .collect();
                        found.sort_by_cached_key(|e| e.display_name.to_lowercase());
                        found
                    }
                    Pane::UntrustedUnsupported | Pane::UntrustedPartial => {
                        let want_limited = pane == Pane::UntrustedPartial;
                        match ws_unsup.as_ref() {
                            Some((kind, name_filter))
                                if (*kind == list::WorkspaceUnsupported::All)
                                    || (!want_limited && *kind == list::WorkspaceUnsupported::Untrusted)
                                    || (want_limited && *kind == list::WorkspaceUnsupported::UntrustedPartial) =>
                            {
                                let all = state.all();
                                let mut found: Vec<Entry> = all
                                    .iter()
                                    .filter(|e| state.is_enabled(&e.id, cx))
                                    .filter(|e| untrusted_matches(e, all, want_limited))
                                    .map(Entry::installed)
                                    .filter(|e| name_filter.is_empty() || e.name.to_lowercase().contains(name_filter) || e.display_name.to_lowercase().contains(name_filter))
                                    .collect();
                                found.sort_by_cached_key(|e| e.display_name.to_lowercase());
                                found
                            }
                            _ => Vec::new(),
                        }
                    }
                    Pane::Deprecated => rows(&|e| self.extensions.details.get(&e.id).is_some_and(|d| d.deprecated)),
                    Pane::Marketplace if !query_ids.is_empty() => {
                        let all = state.all();
                        query_ids
                            .iter()
                            .filter_map(|id| {
                                all.iter()
                                    .find(|e| e.id == *id)
                                    .map(Entry::installed)
                                    .or_else(|| results.entries.iter().find(|e| e.id == *id).cloned())
                            })
                            .collect()
                    }
                    Pane::Marketplace if rec_kind.is_some() => match rec_kind.as_ref().unwrap() {
                        list::RecommendedKind::Workspace => recommended().collect(),
                        list::RecommendedKind::All => recommended().filter(|r| !user.iter().any(|e| e.id == r.id)).take(8).collect(),
                        list::RecommendedKind::Search(filter) => recommended().filter(|r| r.matches(filter)).collect(),
                        list::RecommendedKind::Keymaps
                        | list::RecommendedKind::Languages
                        | list::RecommendedKind::Remotes
                        | list::RecommendedKind::Exe(_) => Vec::new(),
                    },
                    Pane::Popular | Pane::Marketplace => results.entries.clone(),
                };
                if let (true, Some(error)) = (pane.lists_gallery(), &results.error) {
                    // A transport failure never got an answer from the server.
                    let offline = !error.starts_with("HTTP ") && !error.starts_with("Invalid ");
                    let (severity, mut text_shown) = if offline {
                        (Severity::Warning, OFFLINE.to_string())
                    } else {
                        (Severity::Error, format!("Error while fetching extensions. {error}"))
                    };
                    let local = if text.is_empty() { Vec::new() } else { rows(&|_| true) };
                    if !local.is_empty() {
                        text_shown.push_str(" Showing local extensions.");
                        entries = local;
                    }
                    message = Some((severity, text_shown));
                } else if entries.is_empty() && (single || !pane.hides_when_empty()) && !(pane.lists_gallery() && results.loading) {
                    message = Some((Severity::Info, "No extensions found.".to_string()));
                }
                for entry in &mut entries {
                    if let Some(name) = names.get(&entry.publisher.to_ascii_lowercase()) {
                        entry.publisher_name = name.clone();
                    }
                }
                PaneData { pane, entries: Rc::new(entries), message }
            })
            .collect()
    }

    /// Code-OSS `InstallAction`: a deprecated extension is asked about first.
    pub(crate) fn install_extension(&mut self, id: &str, pre_release: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        if installed.read(cx).is_installing(id) {
            return;
        }
        installed.update(cx, |s, cx| s.set_installing(id, true, cx));
        let fetch = installed.read(cx).fetch();
        let id = id.to_string();
        let wanted = id.clone();
        let asked = cx.background_spawn(async move { gallery::deprecation(&wanted, &*fetch) });
        cx.spawn_in(window, async move |this, cx| {
            // An unreachable gallery fails the install itself, with its own message.
            let deprecation = asked.await.unwrap_or_default();
            let mut answer = None;
            let mut replacement = None;
            if let Some((name, instead)) = deprecation {
                let message = format!("Are you sure you want to install '{name}'?");
                let detail = match &instead {
                    Some((other, _)) => format!("This extension is deprecated. Use the {other} extension instead."),
                    None => "This extension is deprecated as it is no longer being maintained.".to_string(),
                };
                let mut buttons = vec!["Install Anyway".to_string()];
                buttons.extend(instead.iter().map(|(other, _)| format!("Open {other}")));
                buttons.push("Cancel".into());
                replacement = instead.map(|(_, id)| id);
                let Ok(shown) = this.update_in(cx, |wb, window, cx| {
                    show_dialog(wb, Severity::Warning, message, Some(detail), buttons, window, cx)
                }) else {
                    return;
                };
                answer = Some(shown.await);
            }
            let _ = this.update_in(cx, |wb, window, cx| {
                if answer.is_some_and(|a| a != Some(0)) {
                    if let Some(installed) = installed_global(cx) {
                        installed.update(cx, |s, cx| s.set_installing(&id, false, cx));
                    }
                    if answer == Some(Some(1)) && let Some(other) = replacement {
                        wb.open_extension(&other, false, window, cx);
                    }
                    return;
                }
                wb.install_now(&id, pre_release, window, cx);
            });
        })
        .detach();
    }

    fn install_now(&mut self, id: &str, pre_release: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        let task = installed.update(cx, |s, cx| s.install_id(id, pre_release, cx));
        let id = id.to_string();
        cx.spawn_in(window, async move |this, cx| {
            let done = task.await;
            let _ = this.update_in(cx, |wb, window, cx| match done {
                Ok(plan) => {
                    for (skipped, why) in plan.skipped {
                        wb.notify(Severity::Info, format!("{skipped}: {why}"), vec![], window, cx);
                    }
                    // Code-OSS `InstallAction`: a theme extension asks for its theme right away.
                    let id = id.to_ascii_lowercase();
                    if let Some(&kind) = themes::kinds(&id, cx).first() {
                        wb.pick_theme(&id, kind, window, cx);
                    }
                }
                Err(error) => {
                    wb.notify(Severity::Error, format!("{id}: {error}"), vec![], window, cx);
                }
            });
        })
        .detach();
    }

    /// Keeps the pages that still have a tab.
    pub(crate) fn drop_closed_extension_pages(&mut self) {
        let shown = self.area.content.values().chain(self.modal.as_ref().map(|m| &m.content));
        let shown: Vec<&TabContent> = shown.collect();
        self.extensions.editors.retain(|id, _| shown.iter().any(|c| matches!(c, TabContent::Extension(of) if of == id)));
    }

    /// "Install Extension by ID...".
    pub(crate) fn ask_extension_id(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_quick_input_box("Extension ID (publisher.name)".into(), None, window, cx);
        self.extensions.id_input = self.quick.as_ref().map(|q| q.input.entity_id());
    }

    /// Installs `id` from Open VSX without asking anything, as `workbench.extensions.installExtension`.
    pub(crate) fn install_by_id(&mut self, id: &str, pre_release: bool, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        // Code-OSS `EXTENSION_IDENTIFIER_PATTERN`.
        let part = |p: &str| {
            p.starts_with(|c: char| c.is_ascii_alphanumeric()) && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        };
        if !id.split_once('.').is_some_and(|(publisher, name)| part(publisher) && part(name)) {
            return Task::ready(Err(format!("Invalid extension id: {id}")));
        }
        let Some(installed) = installed_global(cx) else { return Task::ready(Err(format!("{id}: extensions are not ready."))) };
        let task = installed.update(cx, |s, cx| s.install_id(id, pre_release, cx));
        cx.spawn(async move |_, _| task.await.map(|_| ()))
    }

    /// `(release, pre_release)` of an Open VSX row, asked once it is on screen; a release until then.
    fn extension_channels(&mut self, id: &str, cx: &mut Context<Self>) -> (bool, bool) {
        if let Some(&found) = self.extensions.channels.get(id) {
            return found;
        }
        // Not asked again after a failure: this runs on every repaint.
        if self.extensions.asked.insert(format!("channels {id}"))
            && let Some(installed) = installed_global(cx)
        {
            let fetch = installed.read(cx).fetch();
            let id = id.to_string();
            cx.spawn(async move |this, cx| {
                let wanted = id.clone();
                let found = cx.background_spawn(async move { gallery::channels(&wanted, &*fetch) }).await;
                if let Ok(found) = found {
                    let _ = this.update(cx, |wb, cx| {
                        wb.extensions.channels.insert(id, found);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        (true, false)
    }

    /// The arrow beside "Install" (Code-OSS `InstallDropdownAction`).
    fn open_install_menu(&mut self, id: &str, at: Point<Pixels>, cx: &mut Context<Self>) {
        let entries = [("Install Release Version", false), ("Install Pre-Release Version", true)]
            .into_iter()
            .map(|(label, pre_release)| {
                let id = id.to_string();
                item(label, true, move |wb, window, cx| wb.install_extension(&id, pre_release, window, cx))
            })
            .collect();
        self.show_context_menu(menu_of(vec![entries], at), cx);
    }

    /// What may replace the last "@" word of the search box, while that is offered.
    fn extension_suggestions(&self, cx: &App) -> Vec<String> {
        if self.extensions.suggest_closed {
            return Vec::new();
        }
        list::suggestions(&self.extensions.input.read(cx).text())
    }

    fn accept_suggestion(&mut self, suggestion: &str, cx: &mut Context<Self>) {
        let text = self.extensions.input.read(cx).text();
        let start = text.rfind(char::is_whitespace).map_or(0, |i| i + 1);
        self.set_extensions_query(&format!("{}{suggestion}", &text[..start]), cx);
    }

    /// The suggestion list's keys; true when `key` was one.
    fn suggestion_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let all = self.extension_suggestions(cx);
        if all.is_empty() {
            return false;
        }
        let focus = self.extensions.suggest_focus.min(all.len() - 1);
        match key {
            "down" => self.extensions.suggest_focus = (focus + 1) % all.len(),
            "up" => self.extensions.suggest_focus = (focus + all.len() - 1) % all.len(),
            "enter" | "tab" => self.accept_suggestion(&all[focus], cx),
            "escape" => self.extensions.suggest_closed = true,
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Shows why `task` on `id` failed, if it does.
    fn report_extension_task(&mut self, id: String, task: Task<Result<(), String>>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            if let Err(error) = task.await {
                let _ = this.update_in(cx, |wb, window, cx| {
                    wb.notify(Severity::Error, format!("{id}: {error}"), vec![], window, cx);
                });
            }
        })
        .detach();
    }

    fn update_listed_extension(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        let task = installed.update(cx, |s, cx| s.update_extension(id, cx));
        self.report_extension_task(id.to_string(), task, window, cx);
    }

    fn switch_extension_channel(&mut self, id: &str, pre_release: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        let task = installed.update(cx, |s, cx| s.switch_channel(id, pre_release, cx));
        self.report_extension_task(id.to_string(), task, window, cx);
    }

    fn uninstall_extension(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        let Some(question) = installed.read(cx).uninstall_prompt(id) else {
            if let Err(error) = installed.update(cx, |s, cx| s.uninstall(id, cx)) {
                self.notify(Severity::Error, error, vec![], window, cx);
            }
            return;
        };
        let buttons = vec!["Uninstall All".into(), "Cancel".into()];
        let answer = show_dialog(self, Severity::Info, question, None, buttons, window, cx);
        let id = id.to_string();
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Some(0) {
                return;
            }
            let _ = this.update_in(cx, |wb, window, cx| {
                if let Err(error) = installed.update(cx, |s, cx| s.uninstall_with_dependents(&id, cx)) {
                    wb.notify(Severity::Error, error, vec![], window, cx);
                }
            });
        })
        .detach();
    }

    /// "Install Specific Version...".
    fn pick_extension_version(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(installed), Some(listing)) = (installed_global(cx), self.extensions.listings.get(id)) else { return };
        let current = installed.read(cx).all().iter().find(|e| e.id == id).map(|e| Entry::installed(e).version);
        if listing.versions.iter().all(|m| Some(&m.version) == current.as_ref()) {
            let message = "This extension has no other versions.".to_string();
            show_dialog(self, Severity::Info, message, None, vec!["OK".into()], window, cx).detach();
            return;
        }
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let items = listing
            .versions
            .iter()
            .map(|meta| {
                let age = meta
                    .published
                    .as_deref()
                    .and_then(epoch_seconds)
                    .map(|then| crate::terminal::shell_ui::format_from_now(then.max(0) as u64 * 1000, now));
                let mut description = age.unwrap_or_default();
                if meta.pre_release {
                    description.push_str(" (pre-release)");
                }
                if current.as_ref() == Some(&meta.version) {
                    description.push_str(" (current)");
                }
                QuickItem {
                    label: meta.version.clone(),
                    label_hits: Vec::new(),
                    description: Some(description.trim().to_string()),
                    description_hits: Vec::new(),
                    keybinding: None,
                    icon: None,
                    action: QuickAction::InstallExtensionVersion { id: id.to_string(), version: meta.version.clone() },
                    separator: None,
                }
            })
            .collect();
        self.open_pick("Select Version to Install", items, window, cx);
    }

    /// Installs the version picked above; picking the current one changes nothing.
    pub(crate) fn install_extension_version(&mut self, id: &str, version: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        let meta = self.extensions.listings.get(id).and_then(|l| l.versions.iter().find(|m| m.version == version)).cloned();
        let current = installed.read(cx).all().iter().any(|e| e.id == id && e.manifest["version"] == version);
        let Some(meta) = meta.filter(|_| !current) else { return };
        let task = installed.update(cx, |s, cx| s.install_version(meta.clone(), meta.pre_release, true, cx));
        self.report_extension_task(id.to_string(), task, window, cx);
    }

    /// The gear and right-click menu of a row. A gallery row is asked about first: which
    /// entries it gets depends on its versions.
    pub(crate) fn open_extension_menu(&mut self, entry: Entry, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = installed_global(cx) else { return };
        let here = installed.read(cx).all().iter().any(|e| e.id == entry.id);
        if !here
            && !entry.unavailable
            && !self.extensions.listings.contains_key(&entry.id)
            && let Some(listed) = self.listing_task(&entry.id, cx)
        {
            cx.spawn_in(window, async move |this, cx| {
                listed.await;
                let _ = this.update(cx, |wb, cx| {
                    let menu = wb.extension_menu(&entry, at, cx);
                    wb.show_context_menu(menu, cx);
                });
            })
            .detach();
            return;
        }
        let menu = self.extension_menu(&entry, at, cx);
        self.show_context_menu(menu, cx);
    }

    fn extension_menu(&self, entry: &Entry, at: Point<Pixels>, cx: &App) -> ContextMenu {
        let Some(installed) = installed_global(cx) else { return menu_of(Vec::new(), at) };
        let state = installed.read(cx);
        let id = entry.id.clone();
        let versions: &[edoctsur_import::Meta] = self.extensions.listings.get(&id).map_or(&[], |l| &l.versions);
        let pre = versions.iter().any(|m| m.pre_release);
        let release = versions.iter().any(|m| !m.pre_release);
        let specific = |enabled: bool| {
            let id = id.clone();
            item("Install Specific Version...", enabled, move |wb, window, cx| wb.pick_extension_version(&id, window, cx))
        };
        let copy_group = |from_gallery: bool| {
            let mut group = vec![
                item("Copy", true, copy(copy_text(entry, from_gallery))),
                item("Copy Extension ID", true, copy(entry.id.clone())),
            ];
            if from_gallery {
                group.push(item("Copy Link", true, copy(gallery_link(entry))));
            }
            group
        };
        let Some(found) = state.all().iter().find(|e| e.id == id) else {
            let mut install = Vec::new();
            let allowed = state.is_allowed_id(&id, Some(&entry.publisher_name), None, false, None, cx).is_ok();
            let pre_allowed = state.is_allowed_id(&id, Some(&entry.publisher_name), None, true, None, cx).is_ok();
            if !entry.unavailable {
                let labels = [("Install", false, true, allowed), ("Install Pre-Release Version", true, pre && release, pre_allowed)];
                for (label, pre_release, shown, ok) in labels {
                    if shown {
                        let id = id.clone();
                        install.push(item(label, ok, move |wb, window, cx| wb.install_extension(&id, pre_release, window, cx)));
                    }
                }
                install.push(specific(!versions.is_empty() && allowed));
            }
            return menu_of(vec![install, copy_group(!entry.unavailable)], at);
        };
        let enabled = state.is_enabled(&id, cx);
        let can_change = state.can_change_enablement(&id, cx);
        let allowed_ext = state.is_allowed_extension(found, cx).is_ok();
        let allowed_id = state.is_allowed_id(&id, Some(&entry.publisher_name), None, false, None, cx).is_ok();
        let mut restart = Vec::new();
        if state.needs_restart(&id, cx) {
            restart.push(item("Restart Extensions", true, |wb, window, cx| {
                wb.run_command("workbench.action.restartExtensionHost", window, cx);
            }));
        }
        let toggle = |label: &str, on: bool, offered: bool| {
            let id = id.clone();
            item(label, offered, move |wb, window, cx| wb.set_extension_enabled(&id, on, window, cx))
        };
        let themes = themes::kinds(&id, cx)
            .into_iter()
            .map(|kind| {
                let id = id.clone();
                item(kind.title(), enabled, move |wb, window, cx| wb.pick_theme(&id, kind, window, cx))
            })
            .collect();
        let has_folder = self.folder.is_some();
        let toggle_here = |label: &str, on: bool, offered: bool| {
            let id = id.clone();
            item(label, offered, move |wb, window, cx| wb.change_enablement(&id, on, true, window, cx))
        };
        let mut enable = vec![toggle("Enable", true, !enabled && can_change)];
        let mut disable = vec![toggle("Disable", false, enabled && can_change)];
        if has_folder {
            enable.push(toggle_here("Enable (Workspace)", true, !enabled && can_change));
            disable.push(toggle_here("Disable (Workspace)", false, enabled && can_change));
        }
        let mut update = Vec::new();
        if !found.builtin {
            let on = state.auto_update(&id, cx);
            let offered = allowed_ext && (enabled || !auto_update_all(cx));
            let id = id.clone();
            update.push(toggle_item("Auto Update", on, offered, move |_, _, cx| {
                if let Some(installed) = installed_global(cx) {
                    installed.update(cx, |s, cx| s.set_auto_update(&id, !on, cx));
                }
            }));
            let publisher = publisher_of(&entry.id).to_string();
            let on = state.publisher_auto_update(&publisher, cx);
            update.push(toggle_item("Auto Update All (From Publisher)", on, !auto_update_all(cx), move |_, _, cx| {
                if let Some(installed) = installed_global(cx) {
                    installed.update(cx, |s, cx| s.set_publisher_auto_update(&publisher, !on, cx));
                }
            }));
        }
        let mut manage = Vec::new();
        let switch = if state.is_pre_release(&id, cx) {
            release.then_some(("Switch to Release Version", false))
        } else {
            pre.then_some(("Switch to Pre-Release Version", true))
        };
        if let Some((label, pre_release)) = switch.filter(|_| !found.builtin) {
            let id = id.clone();
            let ok = state.is_allowed_id(&id, Some(&entry.publisher_name), None, pre_release, None, cx).is_ok();
            manage.push(item(label, ok, move |wb, window, cx| wb.switch_extension_channel(&id, pre_release, window, cx)));
        }
        manage.push(specific(!found.builtin && !versions.is_empty() && allowed_id));
        let uninstall = id.clone();
        manage.push(item("Uninstall", !found.builtin, move |wb, window, cx| wb.uninstall_extension(&uninstall, window, cx)));
        let contributes = &found.manifest["contributes"];
        let mut configure = Vec::new();
        if !contributes["configuration"].is_null() {
            let query = format!("@ext:{id}");
            configure.push(item("Settings", true, move |wb, window, cx| wb.open_settings_filtered(&query, window, cx)));
        }
        if !contributes["keybindings"].is_null() {
            let query = format!("@ext:{id}");
            configure.push(item("Keyboard Shortcuts", true, move |wb, window, cx| wb.open_keybindings_filtered(&query, window, cx)));
        }
        menu_of(
            vec![
                restart,
                themes,
                enable,
                disable,
                update,
                manage,
                copy_group(!versions.is_empty()),
                configure,
            ],
            at,
        )
    }

    /// The "Filter Extensions..." button's menu.
    pub(crate) fn open_extension_filters(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let set = |label: &str, query: &'static str| {
            item(label, true, move |wb: &mut Workbench, _, cx| wb.set_extensions_query(query, cx))
        };
        let (_, sorted_by) = list::split_sort(&self.extensions.input.read(cx).text());
        let sorts = [
            ("Install Count", "installs"),
            ("Rating", "rating"),
            ("Name", "name"),
            ("Published Date", "publishedDate"),
            ("Updated Date", "updateDate"),
        ]
        .into_iter()
        .map(|(label, by)| {
            let checked = sorted_by.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(by));
            toggle_item(label, checked, true, move |wb, _, cx| {
                let (rest, _) = list::split_sort(&wb.extensions.input.read(cx).text());
                let query = format!("{rest} @sort:{by}");
                wb.set_extensions_query(query.trim_start(), cx);
            })
        })
        .collect();
        let categories = list::CATEGORIES
            .iter()
            .map(|category| {
                let query = format!("@category:\"{}\" ", category.to_lowercase());
                item(category, true, move |wb, _, cx| wb.set_extensions_query(&query, cx))
            })
            .collect();
        let menu = menu_of(
            vec![
                vec![
                    set("Featured", "@featured "),
                    set("Most Popular", "@popular "),
                    set("Recommended", "@recommended "),
                    set("Recently Published", "@recentlyPublished "),
                ],
                vec![MenuEntry::Submenu { label: "Category".into(), entries: categories }],
                vec![
                    set("Installed", "@installed "),
                    set("Updates", "@updates"),
                    set("Built-in", "@builtin "),
                    set("Enabled", "@enabled "),
                    set("Disabled", "@disabled "),
                    set("Workspace Unsupported", "@workspaceUnsupported"),
                ],
                vec![MenuEntry::Submenu { label: "Sort By".into(), entries: sorts }],
            ],
            at,
        );
        self.show_context_menu(menu, cx);
    }
}

/// Code-OSS `ExtensionManifestPropertiesService.getExtensionUntrustedWorkspaceSupportType`.
fn untrusted_support(ext: &Extension) -> Option<bool> {
    if !ext.manifest["main"].is_string() {
        return Some(true);
    }
    match &ext.manifest["capabilities"]["untrustedWorkspaces"]["supported"] {
        serde_json::Value::Bool(b) => Some(*b),
        serde_json::Value::String(s) if s == "limited" => None,
        _ => Some(false),
    }
}

/// Code-OSS `hasRestrictedSupportType`: `limited` vs `false` (including transitive dependencies).
fn untrusted_matches(ext: &Extension, all: &[Extension], want_limited: bool) -> bool {
    let own = untrusted_support(ext);
    if want_limited {
        return own.is_none();
    }
    if own == Some(false) {
        return true;
    }
    let mut stack: Vec<&str> = ext.manifest["extensionDependencies"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).collect();
    let mut seen = HashSet::new();
    while let Some(dep_id) = stack.pop() {
        let dep_lower = dep_id.to_ascii_lowercase();
        if !seen.insert(dep_lower.clone()) {
            continue;
        }
        if let Some(dep) = all.iter().find(|e| e.id == dep_lower) {
            if untrusted_support(dep) == Some(false) {
                return true;
            }
            stack.extend(dep.manifest["extensionDependencies"].as_array().into_iter().flatten().filter_map(|v| v.as_str()));
        }
    }
    false
}
