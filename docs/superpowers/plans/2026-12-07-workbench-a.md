# edoctsur — Workbench A Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The workbench parts used every minute: command palette, Quick Open (files, go to line), find/replace in the editor, search and replace across files, and a user `keybindings.json`.

**Architecture:**
- One reusable single-line `TextInput` (own focus, IME, clipboard) backs every new input box.
- One `QuickInput` overlay serves the command palette (`>`), Quick Open (no prefix) and Go to Line (`:`).
- A new pure crate, `edoctsur-search` (no gpui), owns query compilation, matching in a `Buffer`, VS Code's replace pattern, the folder walk (`.gitignore`, `files.exclude`, `search.exclude`) and the streaming text search. The find widget, Quick Open, the Search view and replace in files all use it.
- Matching that users feel (Quick Open ranking, command filtering, replace patterns) is pinned by golden tests generated from Code-OSS in Node, as Task 7 of the Languages plan did for completion.
- `keybindings.json` adds user bindings and removals on top of the built-in `KEYMAP`, with a small `when` evaluator.

**Tech Stack:** Rust stable, gpui (workspace pin), `regex 1` (already in the lock), `ignore 0.4` (ripgrep's walker: `.gitignore` and glob overrides; `cargo generate-lockfile --offline` resolves it to 0.4.33 from the local cache), jsonc-parser (already used). Node 24 with Code-OSS's `out/vs` for golden generators.

**Spec:** `docs/superpowers/specs/2026-12-06-edoctsur-design.md` (Everyday feature set → Editor: find/replace; Workbench: command palette, quick open, search across files, Keyboard Shortcuts JSON; Build order → "Workbench"). Part B (Settings UI, Keyboard Shortcuts UI, terminal, importers) gets its own plan. Prior plan: `docs/superpowers/plans/2026-12-06-languages.md`; report: `docs/look/languages.md`.

## Global Constraints

- No code copied from Zed, Lapce, Helix, gpui's examples or ripgrep's binary. Code-OSS is a reference: CSS metric values, colour keys and user-visible strings may be read and copied as data (list each under "Other Code-OSS data (MIT)" in `assets/NOTICE.md`); its TypeScript is never translated. Matching behaviour is pinned by golden tests generated in Node from `.cache/code-oss/out`.
- Spec, verbatim: "Third-party crates are allowed for well-defined standards and data structures: rope, regex, JSON/JSONC, LSP/DAP type definitions, the VT escape parser, ConPTY bindings, archive/zip. No gpui widget libraries (gpui-component and similar): widgets are built here." `ignore` (the `.gitignore` format and glob matching) is read as a well-defined standard; the owner allowed it (2026-12-07).
- Spec, verbatim: "Settings and keybindings use VS Code's file formats and key names (JSONC `settings.json`, `keybindings.json`), so the owner can copy theirs over. Unknown keys are ignored."
- Columns are UTF-16 everywhere (`edoctsur_text::Position`). Every match range the search crate returns is UTF-16 columns on its line.
- Defaults are VS Code's, read once at startup from `settings.json` (`crate::settings`), like the Languages plan:
  - `files.exclude` = `{"**/.git", "**/.svn", "**/.hg", "**/.jj", "**/.DS_Store", "**/Thumbs.db"}` (all true);
  - `search.exclude` = `{"**/node_modules", "**/bower_components", "**/*.code-search"}` (all true);
  - `search.useIgnoreFiles` = true; `search.maxResults` = 20000; `search.smartCase` = false;
  - `search.searchOnType` = true, `search.searchOnTypeDebounce` = 300;
  - `editor.find.seedSearchStringFromSelection` = "always", `editor.find.loop` = true;
  - `editor.wordSeparators` = `USUAL_WORD_SEPARATORS` from `wordHelper.ts` (whole-word matching treats these and whitespace as boundaries);
  - `workbench.commandPalette.history` = 50.
- Widget metrics and colours come from the pinned Code-OSS CSS and sources named in each task, times the UI scale. Don't guess.
- Nothing personal or machine-specific in the repo. Tests use temp dirs.
- TDD: watch every test fail before implementing. Gates after every task: `cargo test --workspace --offline` and `cargo clippy --workspace --all-targets --offline -- -D warnings`. Commit after every task. Never push.

**Non-goals here:**
- Symbol search in Quick Open (`@`, `#`): needs document symbols (Outline, later).
- The Search Editor, search/replace history, "preserve case", and the replace preview diff (the diff editor comes with Source control).
- Persisting command-palette history across sessions (Session polish).
- `args` in `keybindings.json` entries (parsed and ignored, one warning).
- Find matches in the overview ruler (there is no overview ruler yet).

## Review Focus

1. **Big trees.** `node_modules`, `.git`, a gitignored `target/` and binary files never reach Quick Open or search results, and a slow walk never blocks typing: work runs on a background thread and a new query cancels the old one (tests in Task 5).
2. **Bad patterns.** An invalid regex (`(`, `[a-`) or a lookaround the `regex` crate can't do is an error state: red input border and a message, no panic, no stale matches left highlighted (tests in Tasks 3, 4 and 7).
3. **Non-ASCII lines.** Matches after Vietnamese text, emoji (surrogate pairs) and tabs highlight and replace the right characters (tests in Tasks 3 and 5).
4. **Unsaved edits.** Find re-runs when the buffer changes; Search sees the text of dirty open editors, not the file on disk; Replace All re-reads a closed file and replaces only what still matches (tests in Tasks 4, 7 and 8).
5. **A broken `keybindings.json`.** Invalid JSON keeps the current bindings with one warning; an entry with an unknown key, command or `when` syntax is skipped alone; `-command` removes a default (tests in Task 9).

---

### Task 1: `TextInput`, a reusable single-line input

**Files:**
- Create: `crates/workbench/src/text_input.rs`
- Modify: `crates/workbench/src/rename.rs` (its `RenameInput` model moves into `text_input.rs` as `LineModel`; rename keeps working through it), `crates/workbench/src/lib.rs`

**Interfaces:**
- Produces:
  - `pub struct TextInput` (a gpui entity, `Focusable`, `EntityInputHandler`, `EventEmitter<TextInputEvent>`);
  - `pub enum TextInputEvent { Changed }`;
  - `TextInput::new(placeholder: impl Into<SharedString>, cx: &mut Context<TextInput>) -> TextInput`;
  - `fn text(&self) -> String`, `fn set_text(&mut self, text: &str, cx)` (selects all, emits nothing), `fn select_all(&mut self, cx)`, `fn set_error(&mut self, error: bool, cx)` (border becomes `inputValidation.errorBorder`);
  - `pub(crate) struct LineModel` (the old `RenameInput` model, same methods).
- The input handles only editing keys (characters, Backspace, Delete, Left/Right/Home/End with Shift, Ctrl+Left/Right word moves, Ctrl+A, Ctrl+C/X/V). Enter, Escape, Up and Down bubble to the owner.

- [ ] **Step 1: Write the failing tests** in `text_input.rs`:
  - `types_moves_and_deletes`: type "hello", Home, Shift+End, type "x" → text "x"; Ctrl+Backspace deletes a word.
  - `ime_composition_marks_then_commits`: `replace_and_mark_text_in_range(None, "e")`, then "ê", then commit "ế" → text "ế", nothing marked.
  - `clipboard_round_trip`: type "abc", Ctrl+A, Ctrl+X → text "", clipboard "abc"; Ctrl+V → "abc".
  - `changed_fires_once_per_edit`: three typed characters → three `Changed` events; `set_text` → none.
- [ ] **Step 2:** Run `cargo test -p edoctsur-workbench --offline --lib text_input`. Expected: FAIL (no module).
- [ ] **Step 3: Implement.** Height 26 px at scale 1 (VS Code's `.monaco-inputbox` is 26 px with the 2 px paddings in `findWidget.css`); font 13 px Segoe UI; colours `input.background`, `input.foreground`, `input.border`, `focusBorder` when focused, `input.placeholderForeground`; selection `editor.selectionBackground`. Scroll the text horizontally to keep the caret visible.
- [ ] **Step 4:** Run the tests and the rename tests. Expected: PASS.
- [ ] **Step 5: Commit** `feat(workbench): reusable text input`.

### Task 2: Quick input overlay and the command palette

**Files:**
- Create: `crates/workbench/src/quick_input.rs`, `crates/workbench/src/commands.rs`, `crates/editor/src/filters.rs`, `crates/editor/tests/command_filter_golden.rs`, `crates/editor/tests/golden/command_filter.json`, `tools/golden/command-filter.mjs`
- Modify: `crates/workbench/src/app.rs` (overlay and commands), `crates/workbench/src/keymap.rs`, `crates/workbench/src/title_bar.rs` (a click on the command center opens Quick Open), `crates/editor/src/lib.rs`

**Interfaces:**
- Consumes: `TextInput` (Task 1), `keymap::{KEYMAP, key_label}`, `Workbench::run_command`.
- Produces:
  - `edoctsur_editor::filters::matches_words_or_substring(word: &str, target: &str) -> Option<Vec<(u32, u32)>>`: Code-OSS's `or(matchesBaseContiguousSubString, matchesWords)` (the palette's `WORD_FILTER`), ranges as UTF-16 `(start, end)`.
  - `commands::CommandInfo { id: &'static str, title: &'static str, category: Option<&'static str> }`, `commands::COMMANDS: &[CommandInfo]`, `commands::palette_label(c: &CommandInfo) -> String` ("Category: Title").
  - `quick_input::QuickItem { label: String, label_hits: Vec<(u32, u32)>, description: Option<String>, description_hits: Vec<(u32, u32)>, keybinding: Option<String>, icon: Option<SharedString>, action: QuickAction }`.
  - `quick_input::QuickAction { Run(&'static str), Open(PathBuf, Option<Position>), GotoLine(u32, Option<u32>) }`.
  - `Workbench::open_quick(&mut self, prefix: &str, window, cx)`: `">"` commands, `":"` go to line, `""` files. Typing or deleting the prefix in the box switches mode, as in VS Code.
  - `quick_input::QuickProvider` trait: `fn items(&mut self, filter: &str, cx: &mut App) -> Vec<QuickItem>`. Task 6 adds the file and line providers.

- [ ] **Step 1: Golden data.** Write `tools/golden/command-filter.mjs` (same shape as `tools/golden/fuzzy.mjs`): import `or`, `matchesBaseContiguousSubString` and `matchesWords` from `out/vs/base/common/filters.js`; run 300 (filter, label) pairs built from the `COMMANDS` labels (prefixes, word starts like "tog pan", substrings, typos, mixed case); record the ranges or null. Generate `crates/editor/tests/golden/command_filter.json`.
- [ ] **Step 2: Write the failing tests:**
  - `command_filter_golden`: every case equals the recorded ranges.
  - `commands::tests::every_bound_or_menu_command_has_a_title`: each `KEYMAP` command except editor-internal ones (`cursor*`, `delete*`, `type.enter`, `tab`, `outdent`, `removeSecondaryCursors`) and each title-bar menu command is in `COMMANDS`.
  - `quick_input::tests::palette_lists_recent_first_then_alphabetical`: run "View: Toggle Panel Visibility", reopen with ">" → it is the first row, marked "recently used"; the rest follow sorted by label under "other commands".
  - `quick_input::tests::palette_filters_and_highlights`: ">tog pan" keeps "View: Toggle Panel Visibility" with hits on "Tog" and "Pan".
  - `quick_input::tests::keys_move_wrap_and_close`: Down past the last row wraps to the first; Escape closes and returns focus to the previous element; Enter runs the focused command once.
- [ ] **Step 3: Implement.**
  - `COMMANDS`: one entry per command edoctsur runs. Copy title and category verbatim from the command's registration in `.cache/code-oss/src` (`rg "id: '<id>'"`, then its `title`/`category`); for example `workbench.action.toggleSidebarVisibility` is "View: Toggle Primary Side Bar Visibility" and `workbench.action.files.openFolder` is "File: Open Folder...". List them under `assets/NOTICE.md`'s "Other Code-OSS data (MIT)".
  - Layout from `quickInput.css` and `quickInputController.ts`: width `min(window width × 0.62, 600)`, centred, top edge at the title bar's bottom; header padding 6 6 4 6; rows 22 px; list height `floor(window height × 0.4 / 22) × 22` at most; rounded corners and shadow as the Modern UI `cornerRadius-xLarge` / `shadow-xl` variables resolve in `assets`.
  - Colours: `quickInput.background`, `quickInput.foreground`, `quickInputList.focusBackground`/`Foreground`, `quickInputList.focusIconForeground`, `list.highlightForeground`, `pickerGroup.foreground`, `pickerGroup.border`, `widget.shadow`, `keybindingLabel.*` for the shortcut chips.
  - Keys: `ctrl-shift-p` and `f1` → `workbench.action.showCommands`; `ctrl-p` → `workbench.action.quickOpen`; `ctrl-g` → `workbench.action.gotoLine`. Up/Down/PageUp/PageDown move, Enter accepts, Escape or a click outside closes.
  - History: up to `workbench.commandPalette.history` (50) most recent, this session only.
- [ ] **Step 4:** Run the new tests. Expected: PASS.
- [ ] **Step 5: Commit** `feat(workbench): quick input and command palette`.

### Task 3: `edoctsur-search` crate: queries, buffer matching, replace patterns

**Files:**
- Create: `crates/search/Cargo.toml` (`edoctsur-search`; deps `edoctsur-text`, `regex = "1"`), `crates/search/src/lib.rs`, `crates/search/src/query.rs`, `crates/search/src/find.rs`, `crates/search/src/replace.rs`, `crates/search/tests/replace_golden.rs`, `crates/search/tests/golden/replace.json`, `tools/golden/replace-pattern.mjs`
- Modify: root `Cargo.toml` (workspace member)

**Interfaces:**
- Produces:
  - `pub struct TextQuery { pub pattern: String, pub is_regex: bool, pub match_case: bool, pub whole_word: bool }`;
  - `pub struct Matcher` with `TextQuery::compile(&self, word_separators: &str) -> Result<Matcher, String>` (the error text is shown to the user);
  - `pub fn find_in_buffer(buf: &Buffer, m: &Matcher, scope: Option<&[Range]>, limit: usize) -> Vec<Range>` (find in selection passes `scope`);
  - `pub fn find_in_line(line: &str, m: &Matcher) -> Vec<std::ops::Range<u32>>` (UTF-16 columns; used by the file search);
  - `pub struct ReplacePattern`, `ReplacePattern::parse(s: &str, is_regex: bool) -> ReplacePattern`, `fn expand(&self, m: &Matcher, matched: &str) -> String`;
  - `pub const MATCHES_LIMIT: usize = 19999` (`findModel.ts`).

- [ ] **Step 1: Golden data.** `tools/golden/replace-pattern.mjs`: import `parseReplaceString` from `out/vs/editor/contrib/find/browser/replacePattern.js`; for 200 (regex, input, replace string) cases covering `$0`–`$12`, `$&`, `$$`, `\n`, `\t`, `\\`, `\u` `\U` `\l` `\L` and plain strings, record `parseReplaceString(s).buildReplaceString(match)` (match = the JS regex exec result).
- [ ] **Step 2: Write the failing tests** in `find.rs`, `query.rs` and the golden file:
  - `literal_is_case_insensitive_by_default`: "foo" finds "Foo" and "FOO"; with `match_case` only "foo".
  - `whole_word_uses_word_separators`: "foo" whole-word finds "foo.bar" and "(foo)" but not "foobar" or "_foo" (`_` is not a separator).
  - `matches_report_utf16_columns`: in "Tiếng 😀 foo", "foo" is at columns 9..12.
  - `multiline_regex_crosses_lines`: "a\\nb" (regex) finds the range (0,0)-(1,1) in "a\nb"; "a\\sb" does not cross the line break, following `isMultilineRegexSource` in `textModelSearch.ts`.
  - `invalid_regex_is_an_error_not_a_panic`: "(" and "(?<=a)b" compile to `Err`.
  - `limit_stops_at_matches_limit`: 20 000 "a" lines with limit 19 999 → 19 999 ranges.
  - `scope_limits_matches`: only matches inside the scope ranges.
  - `replace_golden`: every recorded case.
- [ ] **Step 3:** Run `cargo test -p edoctsur-search --offline`. Expected: FAIL.
- [ ] **Step 4: Implement.** Literal queries compile through `regex::escape`; case-insensitive adds `(?i)`; whole word is checked against `editor.wordSeparators` and whitespace around each match (`isValidMatch` in `textModelSearch.ts` is the behaviour to match), not with `\b`. Line-by-line matching unless the pattern is multiline.
- [ ] **Step 5:** Run the tests. Expected: PASS.
- [ ] **Step 6: Commit** `feat(search): queries, buffer matching and replace patterns`.

### Task 4: Find widget

**Files:**
- Create: `crates/workbench/src/find_widget.rs`
- Modify: `crates/workbench/src/editor_view/mod.rs` (state, keys, render), `crates/workbench/src/editor_view/element.rs` (match highlights), `crates/workbench/src/keymap.rs`, `crates/workbench/src/settings.rs` (find keys)

**Interfaces:**
- Consumes: `TextInput` (Task 1), `TextQuery`, `Matcher`, `find_in_buffer`, `ReplacePattern`, `MATCHES_LIMIT` (Task 3).
- Produces: `EditorView::find_open(&mut self, replace: bool, window, cx)`, `EditorView::find_state(&self) -> Option<&FindState>` where `FindState { query: TextQuery, matches: Vec<Range>, current: Option<usize>, in_selection: Option<Vec<Range>>, error: Option<String> }`.

- [ ] **Step 1: Write the failing tests** in `find_widget.rs`, driving keys with `simulate_keystrokes` (so the key names below are checked against gpui, not assumed):
  - `ctrl_f_seeds_from_selection_or_word`: selection "foo" → query "foo"; empty selection inside "barbaz" → "barbaz"; a multi-line selection → previous query (`seedSearchStringFromSelection` "always").
  - `enter_and_shift_enter_cycle_and_loop`: three matches; Enter from the last goes to the first (`editor.find.loop`); the count reads "1 of 3"; no matches reads "No results".
  - `edits_rerun_the_search`: typing a new "foo" in the buffer makes the count "1 of 4" without touching the widget.
  - `toggles`: Alt+C, Alt+W, Alt+R flip case, whole word and regex and re-run; an invalid regex sets `error` and clears the highlights.
  - `replace_one_and_all`: Ctrl+H, replace "foo" with "x": Ctrl+Shift+1 replaces the current match and moves to the next; Ctrl+Alt+Enter replaces all in one undo step.
  - `find_in_selection`: Alt+L with a selection limits matches to it.
- [ ] **Step 2:** Run them. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - Metrics from `findWidget.css` and `findWidget.ts`: width 419 (`FIND_WIDGET_INITIAL_WIDTH`), height 33 with find only and one more 29 px row for replace (measure `.replace-part`), padding 0 4 0 9, parts' margin 3 25 0 17, inputs 25 high, match-count min width 69, buttons 16 + 3 padding. Anchored at the editor's top right, right edge clear of the vertical scrollbar.
  - Strings: "{0} of {1}", "No results" (`NLS_MATCHES_LOCATION`, `NLS_NO_RESULTS`); tooltips as in `findWidget.ts`.
  - Colours: `editorWidget.background`, `editorWidget.foreground`, `widget.border`, `widget.shadow`, `editor.findMatchBackground`/`Border` (current), `editor.findMatchHighlightBackground`/`Border` (others), `editor.findRangeHighlightBackground` (find in selection), `inputOption.activeBackground`/`activeBorder`/`activeForeground`, `inputValidation.errorBorder`, `errorForeground` for "No results".
  - Keys (VS Code Windows defaults): `ctrl-f` `actions.find`, `ctrl-h` `editor.action.startFindReplaceAction`, `f3` / `shift-f3` next/previous, Enter/Shift+Enter in the find box, Escape closes, `alt-c`/`alt-w`/`alt-r`/`alt-l` toggles, `ctrl-shift-1` `editor.action.replaceOne`, `ctrl-alt-enter` `editor.action.replaceAll`, `alt-enter` `editor.action.selectAllMatches` (one cursor per match).
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5: Commit** `feat(workbench): find and replace widget`.

### Task 5: `edoctsur-search`: folder walk and text search

**Files:**
- Create: `crates/search/src/walk.rs`, `crates/search/src/text.rs`
- Modify: `crates/search/Cargo.toml` (add `ignore = "0.4"`), `crates/search/src/lib.rs`

**Interfaces:**
- Consumes: `Matcher`, `find_in_line` (Task 3).
- Produces:
  - `pub struct SearchOptions { pub includes: Vec<String>, pub excludes: Vec<String>, pub default_excludes: Vec<String>, pub use_ignore_files: bool, pub max_results: usize }` (`default_excludes` are the enabled `files.exclude` and `search.exclude` globs);
  - `pub fn list_files(root: &Path, opts: &SearchOptions, cancel: &AtomicBool) -> Vec<PathBuf>` (paths relative to `root`);
  - `pub struct LineMatch { pub line: u32, pub preview: String, pub ranges: Vec<std::ops::Range<u32>> }`, `pub struct FileMatch { pub path: PathBuf, pub matches: Vec<LineMatch> }`;
  - `pub struct SearchStats { pub files: usize, pub results: usize, pub limit_hit: bool }`;
  - `pub fn search(root: &Path, m: &Matcher, opts: &SearchOptions, overrides: &HashMap<PathBuf, String>, cancel: &AtomicBool, on_file: impl FnMut(FileMatch)) -> SearchStats` (`overrides`: the text of dirty open editors, used instead of the file on disk).
- Paths: `list_files` results, `FileMatch.path` and `overrides` keys are all relative to `root`, as `ignore` yields them after `strip_prefix(root)`. The workbench builds `overrides` keys with `strip_prefix` of the same folder root the explorer uses, so no separator or drive-letter normalisation is needed; a path outside the root is not overridden.

- [ ] **Step 1: Write the failing tests** in `walk.rs` and `text.rs` (temp dirs):
  - `walk_skips_gitignored_default_excluded_and_binary`: a tree with `.git/`, `node_modules/`, a `.gitignore` listing `target/`, a file with a NUL byte and two text files → `list_files` returns the two text files (binary files are listed; `search` skips them) and `search` reports matches in the two text files only.
  - `include_and_exclude_globs_follow_vs_code`: include "src" matches `src/a.rs` and `x/src/b.rs` (a glob without `/` gets `**/` in front, and every glob also matches as `<glob>/**`); exclude "*.md" drops Markdown; `use_ignore_files: false` brings back `target/`.
  - `search_reports_utf16_ranges_and_stops_at_max_results`: ranges on a Vietnamese/emoji line are UTF-16; `max_results: 3` over 10 matches → 3 results, `limit_hit`.
  - `overrides_win_over_disk`: a dirty override without the word hides the on-disk match.
  - `cancel_stops_early`: setting `cancel` from `on_file` after the first file ends the search with no further callbacks.
- [ ] **Step 2:** Run `cargo test -p edoctsur-search --offline`. Expected: FAIL.
- [ ] **Step 3: Implement** with `ignore::WalkBuilder` (`hidden(false)`, `git_ignore(use_ignore_files)`, `ignore(use_ignore_files)`, `parents(false)` as `search.useParentIgnoreFiles` is false) and `ignore::overrides::OverrideBuilder` for includes and excludes. Skip a file whose first 8 KiB contains a NUL byte. Decode with `Buffer::from_bytes`; files it rejects are skipped.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5: Commit** `feat(search): folder walk and text search`.

### Task 6: Quick Open files and Go to Line

**Files:**
- Create: `crates/editor/src/fuzzy_scorer.rs`, `crates/editor/tests/quick_open_golden.rs`, `crates/editor/tests/golden/quick_open.json`, `tools/golden/quick-open.mjs`
- Modify: `crates/workbench/src/quick_input.rs` (file and line providers), `crates/editor/src/lib.rs`, `crates/workbench/src/editor_area/mod.rs` (editor history: paths in most-recently-active order)

**Interfaces:**
- Consumes: `QuickProvider`, `QuickItem`, `QuickAction` (Task 2), `list_files`, `SearchOptions` (Task 5), `FileIcons`, `EditorArea::open_at`.
- Produces: `edoctsur_editor::fuzzy_scorer::{PreparedQuery, prepare_query(s: &str) -> PreparedQuery, ItemScore { score: i32, label_match: Vec<(u32, u32)>, description_match: Vec<(u32, u32)> }, score_item(q: &PreparedQuery, label: &str, description: &str, path: &str, allow_non_contiguous: bool) -> ItemScore, compare_items(...) -> Ordering}`, matching Code-OSS's `fuzzyScorer.ts` (`prepareQuery`, `scoreItemFuzzy`, `compareItemsByFuzzyScore`).

- [ ] **Step 1: Golden data.** `tools/golden/quick-open.mjs`: list this repo's tracked files once (`git ls-files`) and store that list in the JSON as `candidates`; build 150 queries (file-name prefixes, path fragments with `/` and `\`, camelCase humps, multi-word "ed view", typos); for each record the top 20 items after `compareItemsByFuzzyScore` (label = file name, description = relative folder) with their `labelMatch` and `descriptionMatch`.
- [ ] **Step 2: Write the failing tests:**
  - `quick_open_golden`: ranks the recorded `candidates` (never a fresh listing, so new files don't break it) and gets the same order and matches as recorded.
  - `quick_input::tests::empty_query_shows_recently_opened`: after opening b then a, an empty box lists a, b under "recently opened".
  - `quick_input::tests::file_with_line_suffix_opens_at_line`: "main.c:3:5" opens `main.c` with the cursor at line 3, column 5.
  - `quick_input::tests::go_to_line`: ":12" moves the cursor to line 12; ":12:4" to column 4; ":999" on a 10-line file says the line is out of range and stays open. Copy the prompt strings from `gotoLineQuickAccess.ts`.
- [ ] **Step 3: Implement.** The file list is built in the background each time Quick Open opens, with `SearchOptions` from settings (`search.exclude` applies; VS Code's `search.quickOpen.includeSymbols` is not used). At most 512 results (`AnythingQuickAccessProvider.MAX_RESULTS`). Rows show the file icon, the name and the folder as description.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5: Commit** `feat(workbench): Quick Open and Go to Line`.

### Task 7: Search view

**Files:**
- Create: `crates/workbench/src/search_view.rs`
- Modify: `crates/workbench/src/side_bar.rs` (activity 1 renders it), `crates/workbench/src/app.rs`, `crates/workbench/src/keymap.rs`, `crates/workbench/src/settings.rs` (search keys)

**Interfaces:**
- Consumes: `TextInput` (Task 1), `TextQuery`, `search`, `SearchOptions`, `FileMatch` (Tasks 3, 5), `EditorArea::open_at`.
- Produces: `SearchViewState` on `Workbench` with `fn start(&mut self, cx)` (cancels the previous search), `results: Vec<FileMatch>`, `stats: Option<SearchStats>`; `Workbench::focus_search(&mut self, replace: bool, window, cx)`.

- [ ] **Step 1: Write the failing tests** in `search_view.rs` (temp folder, fake clock for the debounce):
  - `typing_searches_after_the_debounce`: typing "foo" runs one search 300 ms after the last key, not three.
  - `results_group_by_file_and_count`: two files with 3 and 1 matches → two file rows with badges 3 and 1, message "4 results in 2 files" (strings from `searchView.ts`; singular forms too).
  - `dirty_editor_text_is_searched`: an open, unsaved editor's new text is found; its old on-disk text is not.
  - `click_opens_at_the_match`: clicking a match opens the file with the match selected.
  - `invalid_regex_shows_the_error`: regex "(" shows the error message and no results.
  - `limit_message`: at `search.maxResults` the view shows Code-OSS's "subset of all matches" message.
- [ ] **Step 2:** Run them. Expected: FAIL.
- [ ] **Step 3: Implement.** Layout and colours from `searchview.css` and `searchWidget.ts`: search box with the three toggles inside, a chevron that shows the replace box, "files to include" and "files to exclude" behind the "…" toggle, results as a tree (chevron, file icon, name, folder description, count badge `badge.background`/`badge.foreground`; match rows with the matched text in `editor.findMatchHighlightBackground`), 22 px rows. Title actions: Refresh, Clear Search Results, Collapse All. `ctrl-shift-f` (`workbench.action.findInFiles`) opens the view and focuses the box, seeding it from a single-line selection.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5: Commit** `feat(workbench): search across files`.

### Task 8: Replace in files

**Files:**
- Modify: `crates/workbench/src/search_view.rs`, `crates/workbench/src/keymap.rs`

**Interfaces:**
- Consumes: `ReplacePattern` (Task 3), `SearchViewState` (Task 7), `save_atomic`, `Buffer::apply`.
- Produces: `SearchViewState::replace_all(&mut self, window, cx)`, `replace_file(path)`, `replace_match(path, line, range)`.

- [ ] **Step 1: Write the failing tests:**
  - `replace_all_asks_then_edits_open_and_closed_files`: one open file, one closed; the confirm text is Code-OSS's ("Replace {0} occurrences across {1} files with '{2}'?" — copy from `searchView.ts`); after "Replace" the open buffer is edited as one undo step and stays unsaved; the closed file is rewritten on disk.
  - `closed_file_changed_since_search_is_rematched`: change the closed file on disk after the search; only what still matches is replaced.
  - `replace_keeps_crlf_and_bom`: a CRLF file with a BOM keeps both.
  - `replace_one_match_and_one_file`: the hover buttons on a match row and a file row replace just that and remove the rows.
  - `regex_groups_expand`: regex "(\\w+)@" replaced with "$1 at" works across files.
- [ ] **Step 2:** Run them. Expected: FAIL.
- [ ] **Step 3: Implement.** Keys: `ctrl-shift-h` `workbench.action.replaceInFiles` (opens the view with replace shown); `ctrl-alt-enter` in the search view runs Replace All.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5: Commit** `feat(workbench): replace in files`.

### Task 9: `keybindings.json`

**Files:**
- Create: `crates/workbench/src/keybindings.rs`, `crates/workbench/src/when.rs`
- Modify: `crates/workbench/src/keymap.rs`, `crates/workbench/src/app.rs` (capture handler, context keys), `crates/workbench/src/editor_view/mod.rs` (extract `EditorView::run_command(&mut self, id: &str, window, cx) -> bool` from `on_key_down`), `crates/workbench/src/reload.rs` (poll the file), `crates/workbench/src/settings.rs` (`user_keybindings_path()`, next to `user_settings_path()`), `crates/workbench/src/commands.rs`

**Interfaces:**
- Consumes: `COMMANDS` (Task 2), chords (`is_chord_prefix`, `key_label`), `ChordPending`.
- Produces:
  - `keybindings::parse(text: &str) -> (Vec<UserBinding>, Vec<String>)` (bindings and warnings); `UserBinding { keys: String /* keystroke_name form, chords space-separated */, command: String, remove: bool, when: Option<when::Expr> }`;
  - `when::Expr::parse(s: &str) -> Result<Expr, String>`, `fn eval(&self, ctx: &ContextKeys) -> bool`; `ContextKeys` holds booleans and strings by name;
  - `keymap::Keymap` global: `fn command_for(&self, keystroke: &str, ctx: &ContextKeys) -> Option<&str>` (user bindings first, last matching entry wins; then defaults not removed), `fn is_chord_prefix(&self, keystroke: &str) -> bool`. The free functions `command_for`/`is_chord_prefix` become wrappers over the global.

- [ ] **Step 1: Write the failing tests** in `keybindings.rs` and `when.rs`:
  - `parses_vs_code_key_syntax`: "ctrl+shift+p" → "ctrl-shift-p"; "shift+alt+f" → "alt-shift-f" (our order); "ctrl+k ctrl+s" → "ctrl-k ctrl-s"; "win+x" is skipped with a warning (no Win key bindings in edoctsur).
  - `removal_drops_a_default`: `{"key": "ctrl+b", "command": "-workbench.action.toggleSidebarVisibility"}` makes Ctrl+B do nothing; without "key" it removes every default for that command.
  - `user_binding_overrides_and_last_wins`: two user entries on the same key → the later one runs.
  - `when_expressions`: `editorTextFocus && !findWidgetVisible`, `editorLangId == 'rust' || resourceExtname == '.toml'`, parentheses; `=~`, `in` and comparisons are a parse error → that entry is skipped with a warning.
  - `broken_file_keeps_current_bindings`: invalid JSON → previous keymap kept, one warning.
  - `unknown_command_is_skipped`: an id not in `COMMANDS` or `KEYMAP` is skipped with a warning.
- [ ] **Step 2:** Run them. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - Context keys set by the workbench at dispatch: `editorTextFocus`, `editorFocus`, `textInputFocus`, `inputFocus`, `editorLangId`, `resourceExtname`, `editorHasSelection`, `editorHasMultipleSelections`, `findWidgetVisible`, `inQuickOpen`, `searchViewletFocus`, `suggestWidgetVisible`, `renameInputVisible`, `sideBarVisible`, `panelVisible`, `isWindows` (true). Unknown keys are false.
  - User bindings are dispatched by the workbench's capture handler (it already owns chords): workbench commands through `run_command`, editor commands through the active editor's `run_command`.
  - Commands `workbench.action.openGlobalKeybindingsFile` ("Preferences: Open Keyboard Shortcuts (JSON)") and `workbench.action.openSettingsJson` ("Preferences: Open User Settings (JSON)") open the files in an editor, creating them when missing with Code-OSS's initial content (`// Place your key bindings in this file to override the defaults` then `[` `]` for keybindings; `{}` for settings).
  - `reload.rs` polls `keybindings.json` like `settings.json` and swaps the `Keymap` global.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5: Commit** `feat(workbench): keybindings.json`.

### Task 10: Live checks and report

**Files:**
- Create: `docs/look/workbench-a.md`

- [ ] **Step 1:** Release build. In this repo's folder, check by hand and note each result:
  - Ctrl+Shift+P, type "tog pan", Enter; F1 reopens with it first.
  - Ctrl+P "edview" finds `editor_view/mod.rs`; "mod.rs:20" opens at line 20; Ctrl+G ":40".
  - Ctrl+F on a word, F3/Shift+F3, Alt+C/W/R, Ctrl+H replace one and all, Ctrl+Z undoes Replace All in one step; Telex typing in the find box.
  - Ctrl+Shift+F "KEYMAP" lists results only from tracked sources (nothing from `target/` or `.cache/`); Replace All on a scratch copy.
  - A `keybindings.json` entry rebinding Ctrl+B and one removing Ctrl+J, live-reloaded.
- [ ] **Step 2:** Write `docs/look/workbench-a.md`: gates, what was checked live, known limits (non-goals above, regex lookarounds unsupported, `when` subset), PENDING OWNER items (side-by-side look against VS Code for the quick input, find widget and Search view).
- [ ] **Step 3: Commit** `docs: Workbench A report`.
