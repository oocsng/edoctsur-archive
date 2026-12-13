//! The installed extensions: enable and disable, install and uninstall, update checks and
//! Extension Bisect. `ExtensionsGlobal` and `ContributionsGlobal` hold the enabled ones.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use edoctsur_extensions::Extension;
use edoctsur_import::gallery::{self, text_asset, updates};
use edoctsur_import::install::{self, Plan, plan_gallery};
use edoctsur_import::{ExtAction, Meta, classify, install_meta, installed, latest};
use gpui::{App, AppContext, Context, Entity, Global, Task, Window};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{ContributionsGlobal, Workbench};
#[cfg(test)]
use crate::app::UserSettingsJson;
use crate::dialog::show_dialog;
use crate::exthost::{ExtHostGlobal, ExtHostService, ExtensionsGlobal};
use crate::notifications::{NotificationAction, Severity};

/// Code-OSS storage keys.
const DISABLED_KEY: &str = "extensionsIdentifiers/disabled";
/// In workspace storage, beside its own `DISABLED_KEY` list.
const ENABLED_KEY: &str = "extensionsIdentifiers/enabled";
/// With auto update on, the ids it leaves alone.
const DONOT_AUTO_UPDATE_KEY: &str = "extensions.donotAutoUpdate";
/// With auto update off, the ids that still update.
const AUTO_UPDATE_KEY: &str = "extensions.autoUpdate";
/// Ids auto update leaves alone (Code-OSS `metadata.pinned`).
const PINNED_KEY: &str = "extensionsIdentifiers/pinned";
/// Ids whose installed build came from a file (Code-OSS `metadata.source`).
const VSIX_KEY: &str = "extensionsIdentifiers/vsix";
/// Ids on the pre-release channel (Code-OSS `metadata.preRelease`).
const PRE_RELEASE_KEY: &str = "extensionsIdentifiers/preRelease";
const BISECT_KEY: &str = "extensionBisectState";
/// `[{"id", "at"}]`: when each extension was last updated, for "Recently Updated".
/// `{namespace: display name}`, as Code-OSS keeps `publisherDisplayName` of what it installs.
const PUBLISHER_NAMES_KEY: &str = "extensions/publisherDisplayNames";
const UPDATED_KEY: &str = "extensions/recentlyUpdated";
/// Code-OSS `ExtensionsListView.RECENT_UPDATE_DURATION`.
const RECENT_UPDATE_SECS: u64 = 7 * 24 * 60 * 60;
/// Code-OSS `EXTENSIONS_DISMISSED_NOTIFICATIONS_KEY`.
const DISMISSED_NOTIFICATIONS_KEY: &str = "extensions.dismissedNotifications";
/// Code-OSS `UpdatesCheckInterval`.
const UPDATE_INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);
const NO_FOLDER: &str = "There is no folder to install extensions into.";

/// Code-OSS `EnablementState` for the states edoctsur tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnablementState {
    Enabled,
    DisabledByUser,
    DisabledByAllowlist,
    DisabledByInvalidExtension,
    DisabledByBisect,
    DisabledByExtensionDependency,
}

impl EnablementState {
    pub(crate) fn is_enabled(self) -> bool {
        self == EnablementState::Enabled
    }
}

pub struct InstalledGlobal(pub Entity<InstalledExtensions>);
impl Global for InstalledGlobal {}

/// The launch. The host learns the folder first, so the first published list already leaves
/// out what this workspace has disabled.
pub(crate) fn init(builtin_dir: PathBuf, user_dir: Option<PathBuf>, fetch: Fetch, folder: Option<PathBuf>, cx: &mut App) -> Entity<InstalledExtensions> {
    if let Some(host) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
        host.update(cx, |s, _| s.set_folder(folder));
    }
    let installed = cx.new(|cx| InstalledExtensions::new(builtin_dir, user_dir, fetch, cx));
    cx.set_global(InstalledGlobal(installed.clone()));
    installed
}

/// How Open VSX is reached; tests serve pages instead.
pub type Fetch = Arc<dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync>;
pub type FetchLimited = Arc<dyn Fn(&str, u64) -> Result<Vec<u8>, String> + Send + Sync>;
pub type Post = Arc<dyn Fn(&str, &[u8]) -> Result<Vec<u8>, String> + Send + Sync>;

pub struct InstalledExtensions {
    builtin_dir: PathBuf,
    user_dir: Option<PathBuf>,
    /// Every installed extension, disabled ones too.
    all: Vec<Extension>,
    /// What the last check found newer on Open VSX.
    outdated: Vec<Meta>,
    fetch: Fetch,
    fetch_limited: FetchLimited,
    post: Post,
    checks: Option<Task<()>>,
    /// Ids being installed from Open VSX.
    installing: HashSet<String>,
}

