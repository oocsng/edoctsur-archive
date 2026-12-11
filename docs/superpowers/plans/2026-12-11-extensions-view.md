# Extensions: Install and Extensions View Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Install, update, disable and uninstall Open VSX extensions from a browsable Extensions view, from a `.vsix` file, or by id. Extension dependencies and packs are resolved at install time. Changes take effect without restarting edoctsur, wherever VS Code also manages without one.

**Architecture:**
- **Install engine:** the existing Open VSX code in `crates/import/src/openvsx.rs` grows into it. A new `install.rs` adds `.vsix` install, SHA-256 checks, dependency and pack resolution, and uninstall through an `.obsolete` file. Both files stay pure, with no gpui.
- **Gallery client:** a new `gallery.rs` in the same crate covers search, details, readme, changelog and icons.
- **Workbench:** `crates/workbench/src/extensions_view/` (the side bar view and the extension editor tab) and `crates/workbench/src/extensions.rs` (the installed set, enable and disable, and live add and remove, which rescans the declarative contributions and calls `$deltaExtensions` on the running host).

**Tech Stack:** Rust 2024, gpui (rev ce8287d), `ureq` 3.6.0 and `zip` 8.6.0 (already used by `edoctsur-import`), and `sha2` 0.10.9 (new; in the local cargo cache and already in `Cargo.lock`).

**Spec:** `docs/superpowers/specs/2026-12-06-edoctsur-design.md`, in these sections:
- Everyday feature set → Workbench: "an Extensions view (Open VSX gallery)".
- Architecture: "Extensions install as `.vsix` files …".
- Non-goals: "the Visual Studio Marketplace".
- Build order: "Extension host … Open VSX install, the Extensions view".

The prior plan for the same build-order step is `docs/superpowers/plans/2026-12-11-exthost.md`. This plan needs its Task 4 (`ExtHostService`, storage, `ExtensionsGlobal`) and its Task 7 (contributed commands, used by the Features tab).

## Global Constraints

- Spec, verbatim: "Extensions install as `.vsix` files: \"Install from VSIX…\" for a local file, and \"Install by ID\", which downloads the latest version from the Open VSX API. Extension dependencies and extension packs are resolved at install time. *(My call.)* A browsable Extensions view (Open VSX gallery) is part of the everyday feature set."
- Spec, verbatim, from the non-goals: "Microsoft-only extensions and services: Pylance, ms-vscode.cpptools, the Visual Studio Marketplace, …. Where an open alternative exists (basedpyright, clangd, codelldb), it is used instead, and the importer says so."
  - The view and the installer use `openvsx::classify` for the same messages.
  - A `BUILTIN_COVERED` id can still be installed. Its row says it is covered by the built-in server, and Plan C1 never activates it.
- Spec, verbatim: "Looks like VS Code: same layout, metrics, colours, icons." Measure the view and the editor from Code-OSS 1.143.1 CSS:
  - `workbench/contrib/extensions/browser/media/extensionsViewlet.css` and `extension.css`;
  - `extensionEditor.css`;
  - `extensionsList.ts` for the row height.

  Compare against clean-profile VS Code using the same Open VSX gallery: VSCodium, or VS Code with `product.json` pointed at Open VSX in a temp copy. VS Code's own gallery is the Marketplace, so its *results* will differ. Its *layout* is what must match.
- Network calls go only to `https://open-vsx.org/api`, with the generic `User-Agent: edoctsur` (as in the importer). No user data is sent.
- Gates for every task:
  - `cargo test --workspace --offline`
  - `cargo clippy --workspace --all-targets --offline -- -D warnings`
  - Tests that touch the network are `#[ignore]`. Unit tests use the `fetch` closure seam that `openvsx::install` already has.

Decisions this plan makes (nothing in the spec says otherwise):
- **Folders:** one folder per version, `<id>-<version>[-<platform>]`, the same name `openvsx::install` already writes.
- **Update or uninstall:** the old folder is listed in `<extensions dir>/.obsolete`, a JSON object `{"<folder>": true}` in Code-OSS's format.
  - The scanner skips listed folders.
  - Start-up deletes them and clears the list.
  - Files in use by a running host can't be deleted on Windows, which is why deletion waits.
