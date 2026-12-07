# Workbench B1: Settings UI and Keyboard Shortcuts UI Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add VS Code's Settings editor and Keyboard Shortcuts editor to edoctsur. Both edit the same `settings.json` and `keybindings.json` files the JSON commands already open.

**Architecture:**
- A JSON edit module changes one property of a JSONC file the way Code-OSS's `jsonEdit.setProperty` does. It keeps comments and the formatting of everything else.
- The Settings editor reads a schema generated from Code-OSS. It shows only the settings edoctsur honours, laid out in VS Code's table of contents, and writes through the JSON edit module.
- The Keyboard Shortcuts editor shows the effective keymap: the defaults plus the user's `keybindings.json`. It edits that file with Code-OSS's rules.
- Both editors are new tab kinds in the editor area. The existing file watcher (`reload.rs`) applies every write, so the editors never set globals themselves.

**Tech Stack:** Rust 2024, gpui (rev ce8287d), `jsonc-parser` 0.34 and `serde_json` (already dependencies). Golden generators run in Node against the pinned Code-OSS build in `.cache/code-oss`.

**Spec:** `docs/superpowers/specs/2026-12-06-edoctsur-design.md` (Build order, Workbench step: "settings and keybindings (files and UIs)").

## Global Constraints

Copied verbatim from the spec:
- "Settings and keybindings use VS Code's file formats and key names (JSONC `settings.json`, `keybindings.json`), so the owner can copy theirs over. Unknown keys are ignored."
- "**Code-OSS logic is a reference, not a source.** *(Owner's decision.)* Behaviour-critical parts are written fresh in Rust ... Each is checked by golden tests: the Code-OSS implementation runs in Node on recorded inputs, and the Rust output must match. TypeScript is never translated line by line."
- "**The repository ships a fresh, default-configured editor.** No personal settings, keybindings or extension lists are committed."

Project rules:
- No new crates. `jsonc-parser`, `serde_json` and gpui cover everything.
- Code-OSS strings, CSS values and colour keys may be used as data. List every new data source in `assets/NOTICE.md` under "Other Code-OSS data (MIT)".
- Don't copy code from Zed, Lapce or Helix, or from gpui's examples.
- No machine-specific paths or user names in committed files.
- Every user-visible string below is Code-OSS's exact text. Don't paraphrase.
- Gates for every task:
  - `cargo test --workspace --offline`
  - `cargo clippy --workspace --all-targets --offline -- -D warnings`

## Review Focus

1. **Unsaved `settings.json` or `keybindings.json` open in a tab while the UI writes.** The two files differ in Code-OSS:
   - `settings.json`: the Settings editor writes with `handleDirtyFile: "save"`. The edit goes into the open buffer as one undoable change, and the buffer is then saved. *Test in Task 5.*
   - `keybindings.json`: the write is refused with "Unable to write because the keybindings configuration file has unsaved changes. Please save it first and then try again." Nothing changes. *Test in Task 8.*
   - Writing the disk file under a dirty buffer would lose the user's typing, so neither path may do that.
2. **A `settings.json` that doesn't parse** (a missing comma, say). The UI must not write. It shows "Unable to write into user settings. Please open the user settings to correct errors/warnings in it and try again." and leaves the file byte-for-byte unchanged. Same for `keybindings.json`, with "Error '{0}' while editing the keybinding. Please open 'keybindings.json' file and check for errors." *Tests in Task 5 and Task 8.*
3. **The file changes on disk while an editor is open.** It changed outside, or the other UI wrote it. The values shown follow the file. A text box that has focus keeps what the user is typing. *Test in Task 5.*
4. **No `keybindings.json` and no `settings.json` yet** (first run). The first write creates the file from `INITIAL_KEYBINDINGS_JSON` or `INITIAL_SETTINGS_JSON` (`crates/workbench/src/keybindings.rs:10-13`) and then edits it. Golden case `kbAppendEmpty` fixes the expected text. *Tests in Task 5 and Task 8.*
5. **Defining a chord, or a key another command already uses.**
   - Ctrl+K then Ctrl+X records "ctrl+k ctrl+x" and shows "Ctrl+K" and "Ctrl+X" with "chord to" between them.
   - A key already bound shows "1 existing command has this keybinding" or "{0} existing commands have this keybinding".
   - *Test in Task 8.*

---

## File map

| File | Task | Responsibility |
|---|---|---|
| `crates/workbench/src/json_edit.rs` | 1 | Set or remove one property of a JSONC text, with Code-OSS output |
| `tools/golden/json-edit.mjs`, `crates/workbench/tests/golden/json_edit.json`, `crates/workbench/tests/json_edit_golden.rs` | 1 | Golden cases |
| `tools/golden/settings-schema.mjs`, `assets/settings/schema.json`, `crates/workbench/tests/golden/settings_search.json` | 2 | Generated schema, table of contents, search goldens |
| `crates/workbench/src/settings_schema.rs` | 2 | Loads the schema; supported-key list |
| `crates/workbench/src/controls.rs` | 3 | Checkbox and `SelectBox` (dropdown) |
| `crates/workbench/src/context_menu.rs` | 3 | Pop-up menu at a point, shared by both editors and the Manage gear |
| `crates/workbench/src/settings_editor/{mod,search,render}.rs` | 4, 5 | Settings editor |
| `crates/workbench/src/keybinding_rows.rs` | 6 | Effective keymap rows; labels for the palette and menus |
| `crates/workbench/src/keybindings_editor/{mod,search,render,define}.rs` | 7, 8 | Keyboard Shortcuts editor |
| `crates/workbench/src/editor_area/{mod,tabs}.rs` | 4, 7 | `TabContent::Settings`, `TabContent::Keybindings` |
| `crates/workbench/src/{commands,keymap,title_bar,activity_bar,app}.rs` | 4, 7, 9 | Commands, keys, menus, Manage menu |