impl InstalledExtensions {
    pub fn new(builtin_dir: PathBuf, user_dir: Option<PathBuf>, fetch: Fetch, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            builtin_dir,
            user_dir,
            all: Vec::new(),
            outdated: Vec::new(),
            fetch,
            fetch_limited: Arc::new(edoctsur_import::http_get_limited),
            post: Arc::new(edoctsur_import::http_post),
            checks: None,
            installing: HashSet::new(),
        };
        this.rescan();
        this.publish(cx);
        this
    }

    pub fn all(&self) -> &[Extension] {
        &self.all
    }

    pub fn outdated(&self) -> &[Meta] {
        &self.outdated
    }

    pub fn is_enabled(&self, id: &str, cx: &App) -> bool {
        self.enabled_ids(cx).contains(&id.to_ascii_lowercase())
    }

    pub fn is_installing(&self, id: &str) -> bool {
        self.installing.contains(&id.to_ascii_lowercase())
    }

    /// Shows `id` as installing while something is asked before the install.
    pub(crate) fn set_installing(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        let id = id.to_ascii_lowercase();
        if on {
            self.installing.insert(id);
        } else {
            self.installing.remove(&id);
        }
        cx.notify();
    }

    /// How Open VSX is reached, for the gallery views.
    pub(crate) fn fetch(&self) -> Fetch {
        self.fetch.clone()
    }

    /// Size-capped HTTP GET, for README images.
    pub(crate) fn fetch_limited(&self) -> FetchLimited {
        self.fetch_limited.clone()
    }

    /// HTTP POST, for Code-OSS's `extensionquery` gallery endpoint.
    pub(crate) fn post(&self) -> Post {
        self.post.clone()
    }

    /// Whether `id` follows the pre-release channel.
    pub(crate) fn is_pre_release(&self, id: &str, cx: &App) -> bool {
        stored_ids(PRE_RELEASE_KEY, cx).contains(&id.to_ascii_lowercase())
    }

    /// When each extension updated in the last 7 days was.
    pub(crate) fn recently_updated(&self, cx: &App) -> HashMap<String, u64> {
        let since = now().saturating_sub(RECENT_UPDATE_SECS);
        stored(UPDATED_KEY, cx)
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| Some((e["id"].as_str()?.to_string(), e["at"].as_u64()?)))
            .filter(|(_, at)| *at >= since)
            .collect()
    }

    /// The activity bar number: updates to act on plus extensions waiting for a restart.
    /// Matches Code-OSS `StatusUpdater.onServiceChange`.
    pub(crate) fn badge_count(&self, cx: &App) -> usize {
        let restart: HashSet<&str> = if auto_restart(cx) {
            HashSet::new()
        } else {
            self.all
                .iter()
                .filter(|e| !e.builtin && self.needs_restart(&e.id, cx))
                .map(|e| e.id.as_str())
                .collect()
        };
        let on = self.enabled_ids(cx);
        let delayed = auto_update_on(setting(cx, "extensions.autoUpdate"));
        let hours = update_delay(cx);
        let outdated = self
            .outdated
            .iter()
            .filter(|m| on.contains(&m.id) && !restart.contains(m.id.as_str()))
            .filter(|m| !(delayed && is_delayed(m, hours)))
            .count();
        outdated + restart.len()
    }

    #[cfg(test)]
    pub(crate) fn set_fetch(&mut self, fetch: Fetch) {
        self.fetch = fetch;
    }

    #[cfg(test)]
    pub(crate) fn set_fetch_limited(&mut self, fetch: FetchLimited) {
        self.fetch_limited = fetch;
    }

    #[cfg(test)]
    pub(crate) fn set_post(&mut self, post: Post) {
        self.post = post;
    }

    pub fn needs_restart(&self, id: &str, cx: &App) -> bool {
        cx.try_global::<ExtHostGlobal>()
            .is_some_and(|g| g.0.read(cx).needs_restart(id, cx))
    }

    fn rescan(&mut self) {
        let mut dirs = vec![(self.builtin_dir.clone(), true)];
        dirs.extend(self.user_dir.clone().map(|dir| (dir, false)));
        let (all, warnings) = edoctsur_extensions::scan(&dirs);
        for w in &warnings {
            eprintln!("edoctsur: {w}");
        }
        self.all = all;
    }

    /// Code-OSS `_computeEnablementState`: user enablement -> allowlist (non-builtin) ->
    /// invalid manifest/engine -> bisect -> dependency closure.
    fn enablement_states(&self, cx: &App) -> HashMap<String, EnablementState> {
        let user_off = disabled_ids(cx);
        let bisect_off: HashSet<String> = bisect(cx).map(|b| b.disabled().iter().cloned().collect()).unwrap_or_default();
        let allowed = allowed_config(cx);
        let pre_release = stored_ids(PRE_RELEASE_KEY, cx);
        let pub_names = publisher_names(cx);
        let mut states: HashMap<String, EnablementState> = self
            .all
            .iter()
            .map(|e| {
                let state = if user_off.contains(&e.id) {
                    EnablementState::DisabledByUser
                } else if !e.builtin
                    && check_allowed_ext(
                        allowed.as_ref(),
                        e,
                        pre_release.contains(&e.id),
                        pub_names.get(publisher_of(&e.id)).map(String::as_str),
                    )
                    .is_err()
                {
                    EnablementState::DisabledByAllowlist
                } else if !validate_extension(e).is_empty() {
                    EnablementState::DisabledByInvalidExtension
                } else if bisect_off.contains(&e.id) {
                    EnablementState::DisabledByBisect
                } else {
                    EnablementState::Enabled
                };
                (e.id.clone(), state)
            })
            .collect();
        loop {
            let broken: Vec<String> = self
                .all
                .iter()
                .filter(|e| states.get(&e.id) == Some(&EnablementState::Enabled))
                .filter(|e| {
                    names(e, "extensionDependencies").iter().any(|dep| {
                        states.get(dep).is_some_and(|s| !s.is_enabled())
                    })
                })
                .map(|e| e.id.clone())
                .collect();
            if broken.is_empty() {
                return states;
            }
            for id in broken {
                states.insert(id, EnablementState::DisabledByExtensionDependency);
            }
        }
    }

    pub(crate) fn enablement_state(&self, id: &str, cx: &App) -> EnablementState {
        let id = id.to_ascii_lowercase();
        self.enablement_states(cx)
            .get(&id)
            .copied()
            .unwrap_or(EnablementState::DisabledByUser)
    }

    /// Code-OSS `canChangeEnablement`: false when disabled by allowlist, invalid, bisect, or
    /// depending on an extension whose enablement cannot be changed.
    pub(crate) fn can_change_enablement(&self, id: &str, cx: &App) -> bool {
        let states = self.enablement_states(cx);
        let mut seen = HashSet::new();
        self.can_change_in(&id.to_ascii_lowercase(), &states, &mut seen)
    }

    fn can_change_in(
        &self,
        id: &str,
        states: &HashMap<String, EnablementState>,
        seen: &mut HashSet<String>,
    ) -> bool {
        if !seen.insert(id.to_string()) {
            return true;
        }
        match states.get(id).copied() {
            Some(
                EnablementState::DisabledByAllowlist
                | EnablementState::DisabledByInvalidExtension
                | EnablementState::DisabledByBisect,
            ) => false,
            Some(EnablementState::DisabledByExtensionDependency) => {
                let Some(ext) = self.all.iter().find(|e| e.id == id) else { return false };
                names(ext, "extensionDependencies").iter().all(|dep| {
                    states.get(dep).is_none_or(|s| s.is_enabled())
                        || self.can_change_in(dep, states, seen)
                })
            }
            _ => true,
        }
    }

    pub(crate) fn is_allowed_extension(&self, ext: &Extension, cx: &App) -> Result<(), String> {
        if ext.builtin {
            return Ok(());
        }
        let allowed = allowed_config(cx);
        let pre = self.is_pre_release(&ext.id, cx);
        let names = publisher_names(cx);
        check_allowed_ext(allowed.as_ref(), ext, pre, names.get(publisher_of(&ext.id)).map(String::as_str))
    }

    pub(crate) fn is_allowed_id(
        &self,
        id: &str,
        publisher_display_name: Option<&str>,
        version: Option<&str>,
        prerelease: bool,
        target_platform: Option<&str>,
        cx: &App,
    ) -> Result<(), String> {
        let allowed = allowed_config(cx);
        check_allowed(allowed.as_ref(), id, publisher_display_name, version, prerelease, target_platform)
    }

    pub(crate) fn validation_errors(&self, id: &str) -> Vec<String> {
        let id = id.to_ascii_lowercase();
        self.all
            .iter()
            .find(|e| e.id == id)
            .map(validate_extension)
            .unwrap_or_default()
    }

    /// Neither disabled, nor disallowed, nor invalid, nor disabled by bisect, nor depending on an installed one that is off.
    fn enabled_ids(&self, cx: &App) -> HashSet<String> {
        self.enablement_states(cx)
            .into_iter()
            .filter_map(|(id, state)| state.is_enabled().then_some(id))
            .collect()
    }

    /// The enabled extensions that aren't built in.
    fn enabled_user(&self, cx: &App) -> Vec<&Extension> {
        let on = self.enabled_ids(cx);
        self.all.iter().filter(|e| !e.builtin && on.contains(&e.id)).collect()
    }

    fn installed_refs(&self) -> Vec<&Extension> {
        self.all.iter().collect()
    }

    fn publish(&self, cx: &mut Context<Self>) {
        let on = self.enabled_ids(cx);
        let enabled: Vec<Extension> = self.all.iter().filter(|e| on.contains(&e.id)).cloned().collect();
        cx.set_global(ContributionsGlobal(edoctsur_extensions::contributions(&enabled)));
        cx.set_global(ExtensionsGlobal(enabled));
    }

    /// Rescans, reapplies the contributions and tells a running host what changed.
    fn apply_change(&mut self, cx: &mut Context<Self>) {
        self.rescan();
        let all = &self.all;
        self.outdated.retain(|m| {
            all.iter().any(|e| e.id == m.id && e.manifest["version"] != m.version.as_str())
        });
        self.publish(cx);
        crate::reload::apply_contributions(cx);
        if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
            eh.update(cx, |svc, cx| {
                svc.sync_extensions(cx);
                svc.notify_configuration_changed(cx);
            });
        }
        cx.notify();
    }

    /// `id` with the pack members that disabling takes along; enabling also takes the dependencies.
    fn with_members(&self, id: &str, enabled: bool) -> Vec<String> {
        let keys: &[&str] = if enabled {
            &["extensionPack", "extensionDependencies"]
        } else {
            &["extensionPack"]
        };
        let mut ids = vec![id.to_ascii_lowercase()];
        let mut next = 0;
        while let Some(id) = ids.get(next).cloned() {
            if let Some(ext) = self.all.iter().find(|e| e.id == id) {
                for member in keys.iter().flat_map(|key| names(ext, key)) {
                    let wanted = self.all.iter().any(|e| e.id == member && (enabled || !e.builtin));
                    if wanted && !ids.contains(&member) {
                        ids.push(member);
                    }
                }
            }
            next += 1;
        }
        ids
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        if !self.can_change_enablement(id, cx) {
            return;
        }
        let ids = self.with_members(id, enabled);
        self.store_enablement(ids, enabled, cx);
    }

    /// What disabling `id` turns off, and the questions to ask before it does.
    pub fn disable_prompts(&self, id: &str, cx: &App) -> (Vec<String>, Vec<String>) {
        let set = self
            .with_members(id, false)
            .iter()
            .filter_map(|id| self.all.iter().find(|e| e.id == *id))
            .collect();
        let on = self.enabled_ids(cx);
        let enabled: Vec<&Extension> = self.all.iter().filter(|e| on.contains(&e.id)).collect();
        let (all, questions) = install::disable_all(set, &enabled);
        (all.iter().map(|e| e.id.clone()).collect(), questions)
    }

    fn store_enablement(&mut self, ids: Vec<String>, enabled: bool, cx: &mut Context<Self>) {
        let mut off = stored_ids(DISABLED_KEY, cx);
        off.retain(|id| !ids.contains(id));
        if !enabled {
            off.extend(ids.iter().cloned());
        }
        store_ids(DISABLED_KEY, &off, cx);
        // A global choice replaces what this workspace said.
        if has_workspace(cx) {
            for key in [DISABLED_KEY, ENABLED_KEY] {
                let mut list = stored_ids_in(false, key, cx);
                list.retain(|id| !ids.contains(id));
                store_ids_in(false, key, &list, cx);
            }
        }
        self.apply_change(cx);
        if enabled && self.checks.is_some() && auto_check(cx) {
            self.check_for_updates(cx).detach();
        }
    }

    /// "Enable All Extensions" and "Disable All Installed Extensions".
    pub(crate) fn set_all_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let ids = self
            .all
            .iter()
            .filter(|e| !e.builtin && self.can_change_enablement(&e.id, cx))
            .map(|e| e.id.clone())
            .collect();
        self.store_enablement(ids, enabled, cx);
    }

    /// "Enable (Workspace)" and "Disable (Workspace)"; nothing without a folder.
    pub(crate) fn set_workspace_enabled(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        if !has_workspace(cx) || !self.can_change_enablement(id, cx) {
            return;
        }
        let ids = self.with_members(id, enabled);
        for (key, listed) in [(ENABLED_KEY, enabled), (DISABLED_KEY, !enabled)] {
            let mut list = stored_ids_in(false, key, cx);
            list.retain(|id| !ids.contains(id));
            if listed {
                list.extend(ids.iter().cloned());
            }
            store_ids_in(false, key, &list, cx);
        }
        self.apply_change(cx);
    }

    /// The lists' answer for `id`, pinned or not.
    fn follows_auto_update(&self, id: &str, cx: &App) -> bool {
        if auto_update_on(setting(cx, "extensions.autoUpdate")) {
            return !stored_ids(DONOT_AUTO_UPDATE_KEY, cx).contains(id);
        }
        // The list holds ids, publishers, and `-id` for what a publisher's entry leaves out.
        let listed = stored_ids(AUTO_UPDATE_KEY, cx);
        listed.contains(id) || (listed.contains(publisher_of(id)) && !listed.contains(&format!("-{id}")))
    }

    /// Code-OSS `isAutoUpdateEnabledFor`: the "Auto Update" check mark.
    /// Code-OSS `isAutoUpdateEnabledFor(publisher)`: the "Auto Update All (From Publisher)" mark.
    pub(crate) fn publisher_auto_update(&self, publisher: &str, cx: &App) -> bool {
        auto_update_all(cx) || stored_ids(AUTO_UPDATE_KEY, cx).contains(&publisher.to_ascii_lowercase())
    }

    pub(crate) fn set_publisher_auto_update(&mut self, publisher: &str, on: bool, cx: &mut Context<Self>) {
        set_listed(AUTO_UPDATE_KEY, &publisher.to_ascii_lowercase(), on, cx);
        cx.notify();
    }

    pub(crate) fn auto_update(&self, id: &str, cx: &App) -> bool {
        // Turned off for all, only the list counts: pins don't apply.
        self.follows_auto_update(id, cx) && (!auto_update_all(cx) || !stored_ids(PINNED_KEY, cx).contains(id))
    }

    pub(crate) fn set_auto_update(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        if auto_update_on(setting(cx, "extensions.autoUpdate")) {
            set_listed(DONOT_AUTO_UPDATE_KEY, id, !on, cx);
        } else {
            let by_publisher = stored_ids(AUTO_UPDATE_KEY, cx).contains(publisher_of(id));
            set_listed(AUTO_UPDATE_KEY, id, on && !by_publisher, cx);
            set_listed(AUTO_UPDATE_KEY, &format!("-{id}"), !on && by_publisher, cx);
        }
        if on {
            set_listed(PINNED_KEY, id, false, cx);
        }
        cx.notify();
    }

    /// Turning auto update on or off for all forgets the per-extension choices; off pins them all.
    pub(crate) fn reset_auto_update(&mut self, on: bool, cx: &mut Context<Self>) {
        store_ids(DONOT_AUTO_UPDATE_KEY, &HashSet::new(), cx);
        store_ids(AUTO_UPDATE_KEY, &HashSet::new(), cx);
        let pinned = self.all.iter().filter(|e| !on && !e.builtin).map(|e| e.id.clone()).collect();
        store_ids(PINNED_KEY, &pinned, cx);
        cx.notify();
    }

    /// Installs a local file, then its dependencies and pack from Open VSX.
    pub fn install_vsix(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let Some(dir) = self.user_dir.clone() else {
            return Task::ready(Err(NO_FOLDER.into()));
        };
        let (fetch, before, allowed) = (self.fetch.clone(), self.all.clone(), allowed_config(cx));
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_spawn(async move {
                    if let Ok(pkg) = install::vsix_manifest(&path)
                        && let (Some(pub_), Some(name)) = (pkg["publisher"].as_str(), pkg["name"].as_str())
                    {
                        let ext_id = format!("{}.{}", pub_.to_ascii_lowercase(), name.to_ascii_lowercase());
                        if let Err(reason) = check_allowed(allowed.as_ref(), &ext_id, None, pkg["version"].as_str(), false, None) {
                            return Err(not_allowed_install_error(&reason));
                        }
                    }
                    let done = install::install_vsix(&path, &dir)?;
                    let manifest = std::fs::read(done.folder.join("package.json"))
                        .ok()
                        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                        .unwrap_or(Value::Null);
                    // As Code-OSS, a VSIX stays installed when these can't be.
                    if let Err(e) = missing(&manifest, &old_pack(&before, &done.id), false, &dir, &*fetch)
                        .and_then(|metas| install_all(&metas, &dir, &*fetch))
                    {
                        eprintln!("edoctsur: cannot install dependencies of extension {}: {e}", done.id);
                    }
                    Ok::<_, String>(done.id)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if let Ok(id) = &done {
                    set_listed(PINNED_KEY, id, true, cx);
                    set_listed(VSIX_KEY, id, true, cx);
                }
                s.apply_change(cx);
            });
            done.map(drop)
        })
    }

    /// Installs the newest release from Open VSX, or the newest of all with `pre_release`, with
    /// what it needs.
    pub fn install_id(&mut self, id: &str, pre_release: bool, cx: &mut Context<Self>) -> Task<Result<Plan, String>> {
        let Some(dir) = self.user_dir.clone() else {
            return Task::ready(Err(NO_FOLDER.into()));
        };
        let (fetch, id, allowed) = (self.fetch.clone(), id.to_ascii_lowercase(), allowed_config(cx));
        if let Err(reason) = check_allowed(allowed.as_ref(), &id, None, None, pre_release, None) {
            return Task::ready(Err(not_allowed_install_error(&reason)));
        }
        self.installing.insert(id.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let wanted = id.clone();
            let done = cx
                .background_spawn(async move {
                    let (plan, metas) = plan_gallery(&wanted, pre_release, &dir, &*fetch)?;
                    for meta in &metas {
                        if let Err(reason) = check_allowed(
                            allowed.as_ref(),
                            &meta.id,
                            meta.publisher_name.as_deref(),
                            Some(&meta.version),
                            meta.pre_release,
                            meta.target_platform.as_deref(),
                        ) {
                            return Err(not_allowed_install_error(&reason));
                        }
                    }
                    install_all(&metas, &dir, &*fetch)?;
                    Ok((plan, metas))
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.installing.remove(&id);
                if let Ok((_, metas)) = &done {
                    metas.iter().for_each(|meta| remember_publisher(meta, cx));
                    if pre_release {
                        set_listed(PRE_RELEASE_KEY, &id, true, cx);
                    }
                }
                s.apply_change(cx);
            });
            done.map(|(plan, _)| plan)
        })
    }

    /// Installs exactly `meta`, older or newer, on the given channel. `pin` keeps auto update off
    /// it, as Code-OSS does for a version picked by hand.
    pub(crate) fn install_version(&mut self, meta: Meta, pre_release: bool, pin: bool, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let Some(dir) = self.user_dir.clone() else {
            return Task::ready(Err(NO_FOLDER.into()));
        };
        let allowed = allowed_config(cx);
        if let Err(reason) = check_allowed(
            allowed.as_ref(),
            &meta.id,
            meta.publisher_name.as_deref(),
            Some(&meta.version),
            pre_release,
            meta.target_platform.as_deref(),
        ) {
            return Task::ready(Err(not_allowed_install_error(&reason)));
        }
        let (fetch, before, id) = (self.fetch.clone(), self.all.clone(), meta.id.clone());
        let replacing = before.iter().any(|e| e.id == id);
        self.installing.insert(id.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let installing = meta.clone();
            let done = cx
                .background_spawn(async move { install_update(&installing, &before, &dir, &*fetch) })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.installing.remove(&id);
                if done.is_ok() {
                    remember_publisher(&meta, cx);
                    set_listed(PINNED_KEY, &id, pin, cx);
                    set_listed(VSIX_KEY, &id, false, cx);
                    set_listed(PRE_RELEASE_KEY, &id, pre_release, cx);
                    if replacing {
                        record_updated(&id, cx);
                    }
                }
                s.apply_change(cx);
            });
            done
        })
    }

    /// "Switch to Pre-Release Version" and "Switch to Release Version".
    pub(crate) fn switch_channel(&mut self, id: &str, pre_release: bool, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let (fetch, id) = (self.fetch.clone(), id.to_ascii_lowercase());
        cx.spawn(async move |this, cx| {
            let meta = cx.background_spawn(async move { latest(&id, pre_release, &*fetch) }).await?;
            this.update(cx, |s, cx| s.install_version(meta, pre_release, false, cx))
                .map_err(|e| e.to_string())?
                .await
        })
    }

    /// Removes `id` and its pack members, unless another installed extension needs one of them.
    pub fn uninstall(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let set = install::pack_closure(id, &self.all);
        if set.is_empty() {
            return Err(format!("Extension '{id}' is not installed."));
        }
        install::check_dependents(&set, &self.installed_refs())?;
        let ids = set.iter().map(|e| e.id.clone()).collect();
        self.remove(ids, cx)
    }

    /// The question before `uninstall_with_dependents`; `None` when nothing else depends on `id`.
    pub fn uninstall_prompt(&self, id: &str) -> Option<String> {
        let set = install::pack_closure(id, &self.all);
        install::uninstall_all(set, &self.installed_refs()).1
    }

    /// "Uninstall All".
    pub fn uninstall_with_dependents(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let set = install::pack_closure(id, &self.all);
        let (set, _) = install::uninstall_all(set, &self.installed_refs());
        let ids = set.iter().map(|e| e.id.clone()).collect();
        self.remove(ids, cx)
    }

    fn remove(&mut self, ids: Vec<String>, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(dir) = self.user_dir.clone() else {
            return Err(NO_FOLDER.into());
        };
        let result = ids.iter().try_for_each(|id| install::uninstall(&dir, id).map(drop));
        // A later install starts enabled, unpinned and on releases.
        for key in [DISABLED_KEY, PINNED_KEY, VSIX_KEY, PRE_RELEASE_KEY, DONOT_AUTO_UPDATE_KEY, AUTO_UPDATE_KEY] {
            let mut list = stored_ids(key, cx);
            list.retain(|id| !ids.contains(id) || installed(&dir, id));
            store_ids(key, &list, cx);
        }
        self.apply_change(cx);
        result
    }

    /// Asks Open VSX for newer versions and, with `extensions.autoUpdate` on, installs them for
    /// extensions not disabled once they are `extensions.autoUpdateDelay` hours old.
    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let Some(dir) = self.user_dir.clone() else {
            return Task::ready(());
        };
        let pre_release = stored_ids(PRE_RELEASE_KEY, cx);
        let current: Vec<(String, String, bool)> = self
            .all
            .iter()
            .filter(|e| !e.builtin)
            .filter_map(|e| {
                let version = e.manifest["version"].as_str()?.to_string();
                Some((e.id.clone(), version, pre_release.contains(&e.id)))
            })
            .collect();
        let fetch = self.fetch.clone();
        cx.spawn(async move |this, cx| {
            let asking = fetch.clone();
            let found = cx
                .background_spawn(async move { updates(&current, &*asking) })
                .await;
            let Ok((due, before)) = this.update(cx, |s, cx| {
                s.outdated = found;
                cx.notify();
                (s.due(cx), s.all.clone())
            }) else {
                return;
            };
            if due.is_empty() {
                return;
            }
            let done = cx
                .background_spawn(async move {
                    let mut done = Vec::new();
                    for meta in due {
                        match install_update(&meta, &before, &dir, &*fetch) {
                            Ok(()) => done.push(meta),
                            Err(e) => eprintln!("edoctsur: can't update {}: {e}", meta.id),
                        }
                    }
                    done
                })
                .await;
            if !done.is_empty() {
                let _ = this.update(cx, |s, cx| {
                    for meta in &done {
                        remember_publisher(meta, cx);
                        record_updated(&meta.id, cx);
                        if meta.pre_release {
                            set_listed(PRE_RELEASE_KEY, &meta.id, true, cx);
                        }
                    }
                    s.apply_change(cx);
                });
            }
        })
    }

    /// The outdated extensions auto update installs now.
    fn due(&self, cx: &App) -> Vec<Meta> {
        let hours = update_delay(cx);
        // As Code-OSS, only the ones disabled themselves (or disallowed/invalid) are left out.
        let off = disabled_ids(cx);
        let allowed = allowed_config(cx);
        self.outdated
            .iter()
            .filter(|m| !off.contains(&m.id) && self.auto_update(&m.id, cx))
            .filter(|m| {
                check_allowed(
                    allowed.as_ref(),
                    &m.id,
                    m.publisher_name.as_deref(),
                    Some(&m.version),
                    m.pre_release,
                    m.target_platform.as_deref(),
                )
                .is_ok()
            })
            .filter(|m| !is_delayed(m, hours))
            .cloned()
            .collect()
    }

    /// The Update button: installs what the last check offered for `id`, pinned or not. As
    /// Code-OSS, a VSIX install gets unpinned; any other keeps its pin, and gets one when auto
    /// update would have left it alone.
    pub fn update_extension(&mut self, id: &str, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let id = id.to_ascii_lowercase();
        let Some(dir) = self.user_dir.clone() else {
            return Task::ready(Err(NO_FOLDER.into()));
        };
        let Some(meta) = self.outdated.iter().find(|m| m.id == id).cloned() else {
            return Task::ready(Err(format!("Extension '{id}' has no update.")));
        };
        let allowed = allowed_config(cx);
        if let Err(reason) = check_allowed(
            allowed.as_ref(),
            &meta.id,
            meta.publisher_name.as_deref(),
            Some(&meta.version),
            meta.pre_release,
            meta.target_platform.as_deref(),
        ) {
            return Task::ready(Err(not_allowed_install_error(&reason)));
        }
        let pinned = stored_ids(PINNED_KEY, cx).contains(&id);
        let auto = self.follows_auto_update(&id, cx) && !disabled_ids(cx).contains(&id);
        let unpin = pinned && stored_ids(VSIX_KEY, cx).contains(&id);
        let pin = !unpin && (pinned || !auto);
        let (fetch, before) = (self.fetch.clone(), self.all.clone());
        cx.spawn(async move |this, cx| {
            let offered = meta.clone();
            let done = cx
                .background_spawn(async move { install_update(&offered, &before, &dir, &*fetch) })
                .await;
            let _ = this.update(cx, |s, cx| {
                if done.is_ok() {
                    set_listed(PINNED_KEY, &meta.id, pin, cx);
                    set_listed(VSIX_KEY, &meta.id, false, cx);
                    record_updated(&meta.id, cx);
                    remember_publisher(&meta, cx);
                    if meta.pre_release {
                        set_listed(PRE_RELEASE_KEY, &meta.id, true, cx);
                    }
                }
                s.apply_change(cx);
            });
            done
        })
    }

    /// Checks now and every 12 hours, while `extensions.autoCheckUpdates` is on.
    pub fn start_update_checks(&mut self, cx: &mut Context<Self>) {
        self.checks = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(check) =
                    this.update(cx, |s, cx| auto_check(cx).then(|| s.check_for_updates(cx)))
                else {
                    break;
                };
                if let Some(check) = check {
                    check.await;
                }
                cx.background_executor().timer(UPDATE_INTERVAL).await;
            }
        }));
    }
}

