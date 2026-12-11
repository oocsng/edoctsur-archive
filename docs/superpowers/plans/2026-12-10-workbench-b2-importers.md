# Workbench B2b: Settings Importers Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Import settings, keybindings, snippets and extensions from VS Code, VSCodium, Cursor, Windsurf, Code - OSS and Zed into edoctsur's own config, offered on first run and from the command palette, with a report of what didn't come over.

**Architecture:**
- A new pure crate, `edoctsur-import` (no gpui). It finds the source editors, reads them (never writes them), maps Zed's names to VS Code's, and installs extensions from Open VSX. It returns an `Import` value: settings, keybindings, snippet files, extension ids and report lines.
- The workbench applies an `Import` through the B1 write path (`Workbench::edit_user_file_with` in `app.rs`), so the dirty-buffer and invalid-file rules of the Settings and Keyboard Shortcuts editors hold here too. The report opens in an untitled tab.
- Extensions go to `user_extensions_dir()` (`%USERPROFILE%\.edoctsur\extensions`), which the extension scanner already reads at startup.

**Tech Stack:** Rust 2024, gpui (rev ce8287d), `jsonc-parser` 0.34 and `serde_json` (already used), `ureq` 3 (HTTPS to Open VSX; 3.3.0 is in the local cache) and `zip` 8 (the `.vsix` format; 8.5.1 is in the local cache).

**Spec:** `docs/superpowers/specs/2026-12-06-edoctsur-design.md` (Goals → 7 "Import settings from another editor"; Non-goals; Success checks → "Importing a VS Code profile …"; Build order → Workbench → "the VS Code-family and Zed importers"). The terminal is a separate plan: `docs/superpowers/plans/2026-12-10-workbench-b2-terminal.md`.

## Global Constraints

- Spec, verbatim: "**Import settings from another editor.** *(Owner's decision.)* Offered on first run and from the command palette. It writes only to the user's local edoctsur config directory and never touches the source editor."
- Spec, verbatim: "**VS Code family** (VS Code, VSCodium, Cursor, Windsurf, Code-OSS): one importer, because they share a format; only the profile path differs. It copies `settings.json`, `keybindings.json` and `snippets/`, and installs every listed extension that Open VSX has. A report lists what it couldn't bring over, with open replacements where they exist (Pylance → basedpyright)."
- Spec, verbatim: "**Zed:** `settings.json` and `keymap.json`, using a mapping table from Zed setting names and actions to VS Code ones. Unmapped entries go in the report. Zed extensions are not converted."
- Spec, verbatim: "Microsoft-only extensions and services: Pylance, ms-vscode.cpptools, the Visual Studio Marketplace, Settings Sync, Live Share, Copilot/AI chat, and the Remote SSH/WSL/Containers extensions. … Where an open alternative exists (basedpyright, clangd, codelldb), it is used instead, and the importer says so."
- Spec, verbatim: "Each importer is a separate source module, so more can be added when there's demand." So: `vscode.rs` and `zed.rs`, each returning an `Import`.
- Spec, verbatim: "Third-party crates are allowed for well-defined standards and data structures: … archive/zip." `zip` is that. `ureq` is read as the HTTP/TLS standard; it is the one new crate the spec doesn't name (see the handoff note).
- "The repository ships a fresh, default-configured editor." Test fixtures are made up. No owner settings, extension lists, paths or user names in committed files.
- Gates for every task:
  - `cargo test --workspace --offline`
  - `cargo clippy --workspace --all-targets --offline -- -D warnings`

How an import merges into edoctsur's existing files (my call; nothing in the spec says otherwise):
- `settings.json`: every top-level key of the source is set with `json_edit::set_property`. The imported value wins; keys only edoctsur has stay; comments in edoctsur's file stay. Comments in the source file are not carried over.
- `keybindings.json`: every source entry is appended, unless an equal entry (same `key`, `command`, `when`, `args`) is already there.
- `snippets/`: every file is copied, unless edoctsur already has a file with that name (the report lists it as skipped).
- Extensions: an id already installed is skipped.

## Review Focus