- **Disabled extensions:** stored as a list in global storage (Plan C1 Task 4) under Code-OSS's key `extensionsIdentifiers/disabled`, as `[{"id": "<id>"}]`.
- **Updates:** checked at start-up and every 12 hours, as Code-OSS does. `extensions.autoUpdate` (default `true`, as in Code-OSS) installs them; with `false`, the view shows "Update".

## Review Focus

1. **A hostile, corrupt or tampered `.vsix`.**
   - Zip-slip entries are refused, as the importer already does.
   - The archive must have `extension/package.json` with a `publisher` and a `name`.
   - Open VSX downloads are checked against the published `sha256` file. A mismatch gives "The downloaded extension is corrupt." and leaves nothing behind.
   - *Test in Task 1.*
2. **Dependency cycles, and packs that name missing, Microsoft-only or covered ids.**
   - Resolution ends.
   - Each id is installed once, in dependency order.
   - Each skipped id gets a reason in the result.
   - A missing *dependency* fails the install of whatever needs it, with Code-OSS's message. A missing *pack member* is only reported.
   - *Test in Task 1.*
3. **Uninstall or update while the host has the extension's files open.** No error. The folder goes to `.obsolete`, and the row shows "Restart Extensions", as Code-OSS does. *Test in Task 1 and Task 2.*
4. **No network, or Open VSX is slow or down.**
   - The gallery shows Code-OSS's error row.
   - The installed list and every other view keep working.
   - No request runs on the UI thread.
   - Searching again cancels the previous request's result.
   - *Test in Task 3 and Task 4.*
5. **Disabling or uninstalling the theme, icon theme or grammar in use.** The editor falls back the way Code-OSS does (the default theme, no file icons, plain text) without a restart or a panic. *Test in Task 2.*

---

## File map

| File | Task | Responsibility |
|---|---|---|
| `crates/import/src/{install,openvsx}.rs`, `crates/extensions/src/scan.rs` | 1 | VSIX, SHA-256, resolution, obsolete folders |
| `crates/workbench/src/extensions.rs`, `app.rs`, `reload.rs` | 2 | Installed set, enable and disable, live add and remove |
| `crates/import/src/gallery.rs`, `crates/workbench/src/extensions.rs` | 3 | Open VSX search, details, assets, updates |
| `crates/workbench/src/extensions_view/{mod,list,row}.rs`, `activity_bar.rs`, `commands.rs` | 4 | The Extensions side bar view |
| `crates/workbench/src/extensions_view/editor.rs`, `editor_area/` | 5 | The extension editor tab, install commands |
| `docs/look/extensions-view.md` | 6 | Acceptance |

---

### Task 1: Install engine

**Files:**
- Create: `crates/import/src/install.rs`.
- Modify:
  - `crates/import/src/openvsx.rs`: return the metadata and check SHA-256, then remove the extension-dependencies `shortcut:` comment.
  - `crates/import/Cargo.toml`: `sha2` 0.10.9.
  - `crates/extensions/src/scan.rs`: skip folders listed in `.obsolete`.
- Reference:
  - `platform/extensionManagement/node/extensionManagementService.ts`: install, `.obsolete`, and the "Cannot install … because it depends on …" messages.
  - `platform/extensionManagement/common/extensionManagementUtil.ts`
  - `platform/extensionManagement/node/extensionsScanner.ts`

**Interfaces:**
- Produces in `install.rs`:
  - `pub struct Plan { pub install: Vec<String>, pub skipped: Vec<(String, String)> }`, where `skipped` holds id and reason.
  - `pub fn resolve(root: &str, ext_dir: &Path, manifest_of: &dyn Fn(&str) -> Result<Value, String>) -> Result<Plan, String>`
    - It walks `extensionDependencies` and then `extensionPack`, depth first, with a visited set.
    - Dependencies come before the extensions that need them.
    - Ids that are already installed, or that `classify` rejects, go to `skipped`.
  - `pub fn install_vsix(file: &Path, ext_dir: &Path) -> Result<Installed, String>`
  - `pub struct Installed { pub id: String, pub version: String, pub folder: PathBuf, pub replaced: Option<PathBuf> }`
  - `pub fn uninstall(ext_dir: &Path, id: &str) -> Result<PathBuf, String>`, which lists every folder of `id` in `.obsolete`.
  - `pub fn purge_obsolete(ext_dir: &Path) -> Vec<String>`, run at start-up, which returns the failures.