---

### Task 1: JSON edit with Code-OSS output

**Files:**
- Create: `crates/workbench/src/json_edit.rs`, `crates/workbench/tests/json_edit_golden.rs`
- Already committed (Claude ran them; agy can't run Code-OSS): `tools/golden/json-edit.mjs` and its output `crates/workbench/tests/golden/json_edit.json`, 35 cases
- Modify: `crates/workbench/src/lib.rs` (`pub mod json_edit;`)

**Interfaces:**
- Produces:
  - `pub enum Seg<'a> { Key(&'a str), Index(i64) }`. `Index(-1)` appends to an array.
  - `#[derive(Clone, Copy, Debug, PartialEq)] pub struct JsonFormat { pub tab_size: u32, pub insert_spaces: bool, pub eol: &'static str }`
  - `pub fn detect_format(text: &str) -> JsonFormat`
  - `pub fn set_property(text: &str, path: &[Seg], value: Option<&serde_json::Value>, fmt: JsonFormat) -> Result<String, String>`. `None` removes the property or element. `Err` comes back when the text doesn't parse as JSONC, or when the path's parent has the wrong type.

- [ ] **Step 1: Read the fixtures.** `crates/workbench/tests/golden/json_edit.json` is an array of `{ name, text, path, value, remove, tabSize, insertSpaces, eol, expected }`. `path` items are strings (keys) or numbers (indexes; -1 appends). `remove: true` means remove. The quirks below come from Code-OSS, and the golden pins them:
  - `commentOnly`: a new property goes before a comment-only body: `{\n    "a": 1\n    // note\n}`.
  - `trailingComma`: an existing trailing comma stays.
  - `kbRemoveOnly`: removing the only element gives `[]`.
  - `kbAppendAfterComment`: the new element goes after the last element, before the trailing comment.
  - `tabs`: with `insertSpaces: false` the new property is indented with a tab.

- [ ] **Step 2: Write the failing test `json_edit_golden` in `crates/workbench/tests/json_edit_golden.rs`.**
  - For every case, assert `set_property(text, path, value, fmt) == Ok(expected)` byte for byte, with `fmt` taken from the case.
  - Add unit tests in `json_edit.rs`:
    - `detect_format_reads_indentation`:
      - `"{\n\t\"a\": 1\n}"` → tabs;
      - `"{\n  \"a\": 1\n}"` → 2 spaces;
      - `"{\n}"` → 4 spaces, "\n";
      - `"{\r\n}"` → "\r\n".
    - `invalid_json_is_an_error`: `{ "a": 1 "b": 2 }` → `Err`.
    - `array_root_for_key_is_an_error`: `[]` with path `[Key("a")]` → `Err`.

- [ ] **Step 3: Run it to make sure it fails.** Run `cargo test -p edoctsur-workbench --offline --test json_edit_golden`. Expected: it fails to compile because the module is missing.

- [ ] **Step 4: Implement `json_edit.rs`.**
  - Write it fresh from the cases; agy cannot read Code-OSS's TypeScript.
  - Parse with `jsonc-parser` (enable its `cst` feature only if you use it) to find the property or element and its byte range. Then splice text.
  - What the cases pin:
    - An inserted value is pretty-printed at the parent's depth, using `fmt`.
    - A new property goes after the last one, with a comma on the previous line.
    - Removing a property removes its line and the comma that separates it.
    - Comments and the formatting of untouched lines stay as they were.
  - `detect_format` looks at the first line that starts with whitespace followed by a non-whitespace character:
    - a tab gives `insert_spaces: false, tab_size: 4`;
    - n spaces give `insert_spaces: true, tab_size: n`;
    - no such line gives 4 spaces;
    - `eol` is "\r\n" if the text contains "\r\n", else "\n".

- [ ] **Step 5: Run the gates.** Expected: the golden test passes, and both gates are clean.

- [ ] **Step 6: Commit.** `git commit -m "feat(workbench): JSON edit with Code-OSS output"`

---

### Task 2: Settings schema from Code-OSS

**Files:**
- Create: `crates/workbench/src/settings_schema.rs`
- Already committed (Claude ran it): `tools/golden/settings-schema.mjs`, and its outputs `assets/settings/schema.json` and `crates/workbench/tests/golden/settings_search.json`
- Modify:
  - `crates/workbench/src/settings.rs`: add `pub const SUPPORTED_SETTINGS: &[&str]`, and fix the search debounce key.
  - `crates/workbench/src/lib.rs`
  - `assets/NOTICE.md`

**Interfaces:**
- Produces:
  - `SettingDef`:
    ```rust
    pub struct SettingDef {
        pub key: String,
        pub category: String,
        pub label: String,
        pub description: String,
        pub markdown: bool,
        pub default: serde_json::Value,
        pub control: Control,
        pub order: usize,
    }
    ```
  - `Control`:
    ```rust
    pub enum Control {
        Bool,
        Number { integer: bool, min: Option<f64>, max: Option<f64> },
        Text,
        Enum { values: Vec<serde_json::Value>, descriptions: Vec<String>, markdown: bool },
        ColorTheme,
        IconTheme,
        Complex,
    }
    ```
  - `pub struct TocNode { pub id: String, pub label: String, pub children: Vec<TocNode>, pub settings: Vec<String> }`
  - `pub struct Schema { pub settings: Vec<SettingDef>, pub toc: Vec<TocNode>, pub commonly_used: Vec<String> }`
  - `pub fn schema() -> &'static Schema`: `OnceLock`, parsed from `include_str!("../../../assets/settings/schema.json")`.
  - `pub fn def(key: &str) -> Option<&'static SettingDef>`

**The settings shown (B1).** These are exactly the keys `settings.rs` reads today:
- `editor.fontFamily`, `editor.fontSize`, `editor.lineHeight`, `editor.fontLigatures`
- `editor.wordSeparators`
- `editor.quickSuggestions`, `editor.quickSuggestionsDelay`, `editor.acceptSuggestionOnEnter`
- `editor.hover.delay`
- `editor.find.loop`, `editor.find.seedSearchStringFromSelection`
- `editor.semanticHighlighting.enabled`, `editor.formatOnSave`
- `files.participants.timeout`, `files.exclude`
- `workbench.colorTheme`, `workbench.iconTheme`, `workbench.commandPalette.history`
- `search.exclude`, `search.useIgnoreFiles`, `search.smartCase`, `search.searchOnType`, `search.searchOnTypeDebouncePeriod`, `search.maxResults`

Showing settings edoctsur ignores would mislead; the list grows as features land.

**Bug fix in this task:**
- `settings.rs` reads `search.searchOnTypeDebounce`, but Code-OSS's key is `search.searchOnTypeDebouncePeriod`. Rename the key read in `settings.rs`.
- Test: `search_settings_from_json(&json!({"search.searchOnTypeDebouncePeriod": 500}))` gives a debounce of 500 ms.

- [ ] **Step 1: Read `assets/settings/schema.json`.** Its shape:
  - `settings`: `[{ key, category, label, description, markdown, default, control, order }]`
  - `control` is `{kind: "bool"}`, `{kind: "number", integer, min, max}` (min and max may be null), `{kind: "text"}`, `{kind: "enum", values, descriptions, markdown}`, `{kind: "colorTheme"}`, `{kind: "iconTheme"}` or `{kind: "complex"}`.
  - Enum values may be non-strings: `editor.semanticHighlighting.enabled` has `[true, false, "configuredByTheme"]`.
  - `toc`: `[{ id, label, children, settings }]`. A node's own `settings` come before its children's. The three roots are "Text Editor", "Workbench" and "Features" ("Features" › "Search" holds `search.*`).
  - `commonlyUsed`: `["editor.fontSize", "editor.formatOnSave", "editor.fontFamily", "files.exclude", "workbench.colorTheme"]`
  - `order`: the position in a depth-first walk of `toc`.
  - Deserialize it with serde (`#[serde(tag = "kind", rename_all = "camelCase")]` on `Control`).

- [ ] **Step 2: Write the failing tests in `settings_schema.rs`.**
  - `schema_keys_match_supported`: schema keys, sorted, equal `settings::SUPPORTED_SETTINGS`, sorted.
  - `font_size_def`: `def("editor.fontSize")` has label "Font Size", category "Editor", default 14, and `Number { integer: false, min: Some(6.0), max: Some(100.0) }`.
  - `toc_has_text_editor_font`: the table of contents contains "Text Editor" › "Font", and that node lists `editor.fontFamily`, `editor.fontLigatures` and `editor.fontSize`.
  - `hover_delay_label`: `def("editor.hover.delay")` has category "Editor › Hover" and label "Delay".
  - `commonly_used_starts_with_font_size`.

- [ ] **Step 3: Run them and make sure they fail.**

- [ ] **Step 4: Implement `settings_schema.rs` and `SUPPORTED_SETTINGS`.** `SUPPORTED_SETTINGS` has the same 24 keys as `KEYS` in `tools/golden/settings-schema.mjs`. Add a NOTICE line: "Settings schema strings, labels and table of contents (`assets/settings/schema.json`) generated from Code-OSS".

- [ ] **Step 5: Run the gates.**

- [ ] **Step 6: Commit.** `git commit -m "feat(workbench): settings schema generated from Code-OSS"`

---

### Task 3: Checkbox, select box and context menu

**Files:**
- Create: `crates/workbench/src/controls.rs`, `crates/workbench/src/context_menu.rs`
- Modify:
  - `crates/workbench/src/app.rs`: render the menu overlay and close it on outside click.
  - `crates/workbench/src/lib.rs`

**Interfaces:**
- `controls.rs`:
  - `pub fn checkbox(id: impl Into<ElementId>, checked: bool, cx: &App) -> Stateful<Div>`.
    - It is 18×18 logical px and rounded 3 px, with colours `checkbox.background`, `checkbox.border` and `checkbox.foreground`.
    - When checked it shows the "check" codicon. The caller attaches `on_click`.
  - `pub struct SelectBox`, a gpui `Entity`:
    - `SelectBox::new(options: Vec<SelectOption>, selected: usize, cx) -> Self`
    - `pub struct SelectOption { pub label: String, pub description: String }`
    - `set_selected(usize)` and `selected() -> usize`
    - emits `SelectBoxEvent::Changed(usize)`
- `context_menu.rs`:
  - `pub enum MenuEntry { Action { label: String, keys: Option<String>, enabled: bool, run: Rc<dyn Fn(&mut Workbench, &mut Window, &mut Context<Workbench>)> }, Separator }`
  - `pub struct ContextMenu { pub at: Point<Pixels>, pub entries: Vec<MenuEntry>, pub above: bool }`
  - On `Workbench`: `pub(crate) fn show_context_menu(&mut self, menu: ContextMenu, cx)`.
  - The menu looks like the title-bar menus (`render_menu` in `title_bar.rs`):
    - colours `menu.*`;
    - 26 px rows, 26 px side padding, a 1 px separator with 4 px margins;
    - shortcut text at 0.8 opacity, rounded 5 px.
  - `above: true` opens upward, for the Manage gear.

- [ ] **Step 1: Write the failing tests.**
  - `select_box_keyboard`:
    - focus, then Enter opens; Down Down Enter selects index 2 and emits `Changed(2)`;
    - Escape closes without changing anything.
  - `select_box_click_option`: clicking option 1 selects it.
  - `context_menu_runs_action_and_closes`: clicking an entry runs it once; the menu closes, and closes on an outside click too; a disabled entry doesn't run.

- [ ] **Step 2: Run them and make sure they fail.**

- [ ] **Step 3: Implement.** The select box follows VS Code's settings dropdown (Code-OSS `settingsWidgets.css` and `settingsEditor2.css`, given to you as data).
  - Closed: a box with colours `dropdown.background`, `dropdown.border` and `dropdown.foreground`, and the "chevron-down" codicon on the right.
  - Open: a list under the box with background `dropdown.listBackground` and the selected row in `list.activeSelectionBackground`.
  - Under the list, the hovered or selected option's `description` (enum descriptions), when it isn't empty.

- [ ] **Step 4: Run the gates.**

- [ ] **Step 5: Commit.** `git commit -m "feat(workbench): checkbox, select box, context menu"`

---

### Task 4: Settings editor (view and search)

**Files:**
- Create: `crates/workbench/src/settings_editor/mod.rs` (state, search), `settings_editor/search.rs`, `settings_editor/render.rs`
- Modify:
  - `editor_area/mod.rs`, `editor_area/tabs.rs`: `TabContent::Settings(Entity<SettingsEditor>)`, one tab at most, with title "Settings".
  - `commands.rs`, `keymap.rs`, `app.rs` (`dispatch_command`)
  - `reload.rs`: notify the open editor after a settings reload.

**Interfaces:**
- Consumes: `settings_schema::{schema, def, SettingDef, Control, TocNode}` (Task 2), `controls` (Task 3), `TextInput` (`text_input.rs`), `settings::load_user_settings_json()`.
- Produces:
  - `pub struct SettingsEditor`, which owns:
    - `query: Entity<TextInput>`
    - `user: serde_json::Map<String, Value>`
    - the scroll handle and the selected table-of-contents node
  - `SettingsEditor::new(window, cx)`
  - `pub fn set_user_values(&mut self, user: Map<String, Value>, cx)`
  - `pub fn search(&mut self, query: &str, cx)`
  - `pub fn visible_keys(&self) -> Vec<&'static str>`
  - `pub(crate) fn search_settings(query: &str) -> Vec<&'static str>` in `search.rs`
  - `pub(crate) fn setting_matches(query: &str, def: &SettingDef) -> (u32, u32)` (match type and key match score) in `search.rs`
- Commands:
  - `workbench.action.openSettings`: title "Settings", key `ctrl-,`. Opens the Settings editor, or focuses it if it's already open.
  - `workbench.action.openSettings2`: title "Open Settings (UI)", category "Preferences". Same action. Shown in the palette.

- [ ] **Step 1: Write the failing tests.**
  - `setting_matches_golden`: every record in `settings_search.json` gives the same `(matchType, keyMatchScore)`.
  - `search_filters_and_orders`:
    - `search_settings("font size")` starts with `editor.fontSize`;
    - `"xyz"` is empty;
    - `"@modified"` returns only keys in `user`;
    - `"@id:editor.find.loop"` returns exactly that key.
  - `open_settings_twice_reuses_tab`: Ctrl+, twice leaves exactly one Settings tab.
  - `toc_click_scrolls_to_group`: clicking "Find" in the table of contents makes the first visible setting `editor.find.loop` or `editor.find.seedSearchStringFromSelection` (table-of-contents order).
  - `count_text`: `"font"` gives "N Settings Found"; one result gives "1 Setting Found"; none gives "No Settings Found".

- [ ] **Step 2: Run them and make sure they fail.**

- [ ] **Step 3: Implement.** Layout and strings follow Code-OSS, using `settingsEditor2.css` values as data.
  - **Header:**
    - a search box with the placeholder "Search settings";
    - the result count, right-aligned inside the box, while searching;
    - under it a target bar with the single tab "User" (workspace settings are not supported yet);
    - at the far right of the editor title row, the "Open Settings (JSON)" action (`go-to-file` codicon), which runs `workbench.action.openSettingsJson`.
  - **Body:**
    - the table-of-contents tree on the left: "Commonly Used" first, then `schema().toc`;
    - the settings list on the right, in groups with headers.
  - **Hiding the table of contents:** in Code-OSS it hides when the editor is narrower than a threshold. Find that value in `settingsEditor2.css` or the strings and use it.
  - **Setting item:**
    - the category in normal weight, then the label in bold (for example "Editor: **Font Size**");
    - the description under it, rendered with `markdown.rs` when `markdown`. `#key#` links show as that setting's "Category: Label" in link colour; a click reveals the setting.
    - the control under the description:
      - `Bool`: the checkbox, with the description to its right on the same line;
      - `Number`/`Text`: `TextInput`;
      - `Enum`/`ColorTheme`/`IconTheme`: `SelectBox`. Theme options come from the loaded theme contributions; the icon theme also gets a "None" (`null`) option;
      - `Complex`: the link "Edit in settings.json".
    - **Modified indicator:** a 2 px bar on the left in `settings.modifiedItemIndicator` when the key is in `user`.
  - **Search:** `search.rs` reproduces `SettingMatches` from the golden, fresh.
    - The golden's `matchTypes` gives the bit values (`AllWordsInSettingsLabel` 128, `ContiguousQueryInSettingId` 64, `ContiguousWordsInSettingsLabel` 32, `NonContiguousWordsInSettingsLabel` 16, `DescriptionOrValueMatch` 8, `NonContiguousQueryInSettingId` 4, `ExactMatch` 256).
    - Word matching reuses `crates/editor/src/filters.rs`. Code-OSS calls `matchesWords(word, target, contiguous)` with both `true` and `false`. The palette's existing matcher is the `false` form. Add the `contiguous` form there as `pub fn matches_words(word, target, contiguous: bool)`, and keep `matches_words_or_substring` as it is.
    - The label words come from the key: replace `-`, `.` and `_` with spaces, split camelCase and letter-digit boundaries, lowercase. For example `editor.fontSize` gives "editor font size".
    - Keep a match when `matchType & topKeyMatchType != 0`, or it has `DescriptionOrValueMatch`, or it is `ExactMatch`. `topKeyMatchType` is the highest key match type among all matches.
    - Sort by `matchType` descending. For the two word-label types, then by `keyMatchScore` descending. Then by `order`.
    - A query equal to a key (ignoring case) is `ExactMatch`.
    - `@modified` and `@id:` are handled before matching.
    - Debounce input by 200 ms (`searchDelayer`). While searching, the list is flat with no group headers.

- [ ] **Step 4: Run the gates.**

- [ ] **Step 5: Commit.** `git commit -m "feat(workbench): Settings editor view and search"`

---

### Task 5: Settings editor writes

**Files:**
- Modify: `settings_editor/mod.rs`, `settings_editor/render.rs`, `app.rs` (a write helper shared with Task 8)

**Interfaces:**
- Consumes: `json_edit::{set_property, detect_format, Seg}` (Task 1), `context_menu` (Task 3).
- Produces:
  - `pub(crate) enum UserFile { Settings, Keybindings }`
  - `pub(crate) fn edit_user_file(&mut self, file: UserFile, path: &[Seg], value: Option<&Value>, window, cx) -> Result<(), String>` on `Workbench`. Steps:
    - if the file is open in a tab with unsaved changes: for `Keybindings`, return the Code-OSS dirty-file error (Task 8); for `Settings`, edit that buffer;
    - a missing file starts as `INITIAL_SETTINGS_JSON` or `INITIAL_KEYBINDINGS_JSON`;
    - apply `set_property`;
    - if open: replace the buffer text as one undoable edit and save the tab; else `save_atomic`.
  - `pub(crate) fn validate(def: &SettingDef, text: &str) -> Result<Value, String>` in `settings_editor/mod.rs`.

- [ ] **Step 1: Write the failing tests.**
  - `toggle_bool_writes_file`: clicking `editor.find.loop` (default true) writes `"editor.find.loop": false`. Clicking again removes the key, because a value equal to the default is removed (Code-OSS `updateChangedSetting`).
  - `number_validation`:
    - "abc" → "Value must be a number.";
    - "1.5" for an integer → "Value must be an integer.";
    - "2" with min 6 → "Value must be greater than or equal to 6.";
    - "200" with max 100 → "Value must be less than or equal to 100.";
    - an invalid value is not written.
  - `text_debounce`: typing "16" into Font Size writes once, 1000 ms after the last key (`SETTING_UPDATE_SLOW_DEBOUNCE`). A bool or enum writes after 200 ms (`SETTING_UPDATE_FAST_DEBOUNCE`).
  - `pending_write_flushes`: a pending write for one key is written at once when another key changes (Code-OSS does this) and when the Settings tab closes.
  - `invalid_settings_json_is_not_touched`: with `{ "a": 1 "b": 2 }` on disk, a toggle leaves the bytes unchanged and shows "Unable to write into user settings. Please open the user settings to correct errors/warnings in it and try again." through the existing error path (`EditorArea::show_error`).
  - `dirty_open_settings_json_is_edited_in_buffer`: `settings.json` is open in a tab with an unsaved comment. A toggle keeps the comment, and the file on disk then holds both.
  - `missing_settings_json_is_created`.
  - `reload_updates_values_but_keeps_focused_input`: writing the file outside changes the shown checkbox. A focused Font Size box with "1" typed keeps "1".
  - `gear_menu`: "Reset Setting" removes the key; "Copy Setting ID" copies `editor.fontSize`; "Copy Setting as JSON" copies `"editor.fontSize": 16` (Code-OSS: `\`"${key}": ${JSON.stringify(value, undefined, "  ")}\``).
  - `edit_in_settings_json`: on `files.exclude`, when the key is absent, writes its default and opens `settings.json` with the cursor on the key's line.

- [ ] **Step 2: Run them and make sure they fail.**

- [ ] **Step 3: Implement.**
  - Validation strings, verbatim from Code-OSS `preferencesValidation`:
    - "Value must be a number."
    - "Value must be an integer."
    - "Value must be greater than or equal to {0}."
    - "Value must be less than or equal to {0}."
  - Show them under the input, styled with `inputValidation.errorBackground` and `inputValidation.errorBorder`.
  - The gear ("More Actions...", `gear` codicon) shows when the item is hovered or focused, left of the label row. It opens the context menu with "Reset Setting", "Copy Setting ID" and "Copy Setting as JSON".

- [ ] **Step 4: Run the gates.**

- [ ] **Step 5: Commit.** `git commit -m "feat(workbench): Settings editor writes settings.json"`

---

### Task 6: Effective keybinding rows; palette and menu labels follow the user's keymap

**Files:**
- Create: `crates/workbench/src/keybinding_rows.rs`
- Modify:
  - `keybindings.rs`: `UserBinding` gains `pub when_text: Option<String>`, the raw `when` string.
  - `quick_input.rs`: the commands provider's keybinding chips.
  - `title_bar.rs`: `shortcut_text`.
  - `lib.rs`

**Interfaces:**
- Produces:
  - `pub enum Source { System, User }` with labels "System" and "User" (Code-OSS `SOURCE_SYSTEM`/`SOURCE_USER`).
  - `KeybindingRow`:
    ```rust
    pub struct KeybindingRow {
        pub command: String,
        pub label: Option<String>,
        pub keys: Option<String>,
        pub when: Option<String>,
        pub source: Source,
    }
    ```
    - `label` is "Category: Title", or the title alone.
    - `keys` is in edoctsur's keystroke form ("ctrl-shift-p", chords space-separated).
  - `pub fn rows_by_precedence(keymap: &Keymap) -> Vec<KeybindingRow>`, highest first.
  - `pub fn rows_sorted(keymap: &Keymap) -> Vec<KeybindingRow>`
  - `pub fn effective_keys(keymap: &Keymap, command: &str) -> Option<String>`
  - `pub fn user_settings_label(keys: &str) -> String`: VS Code form, "ctrl+shift+p" and "ctrl+k ctrl+s".

- [ ] **Step 1: Write the failing tests.**
  - `rows_include_unbound_commands`: every `COMMANDS` entry appears; unbound ones have `keys: None`.
  - `user_binding_first_and_removal_hides_default`:
    - with a user `{key:"ctrl+b", command:"workbench.action.togglePanel"}` plus `{key:"ctrl+j", command:"-workbench.action.togglePanel"}`, `effective_keys` is "ctrl-b";
    - the default ctrl+j row is gone;
    - the user row has `Source::User`.
  - `sorted_like_code_oss`. The order follows `compareKeybindingData`:
    - rows with keys before rows without;
    - rows with a label before rows without;
    - then label, with `localeCompare`: an `icu_collator` root collator with default options, set up like `compare_file_names` in `explorer/sort.rs` but without numeric ordering;
    - for the same command, user before system;
    - then command id.
  - `palette_chip_uses_user_key`: after rebinding, the palette shows the user's key for "View: Toggle Panel Visibility", and the View menu shows "Ctrl+B".

- [ ] **Step 2: Run them and make sure they fail.**

- [ ] **Step 3: Implement.**
  - Precedence: user entries in reverse file order, then defaults in reverse `KEYMAP` order. Last wins, as in VS Code.
  - Default rows removed by a `-command` entry are left out (matching key, or no key given).
  - A user entry whose command isn't in `COMMANDS` still gets a row, labelled with the id.

- [ ] **Step 4: Run the gates.**

- [ ] **Step 5: Commit.** `git commit -m "feat(workbench): effective keybinding rows; palette and menus show user keys"`

---

### Task 7: Keyboard Shortcuts editor (view and search)

**Files:**
- Create: `crates/workbench/src/keybindings_editor/mod.rs`, `search.rs`, `render.rs`
- Modify: `editor_area/*` (`TabContent::Keybindings`, tab title "Keyboard Shortcuts"), `commands.rs`, `keymap.rs`, `app.rs`, `reload.rs`

**Interfaces:**
- Consumes: `keybinding_rows` (Task 6), `TextInput`, `context_menu`.
- Produces:
  - `pub struct KeybindingsEditor` with:
    - `query: Entity<TextInput>`
    - `recording: bool`
    - `by_precedence: bool`
    - `rows: Vec<KeybindingRow>`
    - `selected: usize`
  - `pub(crate) fn filter_rows(rows: &[KeybindingRow], query: &str) -> Vec<usize>` in `search.rs`
- Command `workbench.action.openGlobalKeybindings`: title "Open Keyboard Shortcuts", category "Preferences", key `ctrl-k ctrl-s`. Opens the editor, or focuses it if it's already open.

- [ ] **Step 1: Write the failing tests.**
  - `filter_by_words`: "toggle panel" finds `workbench.action.togglePanel`; "togglePanel" finds it by id; "ctrl+j" finds it by key; "User" finds only user rows.
  - `quoted_query_is_exact_key`: `"ctrl+b"` (with the quotes) returns only rows whose key is exactly ctrl+b; "ctrl+b" without quotes also matches "ctrl+shift+b" rows.
  - `record_keys`:
    - Alt+K turns on recording; the placeholder becomes "Recording Keys. Press Escape to exit";
    - pressing Ctrl+B sets the query to `"ctrl+b"`;
    - Escape leaves recording.
  - `sort_by_precedence_toggle`: Alt+P switches between `rows_sorted` and `rows_by_precedence`.
  - `open_twice_reuses_tab`.
  - `file_change_refreshes_rows`.

- [ ] **Step 2: Run them and make sure they fail.**

- [ ] **Step 3: Implement.** The layout follows Code-OSS `keybindingsEditor.css` (given to you as data).
  - **Search box:**
    - placeholder "Type to search in keybindings";
    - inside, on the right, two toggles: "Record Keys" (`record-keys` codicon, Alt+K) and "Sort by Precedence (Highest first)" (`sort-precedence` codicon, Alt+P);
    - Ctrl+F focuses the search box.
  - **Table:**
    - columns, sized by weight: an actions column (fixed 40 px, weight 0), "Command" (0.3), "Keybinding" (0.2), "When" (0.35), "Source" (0.15);
    - a header row with the column titles.
  - **Command column:** the label, or the id when there's no label. The id shows as a tooltip on hover.
  - **Keybinding column:** key chips, as in the palette (`keybindingLabel.*` colours). For a chord, the two chips are separated by a space.
  - **When column:** the text, or "-" when empty (`noWhen` gives the tooltip "No when context").
  - **Source column:** "System" or "User".
  - **Actions column:** on a hovered or selected row, the "edit" codicon ("Change Keybinding") for bound rows and "add" ("Add Keybinding") for unbound ones.
  - **Row selection:** Up/Down move it, using list colours.
  - **Search:** `search.rs`.
    - A query in double quotes matches the key's user-settings label exactly.
    - Otherwise each space-separated word must match, ignoring case, as a substring of one of: the label, the command id, the when text, the source label, or the key in either label form ("Ctrl+Shift+P" or "ctrl+shift+p").
    - Order stays the row order.

- [ ] **Step 4: Run the gates.**

- [ ] **Step 5: Commit.** `git commit -m "feat(workbench): Keyboard Shortcuts editor view and search"`

---

### Task 8: Keyboard Shortcuts editor writes

**Files:**
- Create: `crates/workbench/src/keybindings_editor/define.rs`
- Modify: `keybindings_editor/mod.rs`, `render.rs`

**Interfaces:**
- Consumes: `Workbench::edit_user_file(UserFile::Keybindings, ..)` (Task 5), `user_settings_label` (Task 6).
- Produces:
  - `pub(crate) struct DefineWidget { keys: Vec<String>, existing: usize }`
  - `pub(crate) fn edit_ops(file_text: &str, row: &KeybindingRow, new_key: Option<&str>, new_when: Option<Option<&str>>, op: Op) -> Result<String, String>`
  - `pub(crate) enum Op { Define, Add, Remove, Reset, SetWhen }`
  - `edit_ops` is pure text → text, built on `json_edit::set_property`.

**Rules** (Code-OSS `keybindingEditing`, which the tests pin):
- **Define** (Change Keybinding):
  - if a user entry for this command and the same `when` exists, set its `key`;
  - else append `{ "key", "command", "when"? }`;
  - if the row is a system row with a key, also append `{ "key": <old>, "command": "-<command>" }`, plus its `when`, unless an equal entry is already there.
- **Add:** always append a new entry, even when a row for this command already has a key.
- **Remove:**
  - a system row appends the `-command` entry;
  - a user row deletes its entry.
- **Reset:** on a user row, deletes its entry and every `-<command>` entry.
- **SetWhen:** same as Define with the current key, setting `when`. An empty string removes `when`.

- [ ] **Step 1: Write the failing tests.**
  - `define_system_row_appends_and_removes_default`: Ctrl+J on Toggle Panel Visibility becomes Ctrl+B. The file becomes two entries:
    - `{key:"ctrl+b", command:"workbench.action.togglePanel"}`
    - `{key:"ctrl+j", command:"-workbench.action.togglePanel"}`
  - `define_user_row_sets_key`.
  - `add_keeps_existing`.
  - `remove_system_and_user`.
  - `reset_user_row_deletes_removals`.
  - `set_when_and_clear_when`.
  - `define_widget`:
    - Enter (or double-click) on a row opens the widget with "Press desired key combination and then press ENTER.";
    - Ctrl+K then Ctrl+X shows the chips with "chord to" between them;
    - a key already used by one command shows "1 existing command has this keybinding";
    - Enter writes; Escape cancels and writes nothing.
  - `context_menu_entries`: right-click on a row shows, in order:
    - "Copy", "Copy Command ID", "Copy Command Title"
    - separator
    - "Change Keybinding...", "Add Keybinding...", "Remove Keybinding", "Reset Keybinding"
    - separator
    - "Change When Expression"
    - separator
    - "Show Same Keybindings"
    - This order is a starting point: check it against VS Code in Task 10 and fix it there.
  - `copy_formats`:
    - Copy gives `JSON.stringify({key, command, when?}, null, "  ")`, two-space indent;
    - Copy Command ID gives the id; Copy Command Title gives the label.
  - `keyboard_shortcuts_for_rows`:
    - Ctrl+K Ctrl+K and Enter → Define;
    - Ctrl+K Ctrl+A → Add;
    - Ctrl+K Ctrl+E → Change When;
    - Delete → Remove;
    - Ctrl+C → Copy.
  - `invalid_keybindings_json_is_not_touched`: shows "Error '{0}' while editing the keybinding. Please open 'keybindings.json' file and check for errors." with the parse error.
  - `missing_keybindings_json_is_created`: the result equals golden `kbAppendEmpty` for the same entry.
  - `dirty_keybindings_json_is_refused`: `keybindings.json` is open with unsaved changes. Define shows "Unable to write because the keybindings configuration file has unsaved changes. Please save it first and then try again." Neither the buffer nor the disk file changes.

- [ ] **Step 2: Run them and make sure they fail.**

- [ ] **Step 3: Implement.**
  - The define widget is an overlay centred over the table, in `editorWidget.*` colours.
  - "Show Same Keybindings" sets the search to the quoted key.
  - "Change When Expression" swaps the When cell for a `TextInput`: Enter accepts, Escape rejects.

- [ ] **Step 4: Run the gates.**

- [ ] **Step 5: Commit.** `git commit -m "feat(workbench): Keyboard Shortcuts editor writes keybindings.json"`

---

### Task 9: Entry points

**Files:**
- Modify: `title_bar.rs` (File menu), `activity_bar.rs` (Manage gear), `editor_area/tabs.rs` (tab icons), `assets/NOTICE.md`

- [ ] **Step 1: Write the failing tests.**
  - `file_menu_has_preferences`: the File menu has `Heading("Preferences")`, then "Settings" (Ctrl+,) and "Keyboard Shortcuts" (Ctrl+K Ctrl+S), before "Exit". A fly-out submenu is not built; this follows the existing Appearance shortcut.
  - `manage_gear_menu`: clicking the gear at the bottom of the activity bar opens an upward context menu with:
    - "Command Palette..." (Ctrl+Shift+P)
    - separator
    - "Settings" (Ctrl+,)
    - "Keyboard Shortcuts" (Ctrl+K Ctrl+S)
  - Each entry runs its command.

- [ ] **Step 2: Run it and make sure it fails.**

- [ ] **Step 3: Implement.**
  - Tab icons: the Settings tab uses the `settings-editor-label-icon` codicon and the Keyboard Shortcuts tab the `keyboard` codicon. If `codicons.json` lacks a name, use the closest codicon and note it in the report.

- [ ] **Step 4: Run the gates.**

- [ ] **Step 5: Commit.** `git commit -m "feat(workbench): Preferences menu and Manage gear"`

---

### Task 10: Side-by-side acceptance (Claude runs this)

**Files:** Create `docs/look/workbench-b1.md`.

- [ ] **Step 1: Release build.** Launch it with an empty `APPDATA` next to a clean VS Code profile (`--user-data-dir` and `--extensions-dir` in the scratchpad). Both are 1200×800 and open on a scratch folder, not this repo: VS Code shows a Workspace tab when a folder is open, and one wrong click there would write `.vscode/settings.json`. Run `git status` on the repo afterwards.
- [ ] **Step 2: Same keys to both, screenshots compared.**
  - **Settings:**
    - Ctrl+, (layout, table of contents, Commonly Used);
    - search "font", "find", "theme" (results and count);
    - toggle Find: Loop;
    - set Font Size 16 (the file text after the write must equal VS Code's);
    - a validation error;
    - the gear menu;
    - the narrow-window table-of-contents hiding.
  - **Keyboard Shortcuts:**
    - Ctrl+K Ctrl+S (columns and first rows);
    - search "toggle panel" and `"ctrl+j"`;
    - record keys;
    - define Ctrl+B on Toggle Panel Visibility (the file text must equal VS Code's);
    - remove, reset, the context menu.
- [ ] **Step 3: Fix the differences.** Re-run the gates and commit each fix.
- [ ] **Step 4: Write `docs/look/workbench-b1.md`:** the gates, what was checked, what was fixed, and the differences left.