1. **edoctsur's `settings.json` or `keybindings.json` is open with unsaved changes, or doesn't parse.** The B1 rules apply unchanged: settings are written into the buffer and saved; keybindings are refused with B1's message; an invalid file isn't written. The report says which file wasn't imported and why. No typing is lost. *Test in Task 4.*
2. **A source file uses comments and trailing commas, or doesn't parse, or can't be read.** JSONC is accepted. A broken file becomes one report line, and the other files still import. *Test in Task 1.*
3. **The source editor is never written.** After an import, every file under the source's User and extensions folders has the same bytes and modified time. *Test in Task 1 (reading) and Task 4 (a whole import).*
4. **A hostile or broken `.vsix`.** Entries with `..`, absolute paths or drive letters are refused ("zip slip"). A failed or partial download leaves nothing in the extensions folder: extraction goes to a temp folder next to it, then one rename. *Test in Task 3.*
5. **No network, Open VSX is down, or an extension isn't on Open VSX.** Each extension gets a report line. Settings, keybindings and snippets still import. The UI doesn't block: installs run off the UI thread. *Test in Task 3 and Task 4.*
6. **The source uses VS Code profiles** (`User/profiles/<id>/`). Only the default profile is imported, and the report says so. *Test in Task 1.*

---

## File map

| File | Task | Responsibility |
|---|---|---|
| `crates/import/src/{lib,source,vscode}.rs` | 1 | `Import`, `Source`, detection, the VS Code-family reader |
| `crates/import/src/zed.rs` | 2 | Zed settings and keymap mapping tables |
| `crates/import/src/openvsx.rs`, `crates/extensions/src/lib.rs` | 3 | Classify and install extensions; the built-in coverage list |
| `crates/workbench/src/import.rs`, `{quick_input,commands,app}.rs` | 4 | Commands, source picker, first-run offer, applying, report |

---

### Task 1: Sources and the VS Code-family reader

**Files:**
- Create: `crates/import/Cargo.toml` (package `edoctsur-import`; `jsonc-parser` 0.34 with `serde`, `serde_json`), `crates/import/src/{lib,source,vscode}.rs`

**Interfaces:**
- Produces:
  - `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Source { VsCode, VsCodium, Cursor, Windsurf, CodeOss, Zed }` with `pub fn name(self) -> &'static str`: "VS Code", "VSCodium", "Cursor", "Windsurf", "Code - OSS", "Zed".
  - `pub struct Found { pub source: Source, pub user_dir: PathBuf, pub extensions_dir: Option<PathBuf> }`
  - `pub fn detect(env: &dyn Fn(&str) -> Option<String>, exists: &dyn Fn(&Path) -> bool) -> Vec<Found>`
  - `#[derive(Default, Debug, PartialEq)] pub struct Import { pub settings: serde_json::Map<String, Value>, pub keybindings: Vec<Value>, pub snippets: Vec<PathBuf>, pub extensions: Vec<String>, pub report: Vec<ReportLine> }`
  - `#[derive(Debug, PartialEq)] pub struct ReportLine { pub kind: ReportKind, pub item: String, pub note: String }` with `pub enum ReportKind { Imported, Skipped, NotAvailable, Failed }`
  - `pub fn read_vscode(found: &Found) -> Import`
  - `pub fn parse_jsonc(text: &str) -> Result<Value, String>` (shared with Task 2)

- [x] **Step 1: Write the failing tests** (fixtures built in a temp dir; fake `env` and `exists`).
  - `detects_each_family_member`: with `APPDATA=C:\A` and `USERPROFILE=C:\U`, a source is found when its User folder has `settings.json` or `keybindings.json`, or its extensions folder has `extensions.json`:

| Source | User folder | Extensions folder |
|---|---|---|
| VS Code | `C:\A\Code\User` | `C:\U\.vscode\extensions` |
| VSCodium | `C:\A\VSCodium\User` | `C:\U\.vscode-oss\extensions` |
| Cursor | `C:\A\Cursor\User` | `C:\U\.cursor\extensions` |
| Windsurf | `C:\A\Windsurf\User` | `C:\U\.windsurf\extensions` |
| Code - OSS | `C:\A\Code - OSS\User` | `C:\U\.vscode-oss\extensions` (same folder as VSCodium) |
| Zed | `C:\A\Zed` (`settings.json` or `keymap.json`) | none |

    Checked: VS Code (this machine), Code - OSS (`product.json`: `nameLong` "Code - OSS", `dataFolderName` ".vscode-oss"), VSCodium (its migration docs). Cursor: `%APPDATA%\Cursor\User` is confirmed by Cursor forum posts, and staff there say to back up `%APPDATA%\Cursor` and `%USERPROFILE%\.cursor`; `.cursor\extensions` is named by several community guides. Windsurf: both rows come from one third-party guide (`%APPDATA%\Windsurf\User`, `%USERPROFILE%\.windsurf\extensions`); Windsurf's own docs don't say. Neither is installed here, so nothing was checked on disk.
    - `missing_extension_list_reported`: a found source whose User folder exists but whose extensions folder has no `extensions.json` gets one `Skipped` line: "No extension list found at {path}." A wrong guessed path then shows up in the report instead of failing silently.
    - VSCodium and Code - OSS share the extensions folder, so the same extension list can show under both.
  - `reads_settings_keybindings_snippets_extensions`: a User folder with JSONC `settings.json` (a comment and a trailing comma), `keybindings.json` (two entries), `snippets/rust.json` and `snippets/all.code-snippets`, and an extensions folder whose `extensions.json` lists `a.b`, `c.d` and `e.f`, with `.obsolete` = `{"c.d-1.0.0": true}` → settings and keybindings parsed, both snippet paths, extensions `["a.b", "e.f"]` (ids lowercased; `.obsolete` keys are folder names, `<id>-<version>`).
  - `broken_file_is_reported`: a `settings.json` that doesn't parse → no settings, one `Failed` line for "settings.json", and keybindings still read.
  - `profiles_are_reported`: a `User/profiles/x1/settings.json` → one `Skipped` line: "Profiles other than the default profile are not imported."
  - `source_untouched`: bytes and modified times of every source file are the same after `read_vscode`.
- [x] **Step 2: Run them to make sure they fail.**
- [x] **Step 3: Implement.** Open source files for reading only. Missing files are not errors and get no report line.
- [x] **Step 4: Run the tests, then the gates.**
- [ ] **Step 5: Commit.** `git commit -m "feat(import): find source editors; read the VS Code family"`

---

### Task 2: Zed settings and keymap

**Files:**
- Create: `crates/import/src/zed.rs`

**Interfaces:**
- Consumes: `Found`, `Import`, `ReportLine`, `parse_jsonc` (Task 1).
- Produces: `pub fn read_zed(found: &Found, known_themes: &[String]) -> Import`. `known_themes` are the labels of the colour themes edoctsur has.

- [x] **Step 1: Write the failing tests.**
  - `maps_settings`: one assertion per row of the settings table below.
  - `maps_keymap`: one assertion per row of the actions table, plus:
    - Modifier order in Zed isn't fixed (`shift-alt-enter`, `ctrl-shift-alt-c`): write them in Code-OSS order, ctrl, shift, alt, then meta/win. `"ctrl-shift-p"` → `"ctrl+shift+p"`; `"shift-alt-f"` → `"shift+alt+f"`; `"ctrl-k ctrl-s"` → `"ctrl+k ctrl+s"`; `"cmd-p"`/`"super-p"`/`"win-p"` → `"win+p"`; `` "alt-`" `` → `` "alt+`" ``.
    - Context `"Editor"` or `"Editor && mode == full"` → `"when": "editorTextFocus"`; `"Terminal"` → `"terminalFocus"`; `"ProjectPanel"` → `"filesExplorerFocus"`; `"!Terminal"` → `"!terminalFocus"`; `"Workspace"`, `"Pane"` or none → no `when`. Any other context → the binding is reported, not imported.
    - An action with arguments (`["editor::Foo", {...}]`), an unmapped action, and a `null` binding → each one `NotAvailable` line with the key and action.
  - `unmapped_setting_reported`: `"vim_mode": true` → `NotAvailable` "vim_mode" with note "Vim mode needs the Vim extension (vscodevim.vim)."; `"telemetry"` → `NotAvailable` with note "No equivalent."
  - `theme_only_when_known`: `"theme": "Solarized Dark"` with `known_themes = ["Solarized Dark"]` → `workbench.colorTheme`; `"One Dark"` unknown → reported. For `{"mode": "system", "light": …, "dark": …}` the `dark` name is used for modes `dark` and `system`, `light` for `light`.