- Produces in `openvsx.rs`:
  - `pub fn latest(id: &str, fetch) -> Result<Meta, String>`
  - `pub struct Meta { pub id: String, pub version: String, pub download: String, pub sha256: Option<String>, pub manifest: String }`
  - `install` becomes `install_meta(meta: &Meta, ext_dir, fetch) -> Result<Installed, String>`. The importer's call site is updated, and its tests still pass.

- [ ] **Step 1: Write the failing tests.**
  - `resolve_orders_dependencies_first`: A depends on B, which depends on C. The result is [C, B, A].
  - `resolve_handles_cycles`: A depends on B, and B depends on A. Each is installed once.
  - `pack_members_reported_when_missing_or_ms_only`: a pack with `ms-python.vscode-pylance` and a 404 id. Both go to `skipped` with the importer's reasons, and the others install.
  - `missing_dependency_fails_with_code_oss_message`.
  - `vsix_without_manifest_refused`, `vsix_zip_slip_refused` (reuse the importer's fixtures), and `vsix_installs_and_replaces_older_version`. That last one leaves the old folder in `.obsolete`, and `scan` no longer returns it.
  - `sha256_mismatch_leaves_nothing`: the fake `fetch` returns a vsix and a wrong hash. The result is `Err("The downloaded extension is corrupt.")`, and `ext_dir` is unchanged.
  - `purge_removes_listed_and_clears_list`.
- [ ] **Step 2: Implement until they pass.**
- [ ] **Step 3: Run both gates.** The importer tests are in the workspace gate.
- [ ] **Step 4: Commit.** `git commit -m "feat(import): vsix install, sha256, dependency and pack resolution"`

### Task 2: Installed set, enable and disable, live add and remove

**Files:**
- Create: `crates/workbench/src/extensions.rs`.
- Modify:
  - `crates/workbench/src/app.rs`: `ExtensionsGlobal` from Plan C1 becomes an entity owned here; `purge_obsolete` runs at start-up.
  - `crates/workbench/src/reload.rs`: `apply` re-reads `Contributions`.
  - `crates/workbench/src/exthost/mod.rs`
- Reference:
  - `workbench/services/extensions/common/abstractExtensionService.ts`: `_deltaExtensions`, `canAddExtension`/`canRemoveExtension`, and "Restart Extensions".
  - `workbench/services/extensionManagement/browser/extensionEnablementService.ts`

**Interfaces:**
- Produces:
  - `pub struct InstalledExtensions` (entity), with these methods:
    - `all() -> &[Extension]`
    - `is_enabled(id) -> bool`
    - `set_enabled(id, bool, cx)`
    - `install_vsix(path, cx) -> Task<Result<(), String>>`
    - `install_id(id, cx) -> Task<Result<Plan, String>>`
    - `uninstall(id, cx)`
    - `needs_restart(id) -> bool`
  - `pub fn apply_change(cx: &mut App)`
    - It rescans and sets a new `ContributionsGlobal`.
    - It reapplies the theme, icon theme, grammars, languages and keybindings through `reload::apply`.
    - It calls `ExtHostExtensionService.$deltaExtensions(toAdd, toRemove)` on a running host, as `ExtHostService::delta(added, removed)`. Verify the name and shape at the pin.

- [ ] **Step 1: Write the failing tests.**
  - `install_adds_theme_live`: install a fixture theme-only `.vsix`. The theme picker lists it without a restart.
  - `disable_active_theme_falls_back` (Review Focus 5): the default theme is applied, and `settings.json` is not rewritten, as in Code-OSS.
  - `disable_running_code_extension_needs_restart`: once an activated extension is disabled, `needs_restart` is true. A never-activated one is removed through `$deltaExtensions` without a restart.
  - `disabled_extension_not_scanned_into_host`: Plan C1's init data and activation skip disabled ids.
  - `uninstall_marks_obsolete_and_hides`.
  - `bisect_finds_culprit`: with 8 user extensions and a fake "bad" one, "Help: Start Extension Bisect" (`extension.bisect.start`) halves the enabled set each round. It asks Code-OSS's "Good now" / "This is bad" question each time and ends naming the extension in at most 3 rounds. Finishing restores the user's original enablement.
- [ ] **Step 2: Implement until they pass.**
  - "Developer: Restart Extension Host" (Plan C1) is what "Restart Extensions" runs.
  - Bisect follows `workbench/services/extensionManagement/browser/extensionBisect.ts`, except that edoctsur restarts the extension host and reapplies contributions where Code-OSS reloads the window.
  - Bisect state lives in global storage.
  - Once bisect exists, Plan C1's "3 times within 5 minutes" notification gets the "Start Extension Bisect" action.
- [ ] **Step 3: Run both gates.**
- [ ] **Step 4: Commit.** `git commit -m "feat(workbench): installed extensions, enable/disable, live add/remove"`

### Task 3: Gallery client and updates

**Files:**
- Create: `crates/import/src/gallery.rs`.
- Modify: `crates/workbench/src/extensions.rs`.
- Facts, checked live on 2026-12-11:
  - **Search:** `GET /api/-/search?query=<q>&size=<n>&offset=<o>&sortBy=<relevance|downloadCount|rating|timestamp>&sortOrder=desc`.
    - It returns `{extensions:[…], totalSize, offset}`.
    - Each item has `namespace`, `name`, `displayName`, `description`, `version`, `downloadCount`, `averageRating`, `reviewCount`, `verified`, `deprecated` and `timestamp`, plus `files.{download,icon,sha256}`.
  - **Details:** `GET /api/<ns>/<name>`.
    - It adds `files.{readme,changelog,license,manifest}`, `publishedBy`, `categories`, `tags`, `repository`, `homepage`, `license`, `allVersions`, `dependencies`, `bundledExtensions`, `downloads.<platform>` and `targetPlatform`.
    - Check `totalSize` against one live response before relying on it.

**Interfaces:**
- Produces:
  - `pub struct GalleryExt { id, display_name, description, version, publisher, verified, downloads: u64, rating: Option<f32>, reviews: u32, icon: Option<String>, deprecated: bool }`
  - `pub fn search(query: &str, sort: Sort, offset: u32, size: u32, fetch) -> Result<(Vec<GalleryExt>, Option<u32>), String>`
  - `pub fn details(id, fetch) -> Result<Details, String>`
  - `pub fn text_asset(url, fetch) -> Result<String, String>`
  - `pub fn icon_path(id, version, url, cache_dir, fetch) -> Result<PathBuf, String>`
    - The cache is `%APPDATA%\edoctsur\CachedExtensionAssets\<id>-<version>\icon.<ext>`.
    - The size is capped at 1 MiB.
  - `pub fn updates(installed: &[(String, String)], fetch) -> Vec<(String, String)>`, which compares versions as semver.
- In `extensions.rs`: an update check at start-up (after Plan C1's first-frame rule) and every 12 h, off the UI thread, honouring `extensions.autoUpdate`.

- [ ] **Step 1: Write the failing tests** with a fake `fetch` returning trimmed live JSON, using made-up publishers:
  - `search_parses_items`
  - `details_parses_files`
  - `icon_cached_once`
  - `semver_update_detection` (`1.10.0 > 1.9.9`, pre-release ignored)
  - `network_error_is_err_not_panic`
  - `#[ignore] live_search_indent_rainbow`
- [ ] **Step 2: Implement until they pass.**
- [ ] **Step 3: Run both gates.**
- [ ] **Step 4: Commit.** `git commit -m "feat(import): Open VSX gallery client and update check"`

### Task 4: Extensions side bar view

**Files:**
- Create: `crates/workbench/src/extensions_view/{mod,list,row}.rs`.
- Modify:
  - `activity_bar.rs`: the existing "Extensions" item opens the view.
  - `commands.rs` and `keymap.rs`: `workbench.view.extensions` on `Ctrl+Shift+X`.
  - `context_menu.rs`
- Reference: `workbench/contrib/extensions/browser/extensionsViewlet.ts`, `extensionsViews.ts` (sections and `@` queries), `extensionsList.ts`, `extensionsActions.ts` (button labels and gear menu), and their CSS.

**Interfaces:**
- Consumes: Tasks 2 and 3; `text_input.rs` for the search box.
- Produces: `ExtensionsView` (entity), shown in the side bar like the explorer and search views.

- [ ] **Step 1: Write the failing tests** (gpui):
  - **`empty_query_shows_sections`:**
    - It shows "Installed", plus "Recommended" when `.vscode/extensions.json` has `recommendations`. Section titles are as Code-OSS renders them.
    - Microsoft-only recommendations show the importer's replacement text.
  - **`at_filters`:** `@installed`, `@enabled`, `@disabled`, `@builtin`, `@recommended` and `@updates` filter locally. `@sort:installs`, `@sort:rating` and `@sort:name` set the gallery sort.
  - **`typing_searches_gallery_debounced`:** one request for "indent" after 300 ms (verify the delay in `extensionsViewlet.ts`). A newer query drops the older result (Review Focus 4).
  - **`row_layout`:** the row height and the icon, name, version, description, publisher, verified badge, install count and rating positions match the CSS-derived numbers, with a `debug_selector` per part, as in the status bar tests.
  - **`install_button_runs_plan`:**
    - "Install" shows progress, then becomes the gear.
    - Skipped ids from `Plan` show in a notification with their reasons.
  - **`gear_menu_items`:** Disable, Enable, Uninstall, Copy, Copy Extension ID, Extension Settings (opens the Settings editor filtered to `@ext:<id>`), and Restart Extensions when `needs_restart`.
  - **`offline_error_row`:** a failing `fetch` shows Code-OSS's error text in the results, and "Installed" still lists everything.
- [ ] **Step 2: Implement until they pass.**
- [ ] **Step 3: Compare.** Compare side by side with the clean-profile reference at 100% and 125% text size. Fix differences in metrics, colours and text.
- [ ] **Step 4: Run both gates.**
- [ ] **Step 5: Commit.** `git commit -m "feat(workbench): Extensions view"`

### Task 5: Extension editor and install commands

**Files:**
- Create: `crates/workbench/src/extensions_view/editor.rs`.
- Modify:
  - `editor_area/`: a `TabContent::Extension(id)` tab.
  - `commands.rs`
  - `explorer/view.rs`: the context menu on `.vsix` files.
- Reference: `workbench/contrib/extensions/browser/extensionEditor.ts` and `extensionEditor.css`; `extensionFeaturesTab.ts`.

**Interfaces:**
- Consumes: `markdown.rs` (README and changelog rendering); Plan C1's `Contributions` (commands, configuration, keybindings) for the Features tab.
- Produces: commands
  - `workbench.extensions.action.installVSIX` ("Extensions: Install from VSIX…"): file picker, `*.vsix`.
  - `workbench.extensions.installExtension` (args: id). Extensions call it through `$executeCommand`.
  - "Extensions: Install Extension by ID…": a quick input. The spec names it; Code-OSS has no palette entry for it.
  - `workbench.extensions.action.showInstalledExtensions`, `…showRecommendedExtensions`, `…checkForUpdates`, and `…updateAllExtensions` (titles from Code-OSS).

- [ ] **Step 1: Write the failing tests.**
  - **`editor_header`:** icon, name, id, publisher with the verified mark, install count, rating, description, and the action buttons, all in Code-OSS's order.
  - **`details_renders_readme_with_relative_images`:** a relative image resolves against the Open VSX file base URL for gallery items, and against the extension folder for installed ones.
  - **`features_tab_lists_contributions`:** commands with their keybindings, and settings with their defaults.
  - **`changelog_tab`**
  - **`install_vsix_command`:** the picker is filtered to `.vsix`. Installing shows Code-OSS's "Completed installing … extension from VSIX." notification.
  - **`install_by_id_rejects_garbage`:** "not an id" gives "Invalid extension id: not an id".
- [ ] **Step 2: Implement until they pass.**
- [ ] **Step 3: Compare.** Compare side by side with the reference.
- [ ] **Step 4: Run both gates.**
- [ ] **Step 5: Commit.** `git commit -m "feat(workbench): extension editor and install commands"`

### Task 6: Acceptance

**Files:**
- Create: `docs/look/extensions-view.md`: counts and behaviour only.

- [ ] **Step 1: Run the flows** in a scratch profile:
  - Search "rainbow", install rainbow-csv, open a `.csv`: colours appear with no restart.
  - Install an extension pack that has a dependency, for example `vscjava.vscode-java-pack`: every member is installed or reported.
  - Disable, enable and uninstall Error Lens while it is active: "Restart Extensions" appears, and after restarting it is gone.
  - Install from a downloaded `.vsix`.
  - Install by id.
  - Pull the network cable or block `open-vsx.org`: the error row shows, and "Installed" still works.
- [ ] **Step 2: Compare** the view and the editor side by side with the reference at the same size. List every difference that remains and why.
- [ ] **Step 3: Record and commit.**
  - Write `docs/look/extensions-view.md`.
  - Run the personal-data scan.
  - `git commit -m "docs(look): Extensions view acceptance"`