/// Rescans and reapplies what the enabled extensions contribute.
pub fn apply_change(cx: &mut App) {
    if let Some(installed) = cx.try_global::<InstalledGlobal>().map(|g| g.0.clone()) {
        installed.update(cx, |s, cx| s.apply_change(cx));
    }
}

/// An update check outside the 12 hour rhythm, after a settings change.
pub(crate) fn check_for_updates(cx: &mut App) {
    if auto_check(cx)
        && let Some(installed) = cx.try_global::<InstalledGlobal>().map(|g| g.0.clone())
    {
        installed.update(cx, |s, cx| s.check_for_updates(cx).detach());
    }
}

/// The lowercased ids in the manifest's `key` list.
fn names(ext: &Extension, key: &str) -> Vec<String> {
    ids_in(&ext.manifest, key)
}

fn ids_in(manifest: &Value, key: &str) -> Vec<String> {
    let list = manifest.get(key).and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_ascii_lowercase)
        .collect()
}

fn old_pack(before: &[Extension], id: &str) -> Vec<String> {
    before
        .iter()
        .find(|e| e.id == id)
        .map_or_else(Vec::new, |e| names(e, "extensionPack"))
}

/// What `manifest` needs from Open VSX that isn't installed: its dependencies and the members its
/// pack didn't have before. A pack member that can't be resolved is left out.
fn missing(
    manifest: &Value,
    old_pack: &[String],
    pre_release: bool,
    dir: &Path,
    fetch: &gallery::Fetch<'_>,
) -> Result<Vec<Meta>, String> {
    let members = ids_in(manifest, "extensionPack")
        .into_iter()
        .filter(|id| !old_pack.contains(id));
    let wanted = ids_in(manifest, "extensionDependencies")
        .into_iter()
        .map(|id| (id, true))
        .chain(members.map(|id| (id, false)));
    let mut metas: Vec<Meta> = Vec::new();
    for (id, required) in wanted {
        if classify(&id) != ExtAction::Install || installed(dir, &id) {
            continue;
        }
        match plan_gallery(&id, pre_release, dir, fetch) {
            Ok((_, found)) => {
                for meta in found {
                    if !metas.iter().any(|m| m.id == meta.id) {
                        metas.push(meta);
                    }
                }
            }
            Err(e) if required => return Err(e),
            Err(_) => {}
        }
    }
    Ok(metas)
}

/// Installs in order; a failure uninstalls what this call installed before it, as Code-OSS does.
fn install_all(metas: &[Meta], dir: &Path, fetch: &gallery::Fetch<'_>) -> Result<(), String> {
    for (i, meta) in metas.iter().enumerate() {
        if let Err(e) = install_meta(meta, dir, fetch) {
            for done in &metas[..i] {
                let _ = install::uninstall(dir, &done.id);
            }
            return Err(e);
        }
    }
    Ok(())
}

/// Installs the offered build, and first what that build newly needs.
fn install_update(
    meta: &Meta,
    before: &[Extension],
    dir: &Path,
    fetch: &gallery::Fetch<'_>,
) -> Result<(), String> {
    let manifest = serde_json::from_str(&text_asset(&meta.manifest, fetch)?)
        .map_err(|e| format!("Invalid manifest: {e}"))?;
    let mut metas = missing(&manifest, &old_pack(before, &meta.id), meta.pre_release, dir, fetch)?;
    metas.push(meta.clone());
    install_all(&metas, dir, fetch)
}

fn setting<'a>(cx: &'a App, key: &str) -> Option<&'a Value> {
    crate::policy::effective_setting(cx, key)
}

fn auto_check(cx: &App) -> bool {
    setting(cx, "extensions.autoCheckUpdates") != Some(&Value::Bool(false))
}

/// Whether auto update is on for all extensions.
pub(crate) fn auto_update_all(cx: &App) -> bool {
    auto_update_on(setting(cx, "extensions.autoUpdate"))
}

/// Code-OSS `AutoRestartConfigurationKey` (`extensions.autoRestart`, default false).
pub(crate) fn auto_restart(cx: &App) -> bool {
    setting(cx, "extensions.autoRestart") == Some(&Value::Bool(true))
}

/// Code-OSS `AllowedExtensionsService.getAllowedExtensionsValue`: `None` means all allowed.
fn allowed_config(cx: &App) -> Option<HashMap<String, Value>> {
    parse_allowed_config(setting(cx, "extensions.allowed"))
}

pub(crate) fn parse_allowed_config(value: Option<&Value>) -> Option<HashMap<String, Value>> {
    let map = value?.as_object()?;
    let entries: HashMap<String, Value> = map
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
        .collect();
    if entries.len() == 1 && entries.get("*") == Some(&Value::Bool(true)) {
        return None;
    }
    Some(entries)
}

pub(crate) fn not_allowed_install_error(reason: &str) -> String {
    format!("This extension cannot be installed because {reason}")
}

/// Extracts the target platform suffix from an installed folder named `<id>-<version>-<platform>`.
fn extension_target_platform(ext: &Extension) -> Option<&str> {
    let folder = ext.dir.file_name()?.to_str()?;
    let version = ext.manifest["version"].as_str()?;
    let prefix = format!("{}-{}-", ext.id, version);
    if folder.len() > prefix.len() && folder[..prefix.len()].eq_ignore_ascii_case(&prefix) {
        Some(&folder[prefix.len()..])
    } else {
        None
    }
}

fn check_allowed_ext(
    config: Option<&HashMap<String, Value>>,
    ext: &Extension,
    prerelease: bool,
    publisher_display_name: Option<&str>,
) -> Result<(), String> {
    check_allowed(
        config,
        &ext.id,
        publisher_display_name,
        ext.manifest["version"].as_str(),
        prerelease,
        extension_target_platform(ext),
    )
}

/// Code-OSS `createCommandUri('workbench.action.openSettings', { query: '@id:extensions.allowed' })`.
pub(crate) const ALLOWED_SETTINGS_LINK: &str =
    "command:workbench.action.openSettings?%5B%7B%22query%22%3A%22%40id%3Aextensions.allowed%22%7D%5D";

/// Code-OSS `AllowedExtensionsService.isAllowed`: `Ok(())` when allowed, `Err(markdown_reason)` otherwise.
pub(crate) fn check_allowed(
    config: Option<&HashMap<String, Value>>,
    id: &str,
    _publisher_display_name: Option<&str>,
    version: Option<&str>,
    prerelease: bool,
    target_platform: Option<&str>,
) -> Result<(), String> {
    let Some(map) = config else { return Ok(()) };
    let id_lower = id.to_ascii_lowercase();
    let publisher = publisher_of(&id_lower);
    let ext_reason = || format!("it is not in the [allowed list]({ALLOWED_SETTINGS_LINK})");

    if let Some(ext_val) = map.get(&id_lower) {
        if let Some(b) = ext_val.as_bool() {
            return if b { Ok(()) } else { Err(ext_reason()) };
        }
        if ext_val.as_str() == Some("stable") && prerelease {
            return Err(format!(
                "the pre-release versions of this extension are not in the [allowed list]({ALLOWED_SETTINGS_LINK})"
            ));
        }
        if let (Some(ver), Some(arr)) = (version.filter(|v| *v != "*"), ext_val.as_array()) {
            let matched = arr.iter().any(|entry| {
                entry
                    .as_str()
                    .is_some_and(|s| matches_allowed_version(s, ver, target_platform))
            });
            if !matched {
                return Err(format!(
                    "the version {ver} of this extension is not in the [allowed list]({ALLOWED_SETTINGS_LINK})"
                ));
            }
        }
        return Ok(());
    }

    if let Some(pub_val) = map.get(publisher) {
        if let Some(b) = pub_val.as_bool() {
            return if b {
                Ok(())
            } else {
                Err(format!(
                    "the extensions from this publisher are not in the [allowed list]({ALLOWED_SETTINGS_LINK})"
                ))
            };
        }
        if pub_val.as_str() == Some("stable") && prerelease {
            return Err(format!(
                "the pre-release versions from this publisher are not in the [allowed list]({ALLOWED_SETTINGS_LINK})"
            ));
        }
        return Ok(());
    }

    if map.get("*") == Some(&Value::Bool(true)) {
        return Ok(());
    }

    Err(ext_reason())
}