Settings table (Zed → VS Code):

| Zed | VS Code |
|---|---|
| `buffer_font_family` | `editor.fontFamily` (with `buffer_font_fallbacks` appended, comma-separated) |
| `buffer_font_size` | `editor.fontSize` |
| `buffer_line_height`: `"comfortable"` / `"standard"` / `{"custom": n}` | `editor.lineHeight`: 1.618 / 1.3 / n |
| `tab_size` | `editor.tabSize` |
| `hard_tabs` | `editor.insertSpaces` = not `hard_tabs` |
| `soft_wrap`: `none` or `prefer_line` (deprecated) / `editor_width` / `bounded`, and `preferred_line_length` from older Zed configs | `editor.wordWrap`: `off` / `on` / `bounded` / `wordWrapColumn` |
| `preferred_line_length` | `editor.wordWrapColumn` |
| `show_whitespaces`: `selection` / `none` / `all` / `boundary` / `trailing` (checked in Zed's `default.json`) | `editor.renderWhitespace`, same values |
| `format_on_save`: `"on"` / `"off"` / `"modifications"` / `"modifications_if_available"` | `editor.formatOnSave`: true / false / true plus `editor.formatOnSaveMode` `"modifications"` / true plus `"modificationsIfAvailable"` |
| `autosave`: `"off"` / `"on_focus_change"` / `"on_window_change"` / `{"after_delay": {"milliseconds": n}}` | `files.autoSave`: `off` / `onFocusChange` / `onWindowChange` / `afterDelay` plus `files.autoSaveDelay` = n |
| `remove_trailing_whitespace_on_save` | `files.trimTrailingWhitespace` |
| `ensure_final_newline_on_save` | `files.insertFinalNewline` |
| `cursor_blink`: false | `editor.cursorBlinking`: `"solid"` (true → `"blink"`) |
| `relative_line_numbers`: `"enabled"`, `"wrapped"` or (older) true | `editor.lineNumbers`: `"relative"` (`"disabled"`/false: nothing) |
| `gutter.line_numbers`: false | `editor.lineNumbers`: `"off"` |
| `minimap.show`: `"never"` / `"always"` | `editor.minimap.enabled`: false / true (`"auto"` is reported) |
| `indent_guides.enabled` | `editor.guides.indentation` |
| `file_scan_exclusions` (glob list) | `files.exclude`: each glob → true; the `"..."` entry (Zed's "keep the defaults") is skipped |
| `theme` | `workbench.colorTheme` (only a known theme, see the test) |
| `terminal.font_family` / `terminal.font_size` | `terminal.integrated.fontFamily` / `terminal.integrated.fontSize` |
| `terminal.line_height`: `"comfortable"` / `"standard"` / `{"custom": n}` | `terminal.integrated.lineHeight`: 1.618 / 1.3 / n |
| `base_keymap`: `"VSCode"` | nothing (already VS Code's); any other value is reported |

Everything else, including `languages`, `icon_theme`, `ui_font_*` and `buffer_font_features`, is reported.

Actions table (Zed → VS Code command):

| Zed | VS Code |
|---|---|
| `command_palette::Toggle` | `workbench.action.showCommands` |
| `file_finder::Toggle` | `workbench.action.quickOpen` |
| `go_to_line::Toggle` | `workbench.action.gotoLine` |
| `workspace::ToggleLeftDock` | `workbench.action.toggleSidebarVisibility` |
| `workspace::ToggleBottomDock` | `workbench.action.togglePanel` |
| `terminal_panel::Toggle` (also accept the older `terminal_panel::ToggleFocus`) | `workbench.action.terminal.toggleTerminal` |
| `workspace::NewTerminal` | `workbench.action.terminal.new` |
| `workspace::NewFile` | `workbench.action.files.newUntitledFile` |
| `workspace::Open` | `workbench.action.files.openFolder` |
| `workspace::Save` / `workspace::SaveAs` | `workbench.action.files.save` / `workbench.action.files.saveAs` |
| `pane::CloseActiveItem` | `workbench.action.closeActiveEditor` |
| `pane::ActivateNextItem` / `pane::ActivatePreviousItem` | `workbench.action.nextEditor` / `workbench.action.previousEditor` |
| `pane::DeploySearch` | `workbench.action.findInFiles` |
| `buffer_search::Deploy` | `actions.find` |
| `project_panel::ToggleFocus` | `workbench.view.explorer` |
| `diagnostics::Deploy` | `workbench.actions.view.problems` |
| `zed::OpenSettings` / `zed::OpenKeymap` | `workbench.action.openSettings` / `workbench.action.openGlobalKeybindings` |
| `editor::Undo` / `editor::Redo` | `undo` / `redo` |
| `editor::Cut` / `editor::Copy` / `editor::Paste` | `editor.action.clipboardCutAction` / `editor.action.clipboardCopyAction` / `editor.action.clipboardPasteAction` |
| `editor::SelectAll` | `editor.action.selectAll` |
| `editor::GoToDefinition` | `editor.action.revealDefinition` |
| `editor::FindAllReferences` | `editor.action.goToReferences` |
| `editor::Rename` | `editor.action.rename` |
| `editor::Format` | `editor.action.formatDocument` |
| `editor::ToggleComments` | `editor.action.commentLine` |
| `editor::Hover` | `editor.action.showHover` |
| `editor::ShowCompletions` | `editor.action.triggerSuggest` |
| `editor::ToggleCodeActions` | `editor.action.quickFix` |
| `editor::MoveLineUp` / `editor::MoveLineDown` | `editor.action.moveLinesUpAction` / `editor.action.moveLinesDownAction` |
| `editor::DuplicateLineDown` | `editor.action.copyLinesDownAction` |
| `editor::DeleteLine` | `editor.action.deleteLines` |
| `editor::SelectNext` | `editor.action.addSelectionToNextFindMatch` |
| `editor::AddSelectionAbove` / `editor::AddSelectionBelow` | `editor.action.insertCursorAbove` / `editor.action.insertCursorBelow` |
| `editor::ToggleFold` | `editor.toggleFold` |

Checked against Zed's `assets/keymaps/default-windows.json`, `assets/settings/default.json` (main) and the all-settings docs: every action exists except `terminal_panel::ToggleFocus`, now `terminal_panel::Toggle`. Zed keys use `ctrl-`, `shift-`, `alt-`, `super-`, and chords are space-separated. Zed keeps `settings.json` and `keymap.json` in `%APPDATA%\Zed` on Windows (seen on this machine). Names only: no Zed code is copied.

- [x] **Step 2: Run them to make sure they fail.**
- [x] **Step 3: Implement.** Both tables are `const` slices in `zed.rs`. VS Code commands edoctsur doesn't have yet are still written: `keybindings.json` ignores unknown commands, and they start working when the command lands.
- [x] **Step 4: Run the tests, then the gates.**
- [ ] **Step 5: Commit.** `git commit -m "feat(import): Zed settings and keymap"`

---

### Task 3: Extensions from Open VSX

**Files:**
- Create: `crates/import/src/openvsx.rs`
- Modify: `crates/import/Cargo.toml` (`ureq = "3"`, `zip = "8"`, default features off where that drops unused codecs; keep `deflate`), `crates/extensions/src/lib.rs`

**Interfaces:**
- Produces:
  - In `edoctsur-extensions`: `pub const BUILTIN_COVERED: &[(&str, &str)]`, extension id → the built-in that covers it: `rust-lang.rust-analyzer` → "rust-analyzer", `llvm-vs-code-extensions.vscode-clangd` → "clangd", `golang.go` → "gopls", `detachhead.basedpyright` → "basedpyright", `ms-vscode.powershell` → "PowerShellEditorServices". The future extension host uses the same list to skip activation.
  - `pub enum ExtAction { Install, Covered(&'static str), MicrosoftOnly(Option<&'static str>) }`
  - `pub fn classify(id: &str) -> ExtAction`. Microsoft-only (id or prefix → replacement):
    - `ms-python.vscode-pylance` → "basedpyright (built in)"
    - `ms-vscode.cpptools`, `ms-vscode.cpptools-extension-pack` → "clangd (built in)"
    - `ms-vscode-remote.`*, `ms-vscode.remote-`*, `ms-vsliveshare.`*, `github.copilot`*, `ms-vscode.vscode-settings-sync` → none
  - `pub fn installed(ext_dir: &Path, id: &str) -> bool`: a folder `<id>-<version>[-<platform>]` with a `package.json` exists
  - `pub fn install(id: &str, ext_dir: &Path, fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Result<String, String>`: returns the installed version. `fetch` is an HTTP GET; the real one (`pub fn http_get`) uses `ureq` with a 30 s timeout and a generic User-Agent ("edoctsur").
- Consumes: `user_extensions_dir()` (edoctsur-extensions).

- Open VSX facts (checked live):
  - `GET https://open-vsx.org/api/{namespace}/{name}` → 200 JSON with `version`, `targetPlatform` (`"universal"` here) and `files.download` (the `.vsix` URL). Namespaces match case-insensitively.
  - `GET https://open-vsx.org/api/{namespace}/{name}/win32-x64` → 200 with `targetPlatform: "win32-x64"` and that build's `files.download` when a Windows build exists; **404** for a universal-only extension. So: try `win32-x64` first, and on 404 fall back to the plain URL.
  - An unknown extension → 404 on the plain URL (don't rely on the body).
- [x] **Step 1: Write the failing tests** (a fake `fetch` serving canned JSON and a `.vsix` built in the test with `zip`).
  - `classify_table`: each row above, plus `redhat.java` → `Install`.
  - `installs_into_versioned_folder`: the `.vsix` has `extension/package.json`, `extension/themes/t.json` and `[Content_Types].xml` → `<ext_dir>/a.b-1.2.3/package.json` and `themes/t.json` exist, `[Content_Types].xml` isn't copied, and `installed(ext_dir, "a.b")` is true.
  - `platform_build_preferred`: when the `win32-x64` metadata answers, its download is used and the folder is `a.b-1.2.3-win32-x64`; when it is 404, the plain metadata's download is used and the folder is `a.b-1.2.3`.
  - `zip_slip_refused`: an entry `extension/../../evil.txt` (and one with an absolute path) → `Err`, nothing outside `ext_dir` is written, and no `a.b-*` folder is left.
  - `not_on_open_vsx`: a 404 from `fetch` → `Err("Not found on Open VSX.")` and nothing written.
  - `failed_download_leaves_nothing`: `fetch` fails on the `.vsix` → `Err`, and `ext_dir` has no new entries (the temp folder is removed).
- [x] **Step 2: Run them to make sure they fail.**
- [x] **Step 3: Implement.** Extract `extension/` entries into `<ext_dir>/.import-<id>`, then rename that folder to its final name. Check every entry with `ZipFile::enclosed_name` and refuse the archive if any entry fails.
  - *shortcut: `extensionDependencies` and `extensionPack` are not resolved; the source's list already holds the extensions the user had installed. The Open VSX install in the extension-host plan adds resolution.*
- [x] **Step 4: Run the tests, then the gates.**
- [ ] **Step 5: Commit.** `git commit -m "feat(import): install extensions from Open VSX"`

---

### Task 4: Commands, first-run offer, applying and the report

**Files:**
- Create: `crates/workbench/src/import.rs`
- Modify: `crates/workbench/src/{quick_input,commands,app,lib}.rs`, `crates/workbench/Cargo.toml` (`edoctsur-import`)

**Interfaces:**
- Consumes: Tasks 1–3; `Workbench::edit_user_file_with`, `UserFile`, `json_edit::{set_property, detect_format, Seg}`, `user_dir_override` (all in the workbench already).
- Produces:
  - `pub(crate) fn open_pick(&mut self, placeholder: &str, items: Vec<QuickItem>, window: &mut Window, cx: &mut Context<Self>)` in `quick_input.rs`: a quick input over a fixed list, filtered with the existing command filter, whose items carry `QuickAction::Run(command id)`.
  - Commands (category "Preferences"): `edoctsur.importSettings` "Import Settings from Another Editor...", and one per source: `edoctsur.importSettings.vscode`, `.vscodium`, `.cursor`, `.windsurf`, `.codeOss`, `.zed`, titled "Import Settings from {name}".
  - `pub(crate) fn apply_import(&mut self, source: Source, import: Import, window: &mut Window, cx: &mut Context<Self>)`

- [x] **Step 1: Write the failing tests** (gpui `TestAppContext`, `user_dir_override` on a temp dir, fake sources in another temp dir; the extension step uses a fake `fetch`).
  - `picker_lists_found_sources`: "Import Settings from Another Editor..." opens a pick list with one item per found source, its User folder as the description. With none found, it shows "No editors to import from were found." and nothing else.
  - `settings_merge`: edoctsur `{ // mine\n "editor.fontSize": 12, "files.autoSave": "off" }` + source `{"editor.fontSize": 15, "editor.tabSize": 2}` → fontSize 15, tabSize 2, autoSave still "off", the comment kept.
  - `keybindings_append_without_duplicates`: importing the same source twice leaves each entry once.
  - `snippets_copied_not_overwritten`: a new file is copied; an existing one keeps its bytes and gets a `Skipped` line.
  - `dirty_keybindings_refused`: `keybindings.json` open with unsaved edits → the buffer is unchanged and the report has a `Failed` line with B1's "Unable to write because the keybindings configuration file has unsaved changes. Please save it first and then try again."
  - `invalid_settings_not_written`: edoctsur's `settings.json` doesn't parse → its bytes are unchanged and the report has a `Failed` line.
  - `source_untouched_after_import`: a whole import, extensions included, leaves the source's files byte-for-byte and time-for-time the same.
  - `report_tab`: after the import (extensions done), an untitled Markdown tab opens with a heading "Import from {name}" and sections "Imported", "Skipped", "Not available", "Failed", each listing its lines (empty sections are left out). The last line says "Restart edoctsur to load newly installed extensions." when any extension was installed.
  - `first_run_offer`: with no edoctsur User folder and one found source, startup opens the pick list with the sources plus "Don't Import". Choosing either creates the User folder, so the next start doesn't ask. With a User folder already there, startup asks nothing.
- [x] **Step 2: Run them to make sure they fail.**
- [x] **Step 3: Implement.**
  - Settings: one `edit_user_file_with(UserFile::Settings, …)` call whose transform applies every key with `set_property`, so there is one write and one undo step.
  - Keybindings: one `edit_user_file_with(UserFile::Keybindings, …)` call that appends with `Seg::Index(-1)`.
  - Snippets: copy into `<user dir>/snippets/` (created if missing).
  - Extensions: `classify` each, skip `installed` ones, run `install` for the rest on a background thread (`cx.background_spawn`), one at a time, and open the report when all are done. While an import runs, the import commands show "An import is already running." and do nothing.
- [x] **Step 4: Run the tests, then the gates.**
- [ ] **Step 5: Commit.** `git commit -m "feat(workbench): import settings from VS Code-family editors and Zed"`

---

### Task 5: Acceptance on real profiles (Claude runs this)

**Files:** Create `docs/look/workbench-b2-importers.md`.

- [ ] **Step 1: Copy, don't point.** Copy the owner's VS Code User folder (without `globalStorage`, `workspaceStorage` and `History`), `.vscode/extensions/extensions.json`, and the Zed folder's `settings.json`/`keymap.json` into a scratch `APPDATA`/`USERPROFILE` pair. Launch the release build with that environment. Nothing reads or writes the owner's real folders.
- [ ] **Step 2: Import from VS Code.**
  - The resulting `settings.json` has every key of the source with the same values (compare parsed JSON).
  - `keybindings.json` has every source entry.
  - Every extension is either installed, or in the report with a reason. For each "Not found on Open VSX", check by hand on open-vsx.org that it really isn't there.
  - Restart: themes and icon themes from installed extensions (Material Icon Theme, if listed) load.
- [ ] **Step 3: Import from Zed.** Every key of the Zed settings is either mapped (per the table) or in the report.
- [ ] **Step 4: Check the copies of the sources are byte-for-byte unchanged.**
- [ ] **Step 5: Fix what's wrong.** Re-run the gates and commit each fix.
- [ ] **Step 6: Write `docs/look/workbench-b2-importers.md`:** the gates, what was checked, what was fixed, and what is left. Describe the profiles generically (counts, not names); no owner data goes in the repo.