/// Code-OSS `VersionRegex = /^(?<version>\d+\.\d+\.\d+(-.*)?)(@(?<platform>.+))?$/`.
fn matches_allowed_version(entry: &str, version: &str, target_platform: Option<&str>) -> bool {
    let (v_part, p_part) = match entry.rsplit_once('@') {
        Some((v, p)) if !p.is_empty() => (v, Some(p)),
        Some(_) => return false,
        None => (entry, None),
    };
    if !is_version_core(v_part) || v_part != version {
        return false;
    }
    if let Some(tp) = target_platform.filter(|t| !t.eq_ignore_ascii_case("universal"))
        && let Some(p) = p_part
        && tp != p
    {
        return false;
    }
    true
}

/// Matches `^\d+\.\d+\.\d+(-.*)?$`.
fn is_version_core(s: &str) -> bool {
    let core = s.split_once('-').map_or(s, |(c, _)| c);
    let mut parts = core.split('.');
    let digits = |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    digits(parts.next()) && digits(parts.next()) && digits(parts.next()) && parts.next().is_none()
}

/// Matches `semver.valid()` for extension manifest versions.
fn is_valid_semver(s: &str) -> bool {
    let s = s.trim();
    let s = s.strip_prefix('v').unwrap_or(s);
    let (without_build, build) = match s.split_once('+') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    if let Some(b) = build
        && (b.is_empty() || !b.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-'))
    {
        return false;
    }
    let (core, pre) = match without_build.split_once('-') {
        Some((a, b)) => (a, Some(b)),
        None => (without_build, None),
    };
    if let Some(p) = pre
        && (p.is_empty() || !p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-'))
    {
        return false;
    }
    is_version_core(core)
}

fn is_string_array(v: &Value) -> bool {
    v.as_array().is_some_and(|arr| arr.iter().all(Value::is_string))
}

/// Code-OSS `validateExtensionManifest` + `isValidExtensionVersion`: returns error messages.
pub(crate) fn validate_extension(ext: &Extension) -> Vec<String> {
    let m = &ext.manifest;
    if let Some(v) = m.get("publisher")
        && !v.is_string()
    {
        return vec!["property publisher must be of type `string`.".into()];
    }
    if m.get("name").and_then(Value::as_str).is_none() {
        return vec!["property `name` is mandatory and must be of type `string`".into()];
    }
    let Some(version) = m.get("version").and_then(Value::as_str) else {
        return vec!["property `version` is mandatory and must be of type `string`".into()];
    };
    let Some(engines) = m.get("engines").and_then(Value::as_object) else {
        return vec!["property `engines` is mandatory and must be of type `object`".into()];
    };
    let Some(vscode_engine) = engines.get("vscode").and_then(Value::as_str) else {
        return vec!["property `engines.vscode` is mandatory and must be of type `string`".into()];
    };
    if let Some(deps) = m.get("extensionDependencies")
        && !is_string_array(deps)
    {
        return vec!["property `extensionDependencies` can be omitted or must be of type `string[]`".into()];
    }
    if let Some(aff) = m.get("extensionAffinity")
        && !is_string_array(aff)
    {
        return vec!["property `extensionAffinity` can be omitted or must be of type `string[]`".into()];
    }
    if let Some(events) = m.get("activationEvents") {
        if !is_string_array(events) {
            return vec!["property `activationEvents` can be omitted or must be of type `string[]`".into()];
        }
        if m.get("main").is_none() && m.get("browser").is_none() {
            return vec!["property `activationEvents` should be omitted if the extension doesn't have a `main` or `browser` property.".into()];
        }
    }
    if let Some(main) = m.get("main")
        && !main.is_string()
    {
        return vec!["property `main` can be omitted or must be of type `string`".into()];
    }
    if let Some(browser) = m.get("browser")
        && !browser.is_string()
    {
        return vec!["property `browser` can be omitted or must be of type `string`".into()];
    }
    if !is_valid_semver(version) {
        return vec!["Extension version is not semver compatible.".into()];
    }
    // Code-OSS `isValidExtensionVersion`: no engine check for builtin or declarative extensions.
    if !ext.builtin && (m.get("main").is_some() || m.get("browser").is_some()) && !edoctsur_import::engine::is_engine_valid(vscode_engine) {
        return vec![format!(
            "Extension is not compatible with Code {}. Extension requires: {}.",
            edoctsur_extensions::CODE_OSS_VERSION,
            vscode_engine
        )];
    }
    Vec::new()
}

/// Code-OSS `getDismissedNotifications` (`extensions.dismissedNotifications`).
pub(crate) fn dismissed_notifications(cx: &App) -> Vec<String> {
    stored(DISMISSED_NOTIFICATIONS_KEY, cx)
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// Code-OSS `setDismissedNotifications`; writes only when the list changes.
pub(crate) fn set_dismissed_notifications(keys: &[String], cx: &mut App) {
    if dismissed_notifications(cx) != keys {
        store(DISMISSED_NOTIFICATIONS_KEY, json!(keys), cx);
    }
}

/// Installed from a local file, so Open VSX isn't where it came from.
pub(crate) fn is_vsix(id: &str, cx: &App) -> bool {
    stored_ids(VSIX_KEY, cx).contains(id)
}

/// The display names of the publishers installed from Open VSX, by lowercased namespace.
pub(crate) fn publisher_names(cx: &App) -> HashMap<String, String> {
    serde_json::from_value(stored(PUBLISHER_NAMES_KEY, cx)).unwrap_or_default()
}

fn remember_publisher(meta: &Meta, cx: &mut App) {
    if let Some(name) = &meta.publisher_name {
        let mut names = publisher_names(cx);
        names.insert(publisher_of(&meta.id).to_string(), name.clone());
        store(PUBLISHER_NAMES_KEY, serde_json::json!(names), cx);
    }
}

/// The publisher of a lowercased `publisher.name` id.
pub(crate) fn publisher_of(id: &str) -> &str {
    id.split('.').next().unwrap_or(id)
}

/// Code-OSS `getAutoUpdateValue`, with the values of older versions.
fn auto_update_on(value: Option<&Value>) -> bool {
    value.is_none_or(|v| *v != Value::Bool(false) && v != "off" && v != "onlySelectedExtensions")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn update_delay(cx: &App) -> f64 {
    setting(cx, "extensions.autoUpdateDelay")
        .and_then(Value::as_f64)
        .unwrap_or(12.0)
}

/// Younger than the auto update delay. No date, or one in the future (clock skew), isn't delayed.
fn is_delayed(meta: &Meta, hours: f64) -> bool {
    meta.published
        .as_deref()
        .and_then(epoch_seconds)
        .map(|then| now() as i64 - then)
        .is_some_and(|age| age >= 0 && (age as f64) < hours * 3600.0)
}

fn record_updated(id: &str, cx: &mut App) {
    let mut list: Vec<Value> = stored(UPDATED_KEY, cx).as_array().cloned().unwrap_or_default();
    list.retain(|e| e["id"] != id);
    list.push(json!({ "id": id, "at": now() }));
    store(UPDATED_KEY, Value::Array(list), cx);
}

/// `(id, rest)` of a Settings query with an `@ext:<id>` token.
pub(crate) fn split_ext_filter(query: &str) -> Option<(String, String)> {
    let mut id = None;
    let rest: Vec<&str> = query
        .split_whitespace()
        .filter(|word| match word.to_ascii_lowercase().strip_prefix("@ext:") {
            Some(found) => {
                id = Some(found.to_string());
                false
            }
            None => true,
        })
        .collect();
    Some((id?, rest.join(" ")))
}

/// The keys of the settings installed `id` contributes.
pub(crate) fn contributed_settings(id: &str, cx: &App) -> Vec<String> {
    let Some(installed) = cx.try_global::<InstalledGlobal>() else { return Vec::new() };
    let found = installed.0.read(cx).all().iter().find(|e| e.id == id);
    // One block or a list of them.
    let blocks = match found.map(|e| &e.manifest["contributes"]["configuration"]) {
        Some(Value::Array(list)) => list.iter().collect(),
        Some(one) => vec![one],
        None => Vec::new(),
    };
    blocks.into_iter().filter_map(|b| b["properties"].as_object()).flat_map(|p| p.keys().cloned()).collect()
}

/// Seconds since 1970 of an ISO 8601 UTC time (`2026-12-02T03:39:34.679178Z`).
pub(crate) fn epoch_seconds(timestamp: &str) -> Option<i64> {
    let number = |from: usize, to: usize| timestamp.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    // Days from 1970-01-01, counting years from March.
    let year = if month <= 2 { year - 1 } else { year };
    let (era, of_era) = (year.div_euclid(400), year.rem_euclid(400));
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    Some(days * 86_400 + number(11, 13)? * 3600 + number(14, 16)? * 60 + number(17, 19)?)
}

fn has_workspace(cx: &App) -> bool {
    cx.try_global::<ExtHostGlobal>().is_some_and(|g| g.0.read(cx).folder().is_some())
}

/// Ids turned off themselves: globally, or for this workspace, which has the last word.
fn disabled_ids(cx: &App) -> HashSet<String> {
    let mut off = stored_ids(DISABLED_KEY, cx);
    if has_workspace(cx) {
        let on = stored_ids_in(false, ENABLED_KEY, cx);
        off.retain(|id| !on.contains(id));
        off.extend(stored_ids_in(false, DISABLED_KEY, cx));
    }
    off
}

/// `shared` is global storage, else the workspace's.
fn stored_in(shared: bool, key: &str, cx: &App) -> Value {
    cx.try_global::<ExtHostGlobal>()
        .and_then(|g| g.0.read(cx).storage().initialize(shared, key))
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

fn stored(key: &str, cx: &App) -> Value {
    stored_in(true, key, cx)
}

fn store(key: &str, value: Value, cx: &mut App) {
    store_in(true, key, value, cx);
}

fn store_in(shared: bool, key: &str, value: Value, cx: &mut App) {
    if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
        eh.update(cx, |svc, _| {
            svc.storage_mut().set_value(shared, key.to_string(), value);
            svc.flush_storage();
        });
    }
}

/// The ids of a `[{"id": ...}]` list in global storage.
pub(crate) fn stored_ids(key: &str, cx: &App) -> HashSet<String> {
    stored_ids_in(true, key, cx)
}

fn stored_ids_in(shared: bool, key: &str, cx: &App) -> HashSet<String> {
    stored_in(shared, key, cx)
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["id"].as_str())
        .map(str::to_ascii_lowercase)
        .collect()
}

pub(crate) fn set_listed(key: &str, id: &str, listed: bool, cx: &mut App) {
    let mut ids = stored_ids(key, cx);
    if listed {
        ids.insert(id.to_string());
    } else {
        ids.remove(id);
    }
    store_ids(key, &ids, cx);
}

fn store_ids(key: &str, ids: &HashSet<String>, cx: &mut App) {
    store_ids_in(true, key, ids, cx);
}

fn store_ids_in(shared: bool, key: &str, ids: &HashSet<String>, cx: &mut App) {
    let mut ids: Vec<&String> = ids.iter().collect();
    ids.sort();
    let list = ids.into_iter().map(|id| json!({ "id": id })).collect();
    store_in(shared, key, Value::Array(list), cx);
}

// Extension Bisect, as Code-OSS `extensionBisect.ts`, with a restart of the extension host and a
// reapply of the contributions where Code-OSS reloads the window.

/// The extensions in `mid..high` are disabled; the culprit is in `low..high`.
#[derive(Serialize, Deserialize)]
struct Bisect {
    extensions: Vec<String>,
    low: usize,
    high: usize,
    mid: usize,
}

enum Step {
    Continue(Bisect),
    Found(String),
    NotFound,
}

impl Bisect {
    fn disabled(&self) -> &[String] {
        self.extensions.get(self.mid..self.high).unwrap_or_default()
    }

    fn next(self, seeing_bad: bool) -> Step {
        // Still there with everything disabled.
        if seeing_bad && self.mid == 0 && self.high == self.extensions.len() {
            return Step::NotFound;
        }
        if self.low + 1 >= self.high {
            // Code-OSS: still there with only this one disabled means it wasn't the one.
            return match self.extensions.get(self.low) {
                Some(id) if !seeing_bad => Step::Found(id.clone()),
                _ => Step::NotFound,
            };
        }
        let (low, high) = if seeing_bad { (self.low, self.mid) } else { (self.mid, self.high) };
        Step::Continue(Bisect {
            low,
            high,
            mid: (low + high) / 2,
            extensions: self.extensions,
        })
    }
}

pub(crate) fn bisecting(cx: &App) -> bool {
    bisect(cx).is_some()
}

fn bisect(cx: &App) -> Option<Bisect> {
    serde_json::from_value(stored(BISECT_KEY, cx)).ok()
}

fn store_bisect(state: Option<&Bisect>, cx: &mut App) {
    let value = state.and_then(|s| serde_json::to_value(s).ok());
    store(BISECT_KEY, value.unwrap_or(Value::Null), cx);
}

fn bisect_action(label: &str, seeing_bad: bool) -> NotificationAction {
    NotificationAction {
        id: "extension.bisect.next",
        label: label.to_string(),
        run: Rc::new(move |wb, window, cx| wb.next_bisect(Some(seeing_bad), window, cx)),
    }
}

impl Workbench {
    /// The view's Enable and Disable. Disabling what others depend on asks first; a Cancel changes
    /// nothing.
    pub fn set_extension_enabled(&mut self, id: &str, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.change_enablement(id, enabled, false, window, cx);
    }

    /// `set_extension_enabled`, for this workspace only when `workspace`.
    pub(crate) fn change_enablement(&mut self, id: &str, enabled: bool, workspace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = cx.try_global::<InstalledGlobal>().map(|g| g.0.clone()) else {
            return;
        };
        if enabled {
            installed.update(cx, |s, cx| if workspace { s.set_workspace_enabled(id, true, cx) } else { s.set_enabled(id, true, cx) });
            return;
        }
        let id = id.to_string();
        let (ids, questions) = installed.read(cx).disable_prompts(&id, cx);
        cx.spawn_in(window, async move |this, cx| {
            for question in questions {
                let Ok(answer) = this.update_in(cx, |wb, window, cx| {
                    let buttons = vec!["Disable All".into(), "Cancel".into()];
                    show_dialog(wb, Severity::Warning, question, None, buttons, window, cx)
                }) else {
                    return;
                };
                if answer.await != Some(0) {
                    return;
                }
            }
            let _ = this.update(cx, |_, cx| {
                installed.update(cx, |s, cx| {
                    if !workspace {
                        return s.store_enablement(ids, false, cx);
                    }
                    // The dependents the questions named go too.
                    for id in ids {
                        s.set_workspace_enabled(&id, false, cx);
                    }
                })
            });
        })
        .detach();
    }

    pub(crate) fn start_bisect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = cx.try_global::<InstalledGlobal>().map(|g| g.0.clone()) else {
            return;
        };
        if bisect(cx).is_some() {
            return;
        }
        let extensions: Vec<String> =
            installed.read(cx).enabled_user(cx).iter().map(|e| e.id.clone()).collect();
        let rounds = (2.0 + (extensions.len() as f64).log2()).max(0.0) as u32;
        let detail = format!(
            "Extension Bisect will use binary search to find an extension that causes a problem. During the process the window reloads repeatedly (~{rounds} times). Each time you must confirm if you are still seeing problems."
        );
        let buttons = vec!["&&Start Extension Bisect".into(), "Cancel".into()];
        let title = "Extension Bisect".into();
        let answer = show_dialog(self, Severity::Info, title, Some(detail), buttons, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Some(0) {
                return;
            }
            let _ = this.update_in(cx, |wb, window, cx| {
                let high = extensions.len();
                store_bisect(Some(&Bisect { extensions, low: 0, high, mid: 0 }), cx);
                wb.reload_extensions(window, cx);
            });
        })
        .detach();
    }

    /// What Code-OSS's window reload does: apply the new set, restart the host, ask again.
    fn reload_extensions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        apply_change(cx);
        if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone())
            && eh.read(cx).is_started()
        {
            eh.update(cx, ExtHostService::restart);
            crate::exthost::decorations::clear_editors(self, cx);
        }
        self.show_bisect_prompt(window, cx);
    }

    /// The notification while bisect is active.
    pub(crate) fn show_bisect_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.bisect_prompt.take() {
            self.close_notification(id, cx);
        }
        let Some(state) = bisect(cx) else {
            return;
        };
        let message = match state.disabled().len() {
            1 => "Extension Bisect is active and has disabled 1 extension. Check if you can still reproduce the problem and proceed by selecting from these options.".to_string(),
            n => format!("Extension Bisect is active and has disabled {n} extensions. Check if you can still reproduce the problem and proceed by selecting from these options."),
        };
        let stop = NotificationAction {
            id: "extension.bisect.stop",
            label: "Stop Bisect".to_string(),
            run: Rc::new(|wb, window, cx| wb.stop_bisect(window, cx)),
        };
        let actions = vec![
            bisect_action("I can't reproduce", false),
            bisect_action("I can reproduce", true),
            stop,
        ];
        let id = self.notify(Severity::Info, message, actions, window, cx);
        if let Some(prompt) = self.notifications.items.iter_mut().find(|n| n.id == id) {
            prompt.explicit_sticky = true;
        }
        self.bisect_prompt = Some(id);
    }

    /// One answer; `None` asks first.
    pub(crate) fn next_bisect(&mut self, seeing_bad: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = bisect(cx) else {
            return;
        };
        let title = "Extension Bisect".to_string();
        let Some(seeing_bad) = seeing_bad else {
            let detail = format!(
                "Extension Bisect is active and has disabled {} extensions. Check if you can still reproduce the problem and proceed by selecting from these options.",
                state.disabled().len()
            );
            let buttons = ["I ca&&n't reproduce", "I can &&reproduce", "&&Stop Bisect", "&&Cancel Bisect"];
            let buttons = buttons.map(str::to_string).to_vec();
            let answer = show_dialog(self, Severity::Info, title, Some(detail), buttons, window, cx);
            cx.spawn_in(window, async move |this, cx| {
                let answer = answer.await;
                let _ = this.update_in(cx, |wb, window, cx| match answer {
                    Some(0) => wb.next_bisect(Some(false), window, cx),
                    Some(1) => wb.next_bisect(Some(true), window, cx),
                    Some(2) => wb.stop_bisect(window, cx),
                    _ => {}
                });
            })
            .detach();
            return;
        };
        let (detail, found) = match state.next(seeing_bad) {
            Step::Continue(next) => {
                store_bisect(Some(&next), cx);
                self.reload_extensions(window, cx);
                return;
            }
            Step::Found(id) => (
                format!("Extension Bisect is done and has identified {id} as the extension causing the problem."),
                Some(id),
            ),
            Step::NotFound => (
                "Extension Bisect is done but no extension has been identified. This might be a problem with edoctsur.".to_string(),
                None,
            ),
        };
        store_bisect(None, cx);
        if let Some(id) = self.bisect_prompt.take() {
            self.close_notification(id, cx);
        }
        // "Continue" stands for both of Code-OSS's buttons; there is no issue reporter here.
        let buttons = vec![if found.is_some() { "Continue" } else { "OK" }.to_string()];
        let answer = show_dialog(self, Severity::Info, title, Some(detail), buttons, window, cx);
        if found.is_some() {
            self.add_dialog_checkbox("Keep this extension disabled", true);
        }
        cx.spawn_in(window, async move |this, cx| {
            answer.await;
            let _ = this.update_in(cx, |wb, window, cx| {
                if let Some(id) = found
                    && wb.dialog_checked
                    && let Some(installed) = cx.try_global::<InstalledGlobal>().map(|g| g.0.clone())
                {
                    installed.update(cx, |s, cx| s.set_enabled(&id, false, cx));
                }
                wb.reload_extensions(window, cx);
            });
        })
        .detach();
    }

    pub(crate) fn stop_bisect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if bisect(cx).is_some() {
            store_bisect(None, cx);
            self.reload_extensions(window, cx);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::colors::{ThemeGlobal, color};
    use crate::exthost::{OutputChannels, OutputChannelsGlobal, code_extensions};
    use crate::scale::UiScale;
    use edoctsur_exthost::host::{FakeHost, FakeHostCmd, HostEvent, HostHandle, Reply};
    use futures::FutureExt;
    use gpui::{TestAppContext, VisualTestContext};
    use serde_json::json;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::io::Write;
    use std::rc::Rc;
    use std::sync::Mutex;

    pub(crate) type Pages = Arc<Mutex<HashMap<String, Vec<u8>>>>;

    #[derive(Default)]
    pub(crate) struct Host {
        fakes: Vec<FakeHost>,
        init: Vec<Value>,
    }

    pub(crate) struct Fixture<'a> {
        pub(crate) dir: tempfile::TempDir,
        pub(crate) eh: Entity<ExtHostService>,
        pub(crate) installed: Entity<InstalledExtensions>,
        pub(crate) wb: Entity<Workbench>,
        pub(crate) host: Rc<RefCell<Host>>,
        pub(crate) pages: Pages,
        pub(crate) asked: Arc<Mutex<Vec<String>>>,
        pub(crate) posted: Arc<Mutex<Vec<(String, Value)>>>,
        pub(crate) cx: &'a mut VisualTestContext,
    }

    pub(crate) fn put(user_dir: &Path, name: &str, version: &str, extra: Value) {
        let dir = user_dir.join(format!("acme.{name}-{version}"));
        std::fs::create_dir_all(dir.join("out")).unwrap();
        std::fs::write(dir.join("out/ext.js"), "").unwrap();
        std::fs::write(dir.join("package.json"), manifest(name, version, extra)).unwrap();
    }

    pub(crate) fn manifest(name: &str, version: &str, extra: Value) -> String {
        let mut json = json!({"publisher": "acme", "name": name, "version": version, "engines": {"vscode": "^1.90.0"}});
        for (key, value) in extra.as_object().into_iter().flatten() {
            json[key] = value.clone();
        }
        json.to_string()
    }

    pub(crate) fn code() -> Value {
        json!({"main": "./out/ext.js", "activationEvents": ["*"]})
    }

    pub(crate) fn vsix(files: &[(&str, &str)]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(&mut buf);
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        buf.into_inner()
    }

    /// Contributes a theme, an icon theme and a language with its grammar.
    fn look_vsix() -> Vec<u8> {
        let contributes = json!({"contributes": {
            "themes": [{"label": "Acme Night", "uiTheme": "vs-dark", "path": "./theme.json"}],
            "iconThemes": [{"id": "acme-icons", "label": "Acme Icons", "path": "./icons.json"}],
            "languages": [{"id": "acmelang", "extensions": [".acme"]}],
            "grammars": [{"language": "acmelang", "scopeName": "source.acme", "path": "./grammar.json"}],
        }});
        vsix(&[
            ("extension/package.json", &manifest("look", "1.0.0", contributes)),
            ("extension/theme.json", r##"{"colors":{"editor.background":"#123456"}}"##),
            ("extension/icons.json", r#"{"iconDefinitions":{}}"#),
            ("extension/grammar.json", r#"{"scopeName":"source.acme","patterns":[{"match":"a","name":"keyword.acme"}]}"#),
        ])
    }

    /// `prepare` fills the extensions and data folders before anything is scanned.
    pub(crate) fn setup<'a>(cx: &'a mut TestAppContext, prepare: impl FnOnce(&Path, &Path)) -> Fixture<'a> {
        let dir = tempfile::tempdir().unwrap();
        let (user_dir, data_dir) = (dir.path().join("extensions"), dir.path().join("data"));
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(data_dir.join("globalStorage")).unwrap();
        prepare(&user_dir, &data_dir);
        let host = Rc::new(RefCell::new(Host::default()));
        let starts = host.clone();
        let eh = cx.new(|_| {
            ExtHostService::with_starter(move |cfg| {
                let (handle, rx, fake) = HostHandle::fake();
                starts.borrow_mut().fakes.push(fake);
                starts.borrow_mut().init.push(cfg.init_data);
                Ok((handle, rx))
            })
            .with_data_dir(data_dir)
        });
        let pages: Pages = Default::default();
        let asked: Arc<Mutex<Vec<String>>> = Default::default();
        let posted: Arc<Mutex<Vec<(String, Value)>>> = Default::default();
        let (served, log) = (pages.clone(), asked.clone());
        let fetch: Fetch = Arc::new(move |url: &str| {
            log.lock().unwrap().push(url.to_string());
            served.lock().unwrap().get(url).cloned().ok_or_else(|| "HTTP 404".to_string())
        });
        let (served_lim, log_lim) = (pages.clone(), asked.clone());
        let fetch_limited: FetchLimited = Arc::new(move |url: &str, max_bytes: u64| {
            log_lim.lock().unwrap().push(url.to_string());
            let bytes = served_lim.lock().unwrap().get(url).cloned().ok_or_else(|| "HTTP 404".to_string())?;
            if bytes.len() as u64 > max_bytes {
                return Err(format!("Response exceeds limit of {max_bytes} bytes."));
            }
            Ok(bytes)
        });
        let (served_post, post_log) = (pages.clone(), posted.clone());
        let post: Post = Arc::new(move |url: &str, body: &[u8]| {
            let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            post_log.lock().unwrap().push((url.to_string(), parsed.clone()));
            let key = format!("POST {url} {parsed}");
            served_post.lock().unwrap().get(&key).cloned().ok_or_else(|| "HTTP 404".to_string())
        });
        let builtin = crate::resources::resources_dir().join("extensions");
        let installed = cx.update(|cx| {
            cx.set_global(ThemeGlobal(crate::app::load_theme(&[], "")));
            cx.set_global(UiScale(1.0));
            cx.set_global(UserSettingsJson(Default::default()));
            cx.set_global(crate::keymap::Keymap::default());
            let channels = cx.new(|_| OutputChannels::new());
            cx.set_global(OutputChannelsGlobal(channels));
            cx.set_global(ExtHostGlobal(eh.clone()));
            let installed = cx.new(|cx| {
                let mut s = InstalledExtensions::new(builtin, Some(user_dir), fetch, cx);
                s.set_fetch_limited(fetch_limited);
                s.set_post(post);
                s
            });
            cx.set_global(InstalledGlobal(installed.clone()));
            installed
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        let handle = vcx.update(|window, _| window.window_handle());
        eh.update(vcx, |s, _| s.attach_workbench(handle, wb.downgrade(), None));
        vcx.run_until_parked();
        Fixture { dir, eh, installed, wb, host, pages, asked, posted, cx: vcx }
    }

    impl Fixture<'_> {
        pub(crate) fn user_dir(&self) -> PathBuf {
            self.dir.path().join("extensions")
        }

        pub(crate) fn set_enabled(&mut self, id: &str, enabled: bool) {
            self.installed.update(self.cx, |s, cx| s.set_enabled(id, enabled, cx));
            self.cx.run_until_parked();
        }

        fn enabled(&mut self) -> Vec<String> {
            self.cx.update(|_, cx| {
                let mut ids: Vec<String> = cx.try_global::<ExtensionsGlobal>().map_or_else(Vec::new, |g| {
                    g.0.iter().filter(|e| !e.builtin).map(|e| e.id.clone()).collect()
                });
                ids.sort();
                ids
            })
        }

        fn settings(&mut self, value: Value) {
            self.cx.update(|_, cx| {
                cx.set_global(UserSettingsJson(value.as_object().cloned().unwrap()));
                apply_change(cx);
            });
            self.cx.run_until_parked();
        }

        fn background(&mut self) -> gpui::Hsla {
            self.cx.update(|_, cx| color(cx, "editor.background"))
        }

        pub(crate) fn ready(&mut self) {
            self.host.borrow().fakes.last().expect("host started").send_event(HostEvent::Ready);
            self.cx.run_until_parked();
        }

        /// The host reports that it activated `id`.
        pub(crate) fn activated(&mut self, id: &str, load: u64, call: u64) {
            let reason = json!({"startup": true, "activationEvent": "*", "extensionId": {"value": id}});
            let args = vec![json!({"value": id}), json!(load), json!(call), json!(0), reason];
            self.host.borrow().fakes.last().expect("host started").send_event(HostEvent::Request(edoctsur_exthost::host::Request {
                req: 1,
                actor: "MainThreadExtensionService",
                method: "$onDidActivateExtension".into(),
                args,
                buffers: vec![],
            }));
            self.cx.run_until_parked();
        }

        pub(crate) fn exit(&mut self) {
            let exited = HostEvent::Exited { code: Some(0), stderr_tail: String::new() };
            self.host.borrow().fakes.last().expect("host started").send_event(exited);
            self.cx.run_until_parked();
        }

        /// The calls made since the last time, answered.
        pub(crate) fn calls(&mut self) -> Vec<(String, Vec<Value>)> {
            self.cx.run_until_parked();
            let mut out = Vec::new();
            if let Some(host) = self.host.borrow_mut().fakes.last_mut() {
                while let Some(cmd) = host.try_recv() {
                    if let FakeHostCmd::Call { method, args, reply, .. } = cmd {
                        reply.send(Ok(Reply::Empty));
                        out.push((method, args));
                    }
                }
            }
            out
        }

        fn deltas(&mut self) -> Vec<Value> {
            let calls = self.calls();
            calls.into_iter().filter(|(m, _)| m == "$deltaExtensions").map(|(_, mut a)| a.remove(0)).collect()
        }

        fn uninstall(&mut self, id: &str) -> Result<(), String> {
            let result = self.installed.update(self.cx, |s, cx| s.uninstall(id, cx));
            self.cx.run_until_parked();
            result
        }

        pub(crate) fn check_for_updates(&mut self) {
            self.installed.update(self.cx, |s, cx| s.check_for_updates(cx)).detach();
            self.cx.run_until_parked();
        }

        /// An Open VSX release of `acme.<name>`, published at `timestamp`.
        pub(crate) fn serve(&self, name: &str, version: &str, timestamp: &str, extra: Value) {
            let api = "https://open-vsx.org/api/acme";
            let meta = json!({"version": version, "preRelease": false, "timestamp": timestamp, "files": {
                "download": format!("{api}/{name}/{version}.vsix"),
                "manifest": format!("{api}/{name}/{version}.json"),
            }});
            let package = manifest(name, version, extra);
            let mut pages = self.pages.lock().unwrap();
            pages.insert(format!("{api}/{name}"), meta.to_string().into_bytes());
            pages.insert(format!("{api}/{name}/{version}.json"), package.clone().into_bytes());
            pages.insert(format!("{api}/{name}/{version}.vsix"), vsix(&[("extension/package.json", &package)]));
        }
    }

    fn ids(value: &Value) -> Vec<&str> {
        value.as_array().into_iter().flatten().filter_map(|v| v["value"].as_str().or_else(|| v["identifier"]["value"].as_str())).collect()
    }

    #[gpui::test]
    fn install_adds_theme_live(cx: &mut TestAppContext) {
        let mut f = setup(cx, |_, _| {});
        let file = f.dir.path().join("look.vsix");
        std::fs::write(&file, look_vsix()).unwrap();
        let dark = f.background();
        let task = f.installed.update(f.cx, |s, cx| s.install_vsix(file, cx));
        f.cx.run_until_parked();
        assert_eq!(task.now_or_never(), Some(Ok(())));
        let listed = f.cx.update(|_, cx| {
            crate::settings_editor::sorted_color_themes(cx).iter().any(|(_, label)| label == "Acme Night")
        });
        assert!(listed, "the theme picker lists it without a restart");
        f.settings(json!({"workbench.colorTheme": "Acme Night"}));
        assert_ne!(f.background(), dark);
    }

    #[gpui::test]
    fn disable_active_theme_falls_back(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, data_dir| {
            let tmp = data_dir.join("look.vsix");
            std::fs::write(&tmp, look_vsix()).unwrap();
            edoctsur_import::install::install_vsix(&tmp, user_dir).unwrap();
        });
        let dark = f.background();
        f.settings(json!({"workbench.colorTheme": "Acme Night", "workbench.iconTheme": "acme-icons"}));
        let night = f.background();
        assert_ne!(night, dark);
        let path = f.dir.path().join("main.acme");
        std::fs::write(&path, "a\n").unwrap();
        let view = f.wb.update_in(f.cx, |wb, window, cx| {
            wb.open_path(path, true, window, cx);
            wb.area.active_view().unwrap().clone()
        });
        let language = |f: &mut Fixture| view.read_with(f.cx, |v, _| v.language_id().to_string());
        assert_eq!(language(&mut f), "acmelang");
        // The fixture's icon theme draws nothing; Seti draws an icon.
        let icon = |f: &mut Fixture| {
            f.cx.update(|_, cx| cx.global::<crate::file_icons::FileIcons>().for_file("a.rs").is_some())
        };
        assert!(!icon(&mut f));

        f.set_enabled("acme.look", false);
        assert!(icon(&mut f), "Code-OSS falls back to the Seti icon theme");
        assert_eq!(f.background(), dark);
        assert_eq!(language(&mut f), "plaintext");
        let settings = f.cx.update(|_, cx| cx.global::<UserSettingsJson>().0.clone());
        assert_eq!(settings["workbench.colorTheme"], "Acme Night", "the setting is not rewritten");

        f.set_enabled("acme.look", true);
        assert_eq!(f.background(), night);
        assert_eq!(language(&mut f), "acmelang");
    }

    #[gpui::test]
    fn disable_running_code_extension_needs_restart(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, _| {
            put(user_dir, "a", "1.0.0", code());
            put(user_dir, "b", "1.0.0", code());
        });
        f.eh.update(f.cx, |s, cx| s.fire("*", cx));
        f.ready();
        f.calls();
        f.eh.update(f.cx, |s, _| s.mark_activated("acme.A"));

        f.set_enabled("acme.a", false);
        assert!(f.installed.read_with(f.cx, |s, cx| s.needs_restart("acme.a", cx)));
        assert!(f.deltas().is_empty(), "an activated extension stays in the host");

        f.set_enabled("acme.b", false);
        assert!(!f.installed.read_with(f.cx, |s, cx| s.needs_restart("acme.b", cx)));
        let deltas = f.deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(ids(&deltas[0]["toRemove"]), ["acme.b"]);
        assert_eq!(deltas[0]["versionId"], 2);

        f.set_enabled("acme.b", true);
        let calls = f.calls();
        let delta = &calls.iter().find(|(m, _)| m == "$deltaExtensions").expect("delta").1[0];
        assert_eq!(ids(&delta["toAdd"]), ["acme.b"]);
        assert_eq!(delta["versionId"], 3);
        assert!(calls.iter().any(|(m, a)| m == "$activateByEvent" && a[0] == "*"));

        f.eh.update(f.cx, |s, cx| s.restart(cx));
        assert!(!f.installed.read_with(f.cx, |s, cx| s.needs_restart("acme.a", cx)));
        let init = f.host.borrow().init.last().unwrap().clone();
        assert_eq!(ids(&init["extensions"]["myExtensions"]), ["acme.b"]);
    }

    #[gpui::test]
    fn a_change_while_the_host_starts_is_sent_once_it_is_ready(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, _| put(user_dir, "a", "1.0.0", code()));
        f.eh.update(f.cx, |s, cx| {
            s.fire("*", cx);
            s.fire("onLanguage:x", cx);
        });
        f.set_enabled("acme.a", false);
        f.ready();
        let calls = f.calls();
        let at = |method: &str| calls.iter().position(|(m, _)| m == method);
        let delta = at("$deltaExtensions").expect("delta");
        assert_eq!(ids(&calls[delta].1[0]["toRemove"]), ["acme.a"]);
        assert!(delta < at("$activateByEvent").expect("replay"), "removed before the events are replayed");
    }

    #[gpui::test]
    fn disabled_extension_not_scanned_into_host(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, data_dir| {
            put(user_dir, "a", "1.0.0", code());
            put(user_dir, "b", "1.0.0", code());
            put(user_dir, "c", "1.0.0", json!({"main": "./out/ext.js", "extensionDependencies": ["acme.a"]}));
            std::fs::write(
                data_dir.join("globalStorage/state.json"),
                r#"{"extensionsIdentifiers/disabled":[{"id":"acme.a"}]}"#,
            )
            .unwrap();
        });
        assert_eq!(f.enabled(), ["acme.b"], "what depends on a disabled one is off too");
        f.eh.update(f.cx, |s, cx| s.fire("*", cx));
        let init = f.host.borrow().init.last().unwrap().clone();
        assert_eq!(ids(&init["extensions"]["myExtensions"]), ["acme.b"]);
        let running = f.cx.update(|_, cx| code_extensions(cx));
        assert!(running.iter().all(|e| e.id != "acme.a"));
        f.set_enabled("acme.c", true);
        assert_eq!(f.enabled(), ["acme.a", "acme.b", "acme.c"], "enabling enables the dependencies");
    }

    #[gpui::test]
    fn uninstall_marks_obsolete_and_hides(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, _| put(user_dir, "a", "1.0.0", json!({})));
        f.set_enabled("acme.a", false);
        assert_eq!(f.uninstall("acme.a"), Ok(()));
        let listed: Value = serde_json::from_slice(&std::fs::read(f.user_dir().join(".obsolete")).unwrap()).unwrap();
        assert_eq!(listed, json!({"acme.a-1.0.0": true}));
        assert!(f.installed.read_with(f.cx, |s, _| s.all().iter().all(|e| e.id != "acme.a")));
        assert!(f.enabled().is_empty());
        // Uninstalling forgets the enablement, so a reinstall starts enabled.
        put(&f.user_dir(), "a", "2.0.0", json!({}));
        f.cx.update(|_, cx| apply_change(cx));
        assert_eq!(f.enabled(), ["acme.a"]);
    }

    #[gpui::test]
    fn uninstall_respects_dependents_and_takes_pack_members(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, _| {
            put(user_dir, "base", "1.0.0", json!({"displayName": "Base"}));
            put(user_dir, "user", "1.0.0", json!({"displayName": "User", "extensionDependencies": ["acme.base"]}));
            put(user_dir, "pack", "1.0.0", json!({"extensionPack": ["acme.member"]}));
            put(user_dir, "member", "1.0.0", json!({}));
        });
        assert_eq!(
            f.uninstall("acme.base"),
            Err("Cannot uninstall 'Base' extension. 'User' extension depends on this.".into())
        );
        assert_eq!(
            f.installed.read_with(f.cx, |s, _| s.uninstall_prompt("acme.base")).unwrap(),
            "Cannot uninstall 'Base' extension alone. 'User' extension depends on this. Do you want to uninstall all these extensions?"
        );
        assert_eq!(f.uninstall("acme.pack"), Ok(()));
        assert_eq!(f.enabled(), ["acme.base", "acme.user"]);
        f.installed.update(f.cx, |s, cx| s.uninstall_with_dependents("acme.base", cx)).unwrap();
        assert!(f.enabled().is_empty());
    }

    #[gpui::test]
    fn disabled_dependents_count_for_uninstall(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, _| {
            put(user_dir, "base", "1.0.0", json!({}));
            put(user_dir, "user", "1.0.0", json!({"extensionDependencies": ["acme.base"]}));
        });
        f.set_enabled("acme.user", false);
        assert_eq!(
            f.uninstall("acme.base"),
            Err("Cannot uninstall 'base' extension. 'user' extension depends on this.".into())
        );
        assert_eq!(
            f.installed.read_with(f.cx, |s, _| s.uninstall_prompt("acme.base")).unwrap(),
            "Cannot uninstall 'base' extension alone. 'user' extension depends on this. Do you want to uninstall all these extensions?"
        );
        f.installed.update(f.cx, |s, cx| s.uninstall_with_dependents("acme.base", cx)).unwrap();
        assert!(f.installed.read_with(f.cx, |s, _| s.all().iter().all(|e| e.builtin)));
    }

    #[gpui::test]
    fn disabling_with_dependents_asks_first(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, _| {
            put(user_dir, "base", "1.0.0", json!({"displayName": "Base"}));
            put(user_dir, "mid", "1.0.0", json!({"displayName": "Mid", "extensionDependencies": ["acme.base"]}));
            put(user_dir, "top", "1.0.0", json!({"displayName": "Top", "extensionDependencies": ["acme.mid"]}));
        });
        let toggle = |f: &mut Fixture, on: bool| {
            f.wb.update_in(f.cx, |wb, window, cx| wb.set_extension_enabled("acme.base", on, window, cx));
            f.cx.run_until_parked();
        };
        let dialog = |f: &mut Fixture| {
            f.wb.read_with(f.cx, |wb, _| wb.dialog.as_ref().map(|d| (d.message.clone(), d.buttons.clone())))
        };
        let answer = |f: &mut Fixture, button: usize| {
            f.wb.update_in(f.cx, |wb, window, cx| wb.close_dialog(Some(button), window, cx));
            f.cx.run_until_parked();
        };
        let question = |of: &str, by: &str| {
            let message = format!("Cannot disable '{of}' extension alone. '{by}' extension depends on this. Do you want to disable all these extensions?");
            Some((message, vec!["Disable All".to_string(), "Cancel".to_string()]))
        };
        let all = ["acme.base", "acme.mid", "acme.top"];

        toggle(&mut f, false);
        assert_eq!(dialog(&mut f), question("Base", "Mid"));
        answer(&mut f, 0);
        assert_eq!(dialog(&mut f), question("Mid", "Top"));
        answer(&mut f, 1);
        assert_eq!(f.enabled(), all, "cancelling a later question changes nothing");

        toggle(&mut f, false);
        answer(&mut f, 0);
        answer(&mut f, 0);
        assert_eq!(dialog(&mut f), None);
        assert!(f.enabled().is_empty());

        toggle(&mut f, true);
        assert_eq!(f.enabled(), ["acme.base"], "the dependents were disabled themselves");
        toggle(&mut f, false);
        assert_eq!(dialog(&mut f), None, "nothing enabled depends on it");
        assert!(f.enabled().is_empty());
    }

    impl Fixture<'_> {
        fn update(&mut self, id: &str) -> Result<(), String> {
            let task = self.installed.update(self.cx, |s, cx| s.update_extension(id, cx));
            self.cx.run_until_parked();
            task.now_or_never().expect("done")
        }

        fn has(&self, folder: &str) -> bool {
            self.user_dir().join(folder).join("package.json").is_file()
        }
    }

    const OLD: &str = "2026-01-01T00:00:00Z";

    #[gpui::test]
    fn the_auto_update_toggle_decides_what_updates_by_itself(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, _| {
            put(user_dir, "a", "1.0.0", json!({}));
            put(user_dir, "b", "1.0.0", json!({}));
        });
        let toggle = |f: &mut Fixture, id: &str, on: bool| f.installed.update(f.cx, |s, cx| s.set_auto_update(id, on, cx));
        toggle(&mut f, "acme.a", false);
        f.serve("a", "2.0.0", OLD, json!({}));
        f.serve("b", "2.0.0", OLD, json!({}));
        f.check_for_updates();
        assert!(!f.has("acme.a-2.0.0") && f.has("acme.b-2.0.0"), "on: all but the unchecked");

        f.settings(json!({"extensions.autoUpdate": "off"}));
        toggle(&mut f, "acme.a", true);
        f.serve("a", "3.0.0", OLD, json!({}));
        f.serve("b", "3.0.0", OLD, json!({}));
        f.check_for_updates();
        assert!(f.has("acme.a-3.0.0") && !f.has("acme.b-3.0.0"), "off: only the checked");

        f.installed.update(f.cx, |s, cx| {
            s.reset_auto_update(false, cx);
            s.set_publisher_auto_update("acme", true, cx);
        });
        toggle(&mut f, "acme.b", false);
        f.serve("a", "4.0.0", OLD, json!({}));
        f.serve("b", "4.0.0", OLD, json!({}));
        f.check_for_updates();
        assert!(f.has("acme.a-4.0.0"), "off: the publisher's, though all were pinned by turning it off");
        assert!(!f.has("acme.b-4.0.0"), "but the one left out");
    }

    #[gpui::test]
    fn workspace_enablement_holds_from_the_launch(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (user_dir, data_dir, folder) = (dir.path().join("extensions"), dir.path().join("data"), dir.path().join("project"));
        let storage = data_dir.join("workspaceStorage").join(crate::exthost::workspace_id(&folder));
        std::fs::create_dir_all(&storage).unwrap();
        std::fs::create_dir_all(&user_dir).unwrap();
        put(&user_dir, "a", "1.0.0", json!({}));
        std::fs::write(storage.join("state.json"), r#"{"extensionsIdentifiers/disabled":[{"id":"acme.a"}]}"#).unwrap();
        cx.update(|cx| {
            let eh = cx.new(|_| ExtHostService::new().with_data_dir(data_dir));
            cx.set_global(ExtHostGlobal(eh));
            cx.set_global(UserSettingsJson(Default::default()));
            let fetch: Fetch = Arc::new(|_: &str| Err("offline".to_string()));
            init(dir.path().join("builtin"), Some(user_dir), fetch, Some(folder), cx);
            assert!(cx.global::<ExtensionsGlobal>().0.is_empty(), "disabled in this workspace");
        });
    }

    #[gpui::test]
    fn updating_by_hand_with_auto_update_off_pins(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, _| put(user_dir, "a", "1.0.0", json!({})));
        assert_eq!(f.update("acme.a"), Err("Extension 'acme.a' has no update.".into()));
        f.settings(json!({"extensions.autoUpdate": "off"}));
        f.serve("a", "2.0.0", OLD, json!({}));
        f.check_for_updates();
        assert_eq!(f.update("acme.a"), Ok(()));
        assert!(f.has("acme.a-2.0.0"));
        assert!(f.installed.read_with(f.cx, |s, _| s.outdated().is_empty()));

        f.settings(json!({}));
        f.serve("a", "3.0.0", OLD, json!({}));
        f.check_for_updates();
        assert!(!f.has("acme.a-3.0.0"), "Code-OSS pins what was updated while auto update was off");
        assert_eq!(f.update("acme.a"), Ok(()), "and can still be updated by hand");
        assert!(f.has("acme.a-3.0.0"));
    }

    #[gpui::test]
    fn off_through_a_dependency_still_auto_updates(cx: &mut TestAppContext) {
        let deps = json!({"extensionDependencies": ["acme.base"]});
        let mut f = setup(cx, |user_dir, _| {
            put(user_dir, "base", "1.0.0", json!({}));
            put(user_dir, "user", "1.0.0", json!({"extensionDependencies": ["acme.base"]}));
        });
        f.set_enabled("acme.base", false);
        assert!(f.enabled().is_empty());
        f.serve("user", "2.0.0", OLD, deps.clone());
        f.check_for_updates();
        assert!(f.has("acme.user-2.0.0"), "Code-OSS leaves out only those disabled themselves");

        // Still within the delay, so only the button installs it; that doesn't pin.
        let fresh = iso(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() - 3600);
        f.serve("user", "3.0.0", &fresh, deps.clone());
        f.check_for_updates();
        assert_eq!(f.update("acme.user"), Ok(()));
        f.serve("user", "4.0.0", OLD, deps);
        f.check_for_updates();
        assert!(f.has("acme.user-4.0.0"));
    }

    #[gpui::test]
    fn updating_a_vsix_install_unpins_it(cx: &mut TestAppContext) {
        let mut f = setup(cx, |_, _| {});
        let file = f.dir.path().join("a.vsix");
        std::fs::write(&file, vsix(&[("extension/package.json", &manifest("a", "1.0.0", json!({})))])).unwrap();
        f.installed.update(f.cx, |s, cx| s.install_vsix(file, cx)).detach();
        f.cx.run_until_parked();
        f.serve("a", "2.0.0", OLD, json!({}));
        f.check_for_updates();
        assert_eq!(f.update("acme.a"), Ok(()));
        assert!(f.has("acme.a-2.0.0"));

        f.serve("a", "3.0.0", OLD, json!({}));
        f.check_for_updates();
        assert!(f.has("acme.a-3.0.0"), "auto update takes over");
    }

    #[gpui::test]
    fn updates_keep_the_pre_release_channel(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, _| put(user_dir, "a", "1.0.0", json!({})));
        let publish = |f: &Fixture, version: &str, pre_release: bool| {
            f.serve("a", version, OLD, json!({}));
            let mut pages = f.pages.lock().unwrap();
            let top = "https://open-vsx.org/api/acme/a";
            let mut meta: Value = serde_json::from_slice(&pages[top]).unwrap();
            meta["preRelease"] = json!(pre_release);
            let meta = meta.to_string().into_bytes();
            pages.insert(format!("{top}/{version}"), meta.clone());
            pages.insert(top.to_string(), meta);
        };
        publish(&f, "1.0.0", true);
        publish(&f, "2.0.0", false);
        f.check_for_updates();
        assert!(f.has("acme.a-2.0.0"), "a newer release is taken");
        publish(&f, "3.0.0", true);
        f.check_for_updates();
        assert!(f.has("acme.a-3.0.0"), "still on pre-releases");
    }

    #[gpui::test]
    fn install_by_id_installs_dependencies_live(cx: &mut TestAppContext) {
        let mut f = setup(cx, |_, _| {});
        f.serve("root", "1.0.0", "2026-01-01T00:00:00Z", json!({"extensionDependencies": ["acme.dep"]}));
        f.serve("dep", "1.0.0", "2026-01-01T00:00:00Z", json!({}));
        let task = f.installed.update(f.cx, |s, cx| s.install_id("acme.root", false, cx));
        f.cx.run_until_parked();
        let plan = task.now_or_never().expect("done").unwrap();
        assert_eq!(plan.install, ["acme.dep", "acme.root"]);
        assert_eq!(f.enabled(), ["acme.dep", "acme.root"]);
    }

    /// `seconds` since 1970 as Open VSX writes a time.
    fn iso(seconds: u64) -> String {
        let (mut days, time) = (seconds / 86_400, seconds % 86_400);
        let mut year = 1970;
        let leap = |y: u64| (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400);
        while days >= 365 + u64::from(leap(year)) {
            days -= 365 + u64::from(leap(year));
            year += 1;
        }
        let mut month = 1;
        for length in [31, 28 + u64::from(leap(year)), 31, 30, 31, 30, 31, 31, 30, 31, 30] {
            if days < length {
                break;
            }
            days -= length;
            month += 1;
        }
        format!("{year}-{month:02}-{:02}T{:02}:{:02}:{:02}.5Z", days + 1, time / 3600, time / 60 % 60, time % 60)
    }

    #[gpui::test]
    fn update_check_installs_only_what_auto_update_allows(cx: &mut TestAppContext) {
        let old = "2026-01-01T00:00:00Z";
        let mut f = setup(cx, |user_dir, _| {
            put(user_dir, "a", "1.0.0", json!({}));
            put(user_dir, "off", "1.0.0", json!({}));
            put(user_dir, "new", "1.0.0", json!({}));
        });
        f.serve("a", "2.0.0", old, json!({"extensionDependencies": ["acme.dep"]}));
        f.serve("dep", "1.0.0", old, json!({}));
        f.serve("off", "2.0.0", old, json!({}));
        let fresh = iso(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() - 3600);
        f.serve("new", "2.0.0", &fresh, json!({}));
        f.set_enabled("acme.off", false);
        let versions = |f: &mut Fixture| {
            f.installed.read_with(f.cx, |s, _| {
                let mut v: Vec<String> = s.all().iter().filter(|e| !e.builtin)
                    .map(|e| format!("{} {}", e.id, e.manifest["version"].as_str().unwrap())).collect();
                v.sort();
                v
            })
        };
        let outdated = |f: &mut Fixture| {
            let mut ids = f.installed.read_with(f.cx, |s, _| s.outdated().iter().map(|m| m.id.clone()).collect::<Vec<_>>());
            ids.sort();
            ids
        };

        f.settings(json!({"extensions.autoUpdate": "off"}));
        f.check_for_updates();
        assert_eq!(outdated(&mut f), ["acme.a", "acme.new", "acme.off"]);
        assert_eq!(versions(&mut f), ["acme.a 1.0.0", "acme.new 1.0.0", "acme.off 1.0.0"]);

        f.settings(json!({}));
        f.check_for_updates();
        // Disabled ones are not updated, and a fresh release waits `extensions.autoUpdateDelay`.
        assert_eq!(versions(&mut f), ["acme.a 2.0.0", "acme.dep 1.0.0", "acme.new 1.0.0", "acme.off 1.0.0"]);
        assert_eq!(outdated(&mut f), ["acme.new", "acme.off"]);

        f.settings(json!({"extensions.autoUpdateDelay": 0, "extensions.autoUpdate": "on"}));
        f.check_for_updates();
        assert_eq!(versions(&mut f)[2], "acme.new 2.0.0");
    }

    #[gpui::test]
    fn a_vsix_install_is_not_auto_updated(cx: &mut TestAppContext) {
        let mut f = setup(cx, |_, _| {});
        let file = f.dir.path().join("a.vsix");
        std::fs::write(&file, vsix(&[("extension/package.json", &manifest("a", "1.0.0", json!({})))])).unwrap();
        f.installed.update(f.cx, |s, cx| s.install_vsix(file.clone(), cx)).detach();
        f.cx.run_until_parked();
        f.serve("a", "2.0.0", "2026-01-01T00:00:00Z", json!({}));
        f.check_for_updates();
        assert_eq!(f.installed.read_with(f.cx, |s, _| s.outdated().len()), 1, "still offered");
        assert!(f.user_dir().join("acme.a-1.0.0/package.json").is_file());
        assert!(!f.user_dir().join("acme.a-2.0.0").exists());

        // Uninstalling forgets the pin.
        assert_eq!(f.uninstall("acme.a"), Ok(()));
        put(&f.user_dir(), "a", "1.5.0", json!({}));
        f.cx.update(|_, cx| apply_change(cx));
        f.check_for_updates();
        assert!(f.user_dir().join("acme.a-2.0.0").exists());
    }

    #[gpui::test]
    fn uninstall_or_update_of_a_running_extension_needs_restart(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, _| {
            put(user_dir, "a", "1.0.0", code());
            put(user_dir, "b", "1.0.0", code());
        });
        f.eh.update(f.cx, |s, cx| s.fire("*", cx));
        f.ready();
        f.calls();
        f.eh.update(f.cx, |s, _| {
            s.mark_activated("acme.a");
            s.mark_activated("acme.b");
        });

        assert_eq!(f.uninstall("acme.a"), Ok(()));
        let listed: Value = serde_json::from_slice(&std::fs::read(f.user_dir().join(".obsolete")).unwrap()).unwrap();
        assert_eq!(listed, json!({"acme.a-1.0.0": true}));
        assert!(f.installed.read_with(f.cx, |s, cx| s.needs_restart("acme.a", cx)));

        f.serve("b", "2.0.0", "2026-01-01T00:00:00Z", code());
        f.check_for_updates();
        assert!(f.installed.read_with(f.cx, |s, cx| s.needs_restart("acme.b", cx)));
        assert!(f.deltas().is_empty(), "what runs stays until a restart");
    }

    #[gpui::test]
    fn updates_are_checked_at_start_and_every_twelve_hours(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, _| put(user_dir, "a", "1.0.0", json!({})));
        let checks = |f: &Fixture| {
            f.asked.lock().unwrap().iter().filter(|u| u.ends_with("/acme/a/win32-x64")).count()
        };
        assert_eq!(checks(&f), 0);
        f.installed.update(f.cx, |s, cx| s.start_update_checks(cx));
        f.cx.run_until_parked();
        assert_eq!(checks(&f), 1);
        f.cx.executor().advance_clock(Duration::from_secs(12 * 60 * 60));
        f.cx.run_until_parked();
        assert_eq!(checks(&f), 2);
        f.settings(json!({"extensions.autoCheckUpdates": false}));
        f.cx.executor().advance_clock(Duration::from_secs(12 * 60 * 60));
        f.cx.run_until_parked();
        assert_eq!(checks(&f), 2);
    }

    #[test]
    fn publish_times_and_auto_update_values() {
        assert_eq!(epoch_seconds("1970-01-02T00:00:01.5Z"), Some(86_401));
        assert_eq!(epoch_seconds("2026-03-01T00:00:00Z"), Some(1_772_323_200));
        assert_eq!(epoch_seconds("yesterday"), None);
        for off in [json!("off"), json!(false), json!("onlySelectedExtensions")] {
            assert!(!auto_update_on(Some(&off)), "{off}");
        }
        for on in [None, Some(json!("on")), Some(json!(true)), Some(json!("onlyEnabledExtensions"))] {
            assert!(auto_update_on(on.as_ref()), "{on:?}");
        }
    }

    #[gpui::test]
    fn bisect_finds_culprit(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, data_dir| {
            for i in 0..9 {
                put(user_dir, &format!("e{i}"), "1.0.0", json!({}));
            }
            std::fs::write(
                data_dir.join("globalStorage/state.json"),
                r#"{"extensionsIdentifiers/disabled":[{"id":"acme.e8"}]}"#,
            )
            .unwrap();
        });
        let before = f.enabled();
        assert_eq!(before.len(), 8);
        let culprit = "acme.e5";
        assert!(f.wb.update_in(f.cx, |wb, window, cx| wb.run_command("extension.bisect.start", window, cx)));
        f.cx.run_until_parked();
        let detail = f.wb.read_with(f.cx, |wb, _| wb.dialog.as_ref().and_then(|d| d.detail.clone()));
        assert!(detail.expect("asks first").contains("(~5 times)"));
        f.wb.update_in(f.cx, |wb, window, cx| wb.close_dialog(Some(0), window, cx));
        f.cx.run_until_parked();
        assert!(f.enabled().is_empty(), "the first round disables everything");

        let mut answers = 0;
        while f.wb.read_with(f.cx, |wb, _| wb.dialog.is_none()) {
            answers += 1;
            assert!(answers <= 5, "not converging");
            let bad = f.enabled().iter().any(|id| id == culprit);
            let label = if bad { "I can reproduce" } else { "I can't reproduce" };
            let (run, message) = f.wb.read_with(f.cx, |wb, _| {
                let prompt = wb.notifications.items.iter().find(|n| n.message.starts_with("Extension Bisect is active")).expect("prompt");
                let action = prompt.actions.iter().find(|a| a.label == label).expect("action");
                (action.run.clone(), prompt.message.clone())
            });
            if answers == 1 {
                assert_eq!(message, "Extension Bisect is active and has disabled 8 extensions. Check if you can still reproduce the problem and proceed by selecting from these options.");
            }
            f.wb.update_in(f.cx, |wb, window, cx| run(wb, window, cx));
            f.cx.run_until_parked();
        }
        // Everything off, three halvings, and the confirmation that only the culprit is off.
        assert_eq!(answers, 5);
        let detail = f.wb.read_with(f.cx, |wb, _| wb.dialog.as_ref().and_then(|d| d.detail.clone()));
        assert_eq!(detail.unwrap(), "Extension Bisect is done and has identified acme.e5 as the extension causing the problem.");
        f.wb.update_in(f.cx, |wb, window, cx| wb.close_dialog(Some(0), window, cx));
        f.cx.run_until_parked();
        // "Keep this extension disabled" starts checked; everything else is as before.
        let after: Vec<String> = before.into_iter().filter(|id| id != culprit).collect();
        assert_eq!(f.enabled(), after);
    }

    #[gpui::test]
    fn stopping_bisect_restores_enablement(cx: &mut TestAppContext) {
        let mut f = setup(cx, |user_dir, _| {
            put(user_dir, "a", "1.0.0", json!({}));
            put(user_dir, "b", "1.0.0", json!({}));
        });
        f.wb.update_in(f.cx, |wb, window, cx| wb.run_command("extension.bisect.start", window, cx));
        f.cx.run_until_parked();
        f.wb.update_in(f.cx, |wb, window, cx| wb.close_dialog(Some(0), window, cx));
        f.cx.run_until_parked();
        assert!(f.enabled().is_empty());
        f.wb.update_in(f.cx, |wb, window, cx| wb.run_command("extension.bisect.stop", window, cx));
        f.cx.run_until_parked();
        assert_eq!(f.enabled(), ["acme.a", "acme.b"]);
    }

    #[test]
    fn allowed_extensions_rules() {
        let check = |cfg: Option<Value>, id: &str, ver: Option<&str>, pre: bool, plat: Option<&str>| {
            let parsed = parse_allowed_config(cfg.as_ref());
            check_allowed(parsed.as_ref(), id, None, ver, pre, plat)
        };
        // Defaults / wildcard allow everything.
        assert_eq!(check(None, "acme.ext", Some("1.0.0"), false, None), Ok(()));
        assert_eq!(check(Some(json!("*")), "acme.ext", Some("1.0.0"), false, None), Ok(()));
        assert_eq!(check(Some(json!({"*": true})), "acme.ext", Some("1.0.0"), false, None), Ok(()));
        // Empty object disallows everything.
        let link = ALLOWED_SETTINGS_LINK;
        assert_eq!(check(Some(json!({})), "acme.ext", Some("1.0.0"), false, None), Err(format!("it is not in the [allowed list]({link})")));
        // Specific id bool / case-insensitive.
        assert_eq!(check(Some(json!({"ACME.Ext": true})), "acme.ext", None, false, None), Ok(()));
        assert_eq!(check(Some(json!({"acme.ext": false})), "acme.ext", None, false, None), Err(format!("it is not in the [allowed list]({link})")));
        // Specific id "stable".
        assert_eq!(check(Some(json!({"acme.ext": "stable"})), "acme.ext", Some("1.0.0"), false, None), Ok(()));
        assert_eq!(
            check(Some(json!({"acme.ext": "stable"})), "acme.ext", Some("1.0.0"), true, None),
            Err(format!("the pre-release versions of this extension are not in the [allowed list]({link})"))
        );
        // Specific id version + platform list.
        let vers = json!({"acme.ext": ["1.0.0", "1.2.3@darwin-x64", "1.2.3@win32-x64"]});
        assert_eq!(check(Some(vers.clone()), "acme.ext", None, false, None), Ok(()));
        assert_eq!(check(Some(vers.clone()), "acme.ext", Some("1.0.0"), false, Some("linux-x64")), Ok(()));
        assert_eq!(check(Some(vers.clone()), "acme.ext", Some("1.2.3"), false, Some("win32-x64")), Ok(()));
        assert_eq!(check(Some(vers.clone()), "acme.ext", Some("1.2.3"), false, Some("universal")), Ok(()));
        assert_eq!(check(Some(vers.clone()), "acme.ext", Some("1.2.3"), false, None), Ok(()));
        assert_eq!(
            check(Some(vers.clone()), "acme.ext", Some("1.2.3"), false, Some("darwin-arm64")),
            Err(format!("the version 1.2.3 of this extension is not in the [allowed list]({link})"))
        );
        assert_eq!(
            check(Some(vers), "acme.ext", Some("1.0.1"), false, None),
            Err(format!("the version 1.0.1 of this extension is not in the [allowed list]({link})"))
        );
        // Publisher rules.
        assert_eq!(check(Some(json!({"acme": true})), "acme.ext", None, true, None), Ok(()));
        assert_eq!(
            check(Some(json!({"acme": false})), "acme.ext", None, false, None),
            Err(format!("the extensions from this publisher are not in the [allowed list]({link})"))
        );
        assert_eq!(
            check(Some(json!({"acme": "stable"})), "acme.ext", None, true, None),
            Err(format!("the pre-release versions from this publisher are not in the [allowed list]({link})"))
        );
        assert_eq!(check(Some(json!({"acme": "random"})), "acme.ext", None, true, None), Ok(()));
        // Wildcard fallback.
        assert_eq!(check(Some(json!({"*": true, "other": false})), "acme.ext", None, false, None), Ok(()));
        assert_eq!(
            check(Some(json!({"*": false, "other": true})), "acme.ext", None, false, None),
            Err(format!("it is not in the [allowed list]({link})"))
        );
    }

    #[test]
    fn validate_extension_rules() {
        let make = |builtin: bool, m: Value| Extension {
            id: "acme.a".into(),
            dir: PathBuf::from("acme.a-1.0.0"),
            builtin,
            manifest: m,
        };
        assert!(validate_extension(&make(false, json!({"publisher": "acme", "name": "a", "version": "1.0.0", "engines": {"vscode": "^1.90.0"}}))).is_empty());
        assert_eq!(
            validate_extension(&make(false, json!({"publisher": "acme", "name": "a", "version": "bad", "engines": {"vscode": "^1.90.0"}}))),
            vec!["Extension version is not semver compatible."]
        );
        assert_eq!(
            validate_extension(&make(false, json!({"publisher": "acme", "name": "a", "version": "1.0.0", "engines": {}}))),
            vec!["property `engines.vscode` is mandatory and must be of type `string`"]
        );
        assert_eq!(
            validate_extension(&make(false, json!({"publisher": "acme", "name": "a", "version": "1.0.0", "engines": {"vscode": "^1.90.0"}, "activationEvents": ["*"]}))),
            vec!["property `activationEvents` should be omitted if the extension doesn't have a `main` or `browser` property."]
        );
        // Declarative and built-in skip engine version check; code extension enforces it.
        assert!(validate_extension(&make(false, json!({"publisher": "acme", "name": "a", "version": "1.0.0", "engines": {"vscode": "^2.0.0"}}))).is_empty());
        assert!(validate_extension(&make(true, json!({"publisher": "acme", "name": "a", "version": "1.0.0", "main": "./out.js", "engines": {"vscode": "^2.0.0"}}))).is_empty());
        assert_eq!(
            validate_extension(&make(false, json!({"publisher": "acme", "name": "a", "version": "1.0.0", "main": "./out.js", "engines": {"vscode": "^2.0.0"}}))),
            vec![format!("Extension is not compatible with Code {}. Extension requires: ^2.0.0.", edoctsur_extensions::CODE_OSS_VERSION)]
        );
    }

    #[gpui::test]
    fn vsix_install_refused_when_disallowed(cx: &mut TestAppContext) {
        let mut f = setup(cx, |_, _| {});
        f.settings(json!({"extensions.allowed": {"acme": false}}));
        let path = f.dir.path().join("blocked.vsix");
        let pkg = manifest("blocked", "1.0.0", json!({}));
        std::fs::write(&path, vsix(&[("extension/package.json", &pkg)])).unwrap();
        let task = f.installed.update(f.cx, |s, cx| s.install_vsix(path, cx));
        f.cx.run_until_parked();
        let res = task.now_or_never().expect("done");
        assert_eq!(
            res.unwrap_err(),
            format!("This extension cannot be installed because the extensions from this publisher are not in the [allowed list]({ALLOWED_SETTINGS_LINK})")
        );
        assert!(f.installed.read_with(f.cx, |s, _| s.all().iter().all(|e| e.id != "acme.blocked")));
    }
}
