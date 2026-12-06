# edoctsur — Languages Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (\`- [ ]\`) syntax for tracking.

**Goal:** Built-in language support through LSP: diagnostics, hover, go to definition/implementation/references, formatting and format on save, completion, signature help, rename, code actions and semantic highlighting, with rust-analyzer, clangd, gopls, basedpyright and the JSON/CSS/HTML language servers.

**Architecture:**
- A new pure crate, \`edoctsur-lsp\`, with no gpui. It owns:
  - JSON-RPC over stdio with Content-Length framing, written here;
  - the server process: spawn, reader threads, pending requests, cancellation, and answers to server-to-client requests;
  - file↔URI conversion;
  - the table of built-in servers and how their commands are found;
  - checking server edits before they reach a \`Buffer\`.
- The workbench owns server lifecycles (one per server per folder), document sync, and the UI: squiggles, the Problems and Output tabs, and the hover, suggest, parameter-hints, rename and code-action widgets, plus the References view.
- Every test talks to a scripted fake server built in the crate. Real servers are only exercised by \`#[ignore]\` smoke tests.

**Tech Stack:** Rust stable, gpui (workspace pin), \`lsp-types 0.97\` (its \`Uri\` is \`fluent_uri\` 0.1), \`async-channel 2\`, \`pulldown-cmark 0.13\` (CommonMark, \`default-features = false\`), serde_json. Node 24 with Code-OSS's \`out/vs\` for golden generators. All three crates are already in the cargo cache, so \`--offline\` gates work.

**Spec:** \`docs/superpowers/specs/2026-12-06-edoctsur-design.md\` ("Three extension layers", layer 1; Everyday feature set → Languages; Build order → "Languages"). Prior plan: \`docs/superpowers/plans/2026-12-06-look.md\`; report: \`docs/look/look.md\`.

## Global Constraints

- No code copied from Zed, Lapce, Helix, gpui's examples, \`tower-lsp\`, \`lsp-server\` or \`vscode-languageclient\`. Code-OSS is a reference: CSS metric values and colour keys may be read; its TypeScript is never translated. Behaviour-critical logic (completion filtering) is matched by golden tests generated from Code-OSS in Node.
- Positions are 0-based with UTF-16 columns in both \`edoctsur_text::Position\` and LSP (\`positionEncoding\` "utf-16", the default). No column conversion anywhere; don't add one.
- Built-in servers (spec, layer 1):
  - rust-analyzer;
  - clangd;
  - gopls;
  - basedpyright (\`basedpyright-langserver --stdio\`);
  - \`vscode-json-language-server --stdio\`, \`vscode-css-language-server --stdio\`, \`vscode-html-language-server --stdio\`.
  
  Each is found through its VS Code setting where one exists (\`rust-analyzer.server.path\`, \`clangd.path\`), otherwise through \`PATH\` + \`PATHEXT\`. Nothing is downloaded or bundled. A missing server gives one message and the editor works as before.
- Defaults are VS Code's:
  - \`editor.hover.delay\` = 300;
  - \`editor.quickSuggestions\` = \`{other: "on", comments: "off", strings: "off"}\`, \`editor.quickSuggestionsDelay\` = 10;
  - \`editor.acceptSuggestionOnEnter\` = "on";
  - \`editor.formatOnSave\` = false, \`files.participants.timeout\` = 60000;
  - \`editor.semanticHighlighting.enabled\` = "configuredByTheme";
  - the suggest widget is 430 px wide and shows 12 rows (\`suggestWidget.ts\` \`defaultSize\`); a row is \`editor.suggestLineHeight\` (0) || the editor line height.
  
  Read once at startup from \`settings.json\` (\`crate::settings\`), like the Look plan's settings.
- Restart policy is vscode-languageclient's observable behaviour: a crashed server restarts; after 5 crashes within 3 minutes it is not restarted again, with one message. On quit: \`shutdown\` request, \`exit\` notification, kill after 2 s.
- Widget metrics and colours are measured from the pinned Code-OSS CSS under \`.cache/code-oss/src/vs/\` (each task names its files) and the theme's colour keys. Don't guess.
- Nothing personal or machine-specific in the repo: no user paths, no server install locations. Tests use temp dirs and the fake server.
- TDD: watch every test fail before implementing. Gates after every task: \`cargo test --workspace --offline\` and \`cargo clippy --workspace --all-targets --offline -- -D warnings\`. Commit after every task. Never push.

**Non-goals here:**
- Inlay hints (Session polish).
- Java (it goes through redhat.java in the extension host).
- PowerShell (PowerShellEditorServices has no command on \`PATH\`, only a bundle path; it is added with the Extension host plan, when \`powershell.*\` settings exist).
- Snippet completions: the client advertises \`snippetSupport: false\`; the snippet engine is its own editor feature.
- The peek widget: references go to the References view; peek comes with the diff editor.
- The "covered extension IDs" list (Extension host plan).
- Incremental document sync (see Task 2).

## Review Focus

1. **Servers that ask the client things.** \`workspace/configuration\`, \`window/workDoneProgress/create\`, \`client/registerCapability\`, \`client/unregisterCapability\` and \`window/showMessageRequest\` must be answered, or rust-analyzer and basedpyright stall. Any other unknown request gets MethodNotFound (-32601) (test in Task 1).
2. **A missing, crashing or hung server.** No server on \`PATH\`, a crash in the middle of a session, or no answer to \`initialize\`: the editor keeps working, shows one message, and follows the restart policy. stderr is always drained into the Output tab, because a full pipe blocks the server (tests in Tasks 1 and 2).
3. **Stale results.** Hover, completion, formatting or code-action results computed for an older document version are dropped. Format on save racing a keystroke must not apply edits to the newer text; the file is still saved (tests in Tasks 2 and 4).
4. **Bad edits from a server.** Overlapping edits would hit \`Buffer::apply\`'s \`assert!\`. Positions can lie past the end of a line or of the document. Clamp positions; reject an edit set that overlaps, with one message; never panic. One server action is one undo step per document (test in Task 4).
5. **Paths.** The repo itself lives under a folder with a space. File↔URI must round-trip spaces, \`#\`, \`%\` and non-ASCII (Vietnamese) names. URIs that servers send back with an upper-case drive or an unescaped \`:\` must map to the same open document (test in Task 1).

---

### Task 1: \`edoctsur-lsp\` crate: framing, URIs, client, server table

**Files:**
- Create: \`crates/lsp/Cargo.toml\` (\`edoctsur-lsp\`; deps \`lsp-types = "0.97"\`, \`async-channel = "2"\`, \`serde = { version = "1", features = ["derive"] }\`, \`serde_json = "1"\`, \`anyhow = "1"\`; dev-dep \`futures = "0.3"\` for \`block_on\`)
- Create: \`crates/lsp/src/lib.rs\`, \`transport.rs\`, \`uri.rs\`, \`client.rs\`, \`servers.rs\`
- Create: \`crates/lsp/src/bin/fake-lsp.rs\` (test server, see Step 1)
- Test: \`crates/lsp/tests/client.rs\`, unit tests in \`transport.rs\`, \`uri.rs\`, \`servers.rs\`

**Interfaces:**
- Produces:
  - \`transport::write_message(w: &mut impl Write, msg: &serde_json::Value) -> io::Result<()>\`
  - \`transport::read_message(r: &mut impl BufRead) -> io::Result<Option<serde_json::Value>>\`: \`None\` at EOF; \`InvalidData\` for a bad header or body.
  - \`uri::path_to_uri(path: &Path) -> lsp_types::Uri\`: VS Code's form, \`file:///d%3A/vsc%20projects/a.rs\`, with a lower-case drive and \`:\` escaped.
  - \`uri::uri_to_path(uri: &Uri) -> Option<PathBuf>\`: accepts either drive case and an escaped or unescaped \`:\`.
  - \`uri::normalize(uri: &Uri) -> Uri\`, defined as \`path_to_uri(uri_to_path(uri)?)\`. The workbench keys documents by normalized URIs.
  - \`pub struct ServerSpec { pub id: &'static str, pub languages: &'static [&'static str], pub program: &'static str, pub args: &'static [&'static str], pub path_setting: Option<&'static str>, pub initialization_options: fn() -> Option<serde_json::Value> }\`
  - \`servers::BUILTIN: &[ServerSpec]\`, in this order:
    - \`rust-analyzer\`: languages \`rust\`; program \`rust-analyzer\`; path setting \`rust-analyzer.server.path\`.
    - \`clangd\`: languages \`c\`, \`cpp\`, \`cuda-cpp\`, \`objective-c\`, \`objective-cpp\`; program \`clangd\`; path setting \`clangd.path\`.
    - \`gopls\`: languages \`go\`.
    - \`basedpyright\`: languages \`python\`; \`basedpyright-langserver --stdio\`.
    - \`json\`: languages \`json\`, \`jsonc\`; \`vscode-json-language-server --stdio\`; init options \`{"provideFormatter": true}\`.
    - \`css\`: languages \`css\`, \`scss\`, \`less\`; \`vscode-css-language-server --stdio\`.
    - \`html\`: languages \`html\`; \`vscode-html-language-server --stdio\`; init options \`{"provideFormatter": true}\`.
  - \`servers::for_language(language_id: &str) -> Option<&'static ServerSpec>\`
  - \`servers::resolve(spec: &ServerSpec, settings: &serde_json::Value, path_var: Option<&OsStr>, pathext: Option<&OsStr>) -> Option<ServerCommand>\`, where \`pub struct ServerCommand { pub program: PathBuf, pub args: Vec<String> }\`. The setting wins if it names an existing file; otherwise search \`PATH\`, trying each \`PATHEXT\` extension (npm servers are \`.cmd\` shims).
  - \`client::Client\`:
    - \`Client::spawn(cmd: &ServerCommand, settings: serde_json::Value) -> io::Result<(Client, async_channel::Receiver<Incoming>)>\`
    - \`client.request<R: lsp_types::request::Request>(&self, params: R::Params) -> Pending<R::Result>\`. \`Pending\` is a \`Future<Output = Result<R::Result, RpcError>>\`; dropping it before completion sends \`$/cancelRequest\`.
    - \`client.notify<N: lsp_types::notification::Notification>(&self, params: N::Params) -> io::Result<()>\`
    - \`client.respond(&self, id: serde_json::Value, result: Result<serde_json::Value, RpcError>) -> io::Result<()>\`
    - \`client.kill(&self)\`
    - \`pub struct RpcError { pub code: i64, pub message: String }\`; a dead server gives code -32099 with the message "server exited".
  - \`pub enum Incoming { Notification { method: String, params: serde_json::Value }, ApplyEdit { id: serde_json::Value, params: lsp_types::ApplyWorkspaceEditParams }, Stderr(String), Exited(Option<i32>) }\`
  - \`client::capabilities() -> lsp_types::ClientCapabilities\`: what this plan supports, built up task by task. Task 1 sets workspace configuration, \`workDoneProgress\`, \`publishDiagnostics\` with \`relatedInformation\` and \`tagSupport\`, and \`workspaceEdit.documentChanges = true\` with \`resourceOperations: []\`.

- [ ] **Step 1: Write the fake server.** \`fake-lsp\` reads a script path from its first argument. The script is a JSON array of steps:
  - \`{"expect": "<method>"}\`: wait for that client message, and reply to it if it is a request;
  - \`{"reply": <result>}\`: the reply to the last expected request;
  - \`{"send": <message>}\`: send a raw notification or request;
  - \`{"stderr": "<line>"}\`;
  - \`{"exit": <code>}\`.
  
  It logs every message it receives to \`<script>.log\` (one JSON per line), so tests can assert what the client sent. Tests find it with \`env!("CARGO_BIN_EXE_fake-lsp")\`.

- [ ] **Step 2: Write the failing tests**

\`\`\`rust
// transport.rs
#[test] fn round_trips_a_message_and_reads_two_back_to_back() { /* write two, read two, then None */ }
#[test] fn bad_content_length_is_invalid_data() { /* "Content-Length: x\r\n\r\n" → ErrorKind::InvalidData */ }
// uri.rs
#[test] fn uris_round_trip_spaces_hash_percent_and_vietnamese() {
    for p in [r"D:\vsc projects\a.rs", r"C:\x\a#b%c.rs", r"C:\x\tiếng việt.rs"] {
        assert_eq!(uri_to_path(&path_to_uri(Path::new(p))).unwrap(), PathBuf::from(p));
    }
    assert_eq!(path_to_uri(Path::new(r"D:\vsc projects\a.rs")).as_str(), "file:///d%3A/vsc%20projects/a.rs");
}
#[test] fn server_uri_with_upper_case_drive_normalizes_to_ours() {
    let ours = path_to_uri(Path::new(r"D:\vsc projects\a.rs"));
    assert_eq!(normalize(&"file:///D:/vsc%20projects/a.rs".parse().unwrap()), ours);
}
// servers.rs
#[test] fn resolve_prefers_existing_setting_then_path_with_pathext() { /* temp dir holding clangd.exe and vscode-json-language-server.cmd */ }
#[test] fn resolve_ignores_a_setting_that_names_no_file() {}
#[test] fn every_builtin_language_maps_to_one_server() {}
// tests/client.rs
#[test] fn request_gets_its_reply_and_notifications_arrive_in_order() {}
#[test] fn answers_configuration_progress_and_registration_requests() {
    // fake sends workspace/configuration for section "rust-analyzer" with settings
    // {"rust-analyzer.cargo.features": "all"}; the log shows the reply [{"cargo": {"features": "all"}}].
    // window/workDoneProgress/create, client/registerCapability → null. "x/unknown" → error -32601.
}
#[test] fn apply_edit_request_is_forwarded_to_the_caller() {}
#[test] fn dropped_request_sends_cancel() {}
#[test] fn stderr_lines_arrive_and_exit_gives_exited_and_fails_pending_requests() {}
\`\`\`

- [ ] **Step 3: Run them to see them fail.** Run \`cargo test -p edoctsur-lsp --offline\`. Expected: compile errors for the missing items.

- [ ] **Step 4: Implement.**
  - One reader thread for stdout, one for stderr, and a writer behind a \`Mutex<ChildStdin>\`.
  - Pending requests live in \`Mutex<HashMap<i64, async_channel::Sender<…>>>\`; ids are a counter from 1.
  - \`workspace/configuration\`: each item's \`section\` collects the settings keys under \`"<section>."\` into a nested object (VS Code's \`getConfiguration(section)\` shape); no section returns the whole object; a missing one returns \`null\`.
  - Spawn with \`CREATE_NO_WINDOW\` on Windows, so no console window flashes.

- [ ] **Step 5: Run the tests.** Run \`cargo test -p edoctsur-lsp --offline\`. Expected: PASS. Then run the gates.

- [ ] **Step 6: Commit.** \`feat(lsp): JSON-RPC client, file URIs and built-in server table\`

---

### Task 2: Server lifecycle and document sync in the workbench

**Files:**
- Create: \`crates/workbench/src/lsp/mod.rs\` (\`LanguageServers\` entity), \`crates/workbench/src/lsp/output.rs\` (log lines)
- Modify: \`crates/workbench/Cargo.toml\` (add \`edoctsur-lsp\`), \`settings.rs\` (\`load_user_settings_json() -> serde_json::Value\`, \`Value::Null\` when the file is missing or broken), \`app.rs\` (create on start; shut down on window close), \`editor_view/mod.rs\` (open, change, save, close hooks), \`panel.rs\` (Output tab body)
- Test: \`crates/workbench/src/lsp/mod.rs\` (gpui \`TestAppContext\` + \`fake-lsp\`)

**Interfaces:**
- Consumes: Task 1's \`Client\`, \`Incoming\`, \`servers::{for_language, resolve}\`, \`uri::{path_to_uri, normalize}\`.
- Produces:
  - \`pub struct LanguageServers\` (a gpui \`Entity\`, reachable through a \`Global\` wrapper \`LanguageServersGlobal(Entity<LanguageServers>)\`).
  - \`LanguageServers::open(&mut self, path: &Path, language_id: &str, text: String, cx) -> Option<DocId>\`
  - \`changed(&mut self, doc: DocId, text: impl FnOnce() -> String, cx)\`: coalesced; at most one \`didChange\` per frame (\`cx.defer\`).
  - \`flush(&mut self, doc: DocId)\`: sends a pending change now.
  - \`saved(&mut self, doc: DocId)\`, \`closed(&mut self, doc: DocId)\`
  - \`server_for(&self, doc: DocId) -> Option<(Rc<Client>, lsp_types::ServerCapabilities, i32 /* version */)>\`
  - \`shutdown(&mut self) -> impl Future<Output = ()>\`
  - \`pub struct DocId(u64)\`
  - \`output_lines(&self) -> &[(String /* server id */, String)]\`
  - Every request in later tasks goes through \`flush(doc)\`, then \`server_for(doc)\`, then \`client.request\`, then a check that \`version\` still matches before the result is used.

- [ ] **Step 1: Write the failing tests**

\`\`\`rust
#[gpui::test] fn opening_a_rust_file_starts_one_server_and_sends_did_open(cx) {}
#[gpui::test] fn two_files_of_one_server_share_it_and_a_second_folder_gets_its_own(cx) {}
#[gpui::test] fn typing_three_keys_in_one_frame_sends_one_full_did_change_with_increasing_versions(cx) {}
#[gpui::test] fn undo_still_increases_the_lsp_version(cx) {} // Buffer::version() goes back on undo
#[gpui::test] fn save_sends_did_save_and_closing_the_last_tab_sends_did_close(cx) {}
#[gpui::test] fn missing_server_logs_once_and_editing_works(cx) {}
#[gpui::test] fn crash_restarts_and_reopens_documents_until_five_in_three_minutes(cx) {}
#[gpui::test] fn no_initialize_reply_in_time_marks_the_server_failed(cx) {}
#[gpui::test] fn stderr_and_log_message_reach_the_output_lines(cx) {}
#[gpui::test] fn quit_sends_shutdown_then_exit(cx) {}
\`\`\`

For tests, \`resolve\` must be swappable: \`LanguageServers::new_with(resolver: Box<dyn Fn(&ServerSpec) -> Option<ServerCommand>>, settings: Value)\`, and the tests point every spec at \`fake-lsp\` with a script.

- [ ] **Step 2: Run them to see them fail.** \`cargo test -p edoctsur-workbench --offline lsp::\`

- [ ] **Step 3: Implement.**
  - The root is the open folder, or the file's directory when no folder is open.
  - \`initialize\` sends \`processId\`, \`rootUri\`, \`workspaceFolders\`, \`capabilities()\`, the spec's \`initialization_options\`, and \`clientInfo { name: "edoctsur" }\`. Its timeout is 60 s.
  - Full sync is the only sync kind. Add the comment \`// shortcut: full-text didChange; incremental sync needs Buffer to keep a change log alongside take_line_edits (owned by the syntax cache); upgrade when big files lag.\`
  - The LSP version is a per-document counter starting at 1 and never reused.
  - Output tab: each line shows as \`[server-id] text\` in the editor font, newest at the bottom, keeping the last 10 000 lines.

- [ ] **Step 4: Run the tests and gates.** Expected: PASS.

- [ ] **Step 5: Commit.** \`feat(workbench): start language servers and sync open documents\`

---

### Task 3: Diagnostics: squiggles, Problems tab, status-bar counts

**Files:**
- Create: \`crates/workbench/src/lsp/diagnostics.rs\` (store), \`crates/workbench/src/problems.rs\` (Problems tab)
- Modify: \`lsp/mod.rs\` (route \`textDocument/publishDiagnostics\`), \`editor_view/element.rs\` (squiggles), \`status_bar.rs\` (counts), \`panel.rs\`, \`keymap.rs\` (\`ctrl-shift-m\` → \`workbench.actions.view.problems\`)
- Reference: \`.cache/code-oss/src/vs/workbench/contrib/markers/browser/media/markers.css\`, \`src/vs/editor/browser/widget/codeEditor/editor.css\` (squiggle rules)

**Interfaces:**
- Produces:
  - \`Diagnostics::set(&mut self, uri: Uri, version: Option<i32>, items: Vec<lsp_types::Diagnostic>)\`
  - \`for_path(&self, path: &Path) -> &[lsp_types::Diagnostic]\`
  - \`counts(&self) -> (usize /* errors */, usize /* warnings */)\`
  - \`at(&self, path: &Path, pos: Position) -> Vec<&lsp_types::Diagnostic>\`, used by hover (Task 5).
  - Severity colours are \`editorError.foreground\`, \`editorWarning.foreground\` and \`editorInfo.foreground\`. Hint draws nothing (\`shortcut:\` comment).
  - \`Unnecessary\` text is drawn at \`editorUnnecessaryCode.opacity\`; \`Deprecated\` text is struck through.

- [ ] **Step 1: Write the failing tests**

\`\`\`rust
#[test] fn publish_replaces_previous_and_empty_clears() {}
#[test] fn counts_errors_and_warnings_across_files() {}
#[test] fn range_past_end_of_line_is_clamped_not_dropped() {}
#[gpui::test] fn squiggle_runs_carry_the_severity_colour(cx) {} // through the element's TextRun underline
#[gpui::test] fn problems_rows_group_by_file_sorted_by_severity_then_position_and_click_reveals(cx) {}
#[gpui::test] fn status_bar_shows_counts_and_clicking_it_opens_problems(cx) {}
\`\`\`

- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement.** Squiggles use gpui \`UnderlineStyle { wavy: true, thickness: px(1.), color }\` on the affected runs. A Problems row is 22 px: a severity codicon (\`error\`/\`warning\`/\`info\`), the message, the source and code dimmed, and \`[Ln x, Col y]\` (1-based). Measure the rest from \`markers.css\`.
- [ ] **Step 4: Run the tests and gates.** Then compare one rust-analyzer error side by side with VS Code (\`sbs\`).
- [ ] **Step 5: Commit.** \`feat(workbench): LSP diagnostics, Problems tab and status-bar counts\`

---

### Task 4: Server edits, Format Document and format on save

**Files:**
- Create: \`crates/lsp/src/edits.rs\`
- Create: \`crates/workbench/src/lsp/apply.rs\`
- Modify: \`keymap.rs\` (\`shift-alt-f\` → \`editor.action.formatDocument\`), \`settings.rs\` (\`editor.formatOnSave\`), the save path in \`editor_area\`, \`lsp/mod.rs\` (capabilities: formatting)

**Interfaces:**
- Produces:
  - \`edits::to_buffer_edits(buffer: &Buffer, edits: &[lsp_types::TextEdit]) -> Result<Vec<edoctsur_text::Edit>, EditError>\`: clamps every position with \`Buffer::clamp\` and returns \`Err(EditError::Overlap)\` instead of overlapping edits.
  - \`apply::apply_workspace_edit(edit: lsp_types::WorkspaceEdit, cx) -> Result<(), String>\`:
    - \`changes\` and \`documentChanges\` text edits both apply;
    - files that aren't open open as non-preview tabs and stay dirty;
    - each document's edits are one undo step;
    - a resource operation (create/rename/delete) rejects the whole edit with a message, and nothing is applied (\`shortcut:\` comment).
  - The Task 1 router answers \`workspace/applyEdit\` with this function.
  - \`format_document(view, cx) -> Task<()>\` uses \`FormattingOptions\` from \`EditOptions\` (\`tab_size\`, \`insert_spaces\`).

- [ ] **Step 1: Write the failing tests**

\`\`\`rust
#[test] fn edits_past_the_end_are_clamped() {}
#[test] fn overlapping_edits_are_rejected_not_panicking() {}
#[gpui::test] fn format_applies_as_one_undo_step(cx) {}
#[gpui::test] fn format_result_for_an_older_version_is_dropped(cx) {}
#[gpui::test] fn format_on_save_formats_then_saves(cx) {}
#[gpui::test] fn format_on_save_still_saves_when_the_server_errors_or_times_out(cx) {} // timeout from settings; tests use 200 ms
#[gpui::test] fn format_on_save_with_a_keystroke_in_between_saves_without_formatting(cx) {}
#[gpui::test] fn workspace_edit_with_a_resource_operation_changes_nothing(cx) {}
\`\`\`

- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests and gates.**
- [ ] **Step 5: Commit.** \`feat(workbench): apply server edits, Format Document and format on save\`

---

### Task 5: Hover

**Files:**
- Create: \`crates/workbench/src/markdown.rs\` (pulldown-cmark → gpui elements), \`crates/workbench/src/hover.rs\`
- Modify: \`editor_view/element.rs\` (mouse rest timer), \`Cargo.toml\` (\`pulldown-cmark = { version = "0.13", default-features = false }\`)
- Reference: \`.cache/code-oss/src/vs/editor/contrib/hover/browser/hover.css\`, \`src/vs/base/browser/ui/hover/hoverWidget.css\`, \`src/vs/base/browser/markdownRenderer.ts\` (which elements it shows)

**Interfaces:**
- Produces:
  - \`markdown::render(text: &str, code_font: &EditorFont, cx: &App) -> AnyElement\`. It renders:
    - paragraphs, bold, italic and inline code;
    - fenced code tokenized with the fence language's grammar (\`SyntaxGlobal\`);
    - lists, horizontal rules, and links as coloured text.
    
    HTML is dropped. The hover and suggest-details widgets reuse it.
  - The hover widget shows diagnostics at the position (\`Diagnostics::at\`) above the server's hover content, separated by a rule, as VS Code does.

- [ ] **Step 1: Write the failing tests**

\`\`\`rust
#[test] fn markdown_blocks_and_inline_styles() {} // paragraphs, **b**, *i*, \`c\`, fenced rust, list, ---
#[test] fn markdown_drops_html() {}
#[gpui::test] fn resting_300ms_on_a_word_requests_hover_and_shows_it_above_the_word(cx) {}
#[gpui::test] fn moving_away_or_typing_hides_hover_and_a_late_reply_is_dropped(cx) {}
#[gpui::test] fn hover_on_a_squiggle_shows_the_diagnostic_even_without_a_server_reply(cx) {}
\`\`\`

- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement.** Colours: \`editorHoverWidget.background\`, \`.border\` and \`.foreground\`; \`textLink.foreground\`; \`textCodeBlock.background\`. The hover sits above the word, or below it when there is no room. Its maximum size comes from \`hover.css\`.
- [ ] **Step 4: Run the tests and gates.** Compare a rust-analyzer hover with VS Code's (\`sbs\`).
- [ ] **Step 5: Commit.** \`feat(workbench): LSP hover with Markdown\`

---

### Task 6: Go to definition, implementation, type definition; References view

**Files:**
- Create: \`crates/workbench/src/references.rs\` (side-bar view)
- Modify: \`keymap.rs\`, \`editor_view/element.rs\` (ctrl+hover link underline, ctrl+click), \`editor_area/mod.rs\` (open at a range), \`side_bar.rs\`
- Reference: \`.cache/code-oss/extensions/references-view/\` (view layout), \`src/vs/editor/contrib/gotoSymbol/browser/link/goToDefinitionAtPosition.css\`

**Interfaces:**
- Produces:
  - Commands:
    - \`editor.action.revealDefinition\` (\`f12\`);
    - \`editor.action.goToImplementation\` (\`ctrl-f12\`);
    - \`editor.action.goToTypeDefinition\` (no key);
    - \`editor.action.goToReferences\` (\`shift-f12\`) and \`references-view.findReferences\` (\`shift-alt-f12\`). Both fill the References view.
  - One result opens it and selects its range. Several results open the first and fill the References view (\`shortcut:\` VS Code peeks; peek comes with the diff editor).
  - \`EditorArea::open_at(&mut self, path: PathBuf, range: Range, window, cx)\`
  - References view: results grouped by file, each row showing the line text with the match highlighted (\`list.highlightForeground\`); clicking a row reveals it.

- [ ] **Step 1: Write the failing tests**

\`\`\`rust
#[gpui::test] fn f12_with_one_location_opens_and_selects_it(cx) {}
#[gpui::test] fn location_links_use_target_selection_range(cx) {}
#[gpui::test] fn several_results_open_the_first_and_list_all_in_references(cx) {}
#[gpui::test] fn ctrl_click_goes_to_definition_and_plain_click_does_not(cx) {}
#[gpui::test] fn a_location_in_an_unopened_file_with_a_space_in_its_path_opens_it(cx) {}
\`\`\`

- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests and gates.**
- [ ] **Step 5: Commit.** \`feat(workbench): go to definition, implementation and references\`

---

### Task 7: Completion

**Files:**
- Create: \`tools/golden/fuzzy.mjs\`, \`crates/editor/tests/golden/fuzzy.json\`, \`crates/editor/src/fuzzy.rs\`
- Create: \`crates/workbench/src/suggest.rs\` (model + widget)
- Modify: \`keymap.rs\` (\`ctrl-space\` → \`editor.action.triggerSuggest\`), \`editor_view/mod.rs\` (key routing while the widget is open), \`lsp/mod.rs\` (capabilities: completion)
- Reference: \`.cache/code-oss/src/vs/editor/contrib/suggest/browser/media/suggest.css\`, \`suggestWidget.ts\` (\`getLayoutInfo\`), \`src/vs/base/common/filters.ts\` (\`fuzzyScore\`, behaviour only)

**Interfaces:**
- Produces:
  - \`fuzzy::fuzzy_score(pattern: &str, word: &str, first_match_can_be_weak: bool) -> Option<(i32, Vec<u32> /* matched UTF-16 offsets */)>\`. It must equal Code-OSS \`fuzzyScore(pattern, pattern.toLowerCase(), 0, word, word.toLowerCase(), 0, {firstMatchCanBeWeak, boostFullMatch: true})\` on every golden case.
  - The \`SuggestModel\` sort order: score descending, then \`sortText ?? label\` ascending, then label.
  - The widget: 430 px wide, 12 rows, row height = editor line height. Each row shows a \`symbol-*\` codicon per \`CompletionItemKind\`, the label with matched characters in \`editorSuggestWidget.highlightForeground\`, and the detail dimmed.
  - The focused item's documentation opens on \`ctrl-space\` (a details pane on the right, rendered with \`markdown::render\`).

- [ ] **Step 1: Write the golden generator.** \`node tools/golden/fuzzy.mjs .cache/code-oss crates/editor/tests/golden\` writes about 300 \`{pattern, word, weak, score, matches}\` cases. Patterns come from prefixes, camelCase humps and typos of the identifiers in the colorize fixtures.

- [ ] **Step 2: Write the failing tests**

\`\`\`rust
#[test] fn fuzzy_matches_code_oss_on_every_golden_case() {}
#[gpui::test] fn typing_a_word_char_requests_after_10ms_and_trigger_characters_request_at_once(cx) {}
#[gpui::test] fn no_quick_suggestions_inside_strings_or_comments(cx) {} // token kinds from the TextMate cache
#[gpui::test] fn typing_refilters_locally_and_an_incomplete_list_is_re_requested(cx) {}
#[gpui::test] fn enter_and_tab_accept_text_edit_and_additional_text_edits_as_one_undo_step(cx) {}
#[gpui::test] fn accept_applies_at_every_cursor_with_the_same_prefix(cx) {}
#[gpui::test] fn escape_closes_and_a_reply_for_an_older_version_is_dropped(cx) {}
\`\`\`

- [ ] **Step 3: Run them to see them fail.**
- [ ] **Step 4: Implement.** Capabilities: \`completionItem.snippetSupport = false\`, \`documentationFormat = [markdown, plaintext]\`, \`resolveSupport.properties = ["documentation", "detail"]\`. Resolve the focused item only.
- [ ] **Step 5: Run the tests and gates.** Compare the widget with VS Code's (\`sbs\`) on a Rust file.
- [ ] **Step 6: Commit.** \`feat(workbench): LSP completion with Code-OSS fuzzy matching\`

---

### Task 8: Signature help

**Files:**
- Create: \`crates/workbench/src/parameter_hints.rs\`
- Modify: \`keymap.rs\` (\`ctrl-shift-space\` → \`editor.action.triggerParameterHints\`), \`lsp/mod.rs\` (capabilities)
- Reference: \`.cache/code-oss/src/vs/editor/contrib/parameterHints/browser/parameterHints.css\`

**Interfaces:**
- Produces: the widget, above the cursor. It shows the active signature with the active parameter in bold and \`editorHoverWidget.highlightForeground\`, a \`1/3\` overload counter with up/down arrows, and the parameter docs rendered with \`markdown::render\`.

- [ ] **Step 1: Write the failing tests**

\`\`\`rust
#[gpui::test] fn trigger_character_opens_and_retrigger_character_updates(cx) {}
#[gpui::test] fn up_down_cycle_overloads_and_escape_closes(cx) {}
#[gpui::test] fn active_parameter_from_signature_overrides_the_top_level_one(cx) {}
#[gpui::test] fn moving_out_of_the_call_closes(cx) {} // empty or null reply closes
\`\`\`

- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement.** Up and down go to the widget only while it shows more than one signature.
- [ ] **Step 4: Run the tests and gates.**
- [ ] **Step 5: Commit.** \`feat(workbench): signature help\`

---

### Task 9: Rename

**Files:**
- Create: \`crates/workbench/src/rename.rs\` (inline input box)
- Modify: \`keymap.rs\` (\`f2\` → \`editor.action.rename\`), \`lsp/mod.rs\` (capabilities: \`prepareSupport\`)
- Reference: \`.cache/code-oss/src/vs/editor/contrib/rename/browser/renameWidget.css\`

**Interfaces:**
- Consumes: \`apply::apply_workspace_edit\` (Task 4).
- Produces: \`f2\` sends \`prepareRename\` when the server supports it; otherwise it uses the word at the cursor. An input box appears over the symbol with the old name selected. Enter sends \`textDocument/rename\`; Escape cancels. An error or a null result shows the server's message under the box.

- [ ] **Step 1: Write the failing tests**

\`\`\`rust
#[gpui::test] fn f2_opens_the_box_on_prepare_rename_range_with_text_selected(cx) {}
#[gpui::test] fn prepare_rename_error_shows_message_and_no_box(cx) {}
#[gpui::test] fn enter_applies_the_workspace_edit_across_two_files_one_unopened(cx) {}
#[gpui::test] fn escape_cancels_without_a_request(cx) {}
\`\`\`

- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests and gates.**
- [ ] **Step 5: Commit.** \`feat(workbench): rename symbol\`

---

### Task 10: Code actions

**Files:**
- Create: \`crates/workbench/src/code_actions.rs\` (light bulb + action menu)
- Modify: \`keymap.rs\` (\`ctrl-.\` → \`editor.action.quickFix\`), \`editor_view/element.rs\` (gutter light bulb), \`lsp/mod.rs\` (capabilities: \`codeActionLiteralSupport\` with every kind, \`isPreferredSupport\`, \`resolveSupport.properties = ["edit"]\`)
- Reference: \`.cache/code-oss/src/vs/editor/contrib/codeAction/browser/lightBulbWidget.css\`, \`src/vs/platform/actionWidget/browser/actionWidget.css\`

**Interfaces:**
- Consumes: \`apply_workspace_edit\` (Task 4); \`Diagnostics::at\` (Task 3) for the request's \`context.diagnostics\`.
- Produces:
  - Requests are debounced 250 ms after the cursor moves.
  - A \`lightbulb\` codicon appears in the gutter when quick fixes exist, and \`lightbulb-autofix\` when one is preferred.
  - \`ctrl-.\` or a click on the bulb opens the menu, grouped by kind (Quick Fix, Refactor, Source).
  - Choosing an action resolves it if it has no edit, applies the edit, then runs its command with \`workspace/executeCommand\`. A server \`workspace/applyEdit\` during that command is applied through Task 4.

- [ ] **Step 1: Write the failing tests**

\`\`\`rust
#[gpui::test] fn bulb_shows_for_quick_fixes_at_the_cursor_and_hides_when_none(cx) {}
#[gpui::test] fn choosing_an_action_applies_its_edit_then_runs_its_command(cx) {}
#[gpui::test] fn an_action_without_edit_is_resolved_first(cx) {}
#[gpui::test] fn server_apply_edit_during_execute_command_is_applied_and_answered_applied_true(cx) {}
\`\`\`

- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests and gates.**
- [ ] **Step 5: Commit.** \`feat(workbench): code actions and light bulb\`

---

### Task 11: Semantic highlighting

**Files:**
- Create: \`tools/golden/semantic-scopes.mjs\` → \`assets/semantic-token-scopes.json\` (generated, with attribution in \`assets/NOTICE.md\`, git-ignored like \`color-registry.json\`, and built by the same asset script)
- Create: \`crates/syntax/src/semantic.rs\`
- Modify: \`crates/theme/src\` (parse \`semanticHighlighting\` and \`semanticTokenColors\` through the theme \`include\` chain), \`editor_view/syntax.rs\` (overlay), \`lsp/mod.rs\` (capabilities: \`semanticTokens.requests.full = true\`, every standard type and modifier)

**Interfaces:**
- Produces:
  - \`semantic::decode(data: &[u32], legend: &lsp_types::SemanticTokensLegend) -> Vec<(u32 /* line */, u32 /* start */, u32 /* len */, String /* type */, Vec<String> /* modifiers */)>\`
  - \`semantic::style(theme: &Theme, token_theme: &TokenTheme, ty: &str, modifiers: &[String], language: &str) -> Option<TokenStyle>\`. It tries the theme's \`semanticTokenColors\` first, with VS Code's selector rules (\`type.modifier:language\`, most specific wins). Then it falls back to the default scope map from \`semantic-token-scopes.json\`, matched against \`tokenColors\`. Returns \`None\` when neither matches; the TextMate colour stays.
  - Semantic colours are on only when \`editor.semanticHighlighting.enabled\` is \`true\`, or \`"configuredByTheme"\` with the theme's \`semanticHighlighting: true\` (Dark 2026 through \`dark_modern.json\`). The full token set is requested 300 ms after the last change; results for an older version are dropped.

- [ ] **Step 1: Write the golden generator.** \`node tools/golden/semantic-scopes.mjs .cache/code-oss assets\` dumps the default token-type and modifier → TextMate scope map from Code-OSS's token classification registry (data, not logic).

- [ ] **Step 2: Write the failing tests**

\`\`\`rust
#[test] fn decode_relative_positions_and_modifier_bits() {}
#[test] fn theme_semantic_token_colors_beat_the_scope_fallback() {}
#[test] fn selector_with_modifier_and_language_is_more_specific() {}
#[test] fn unknown_type_keeps_the_textmate_colour() {}
#[gpui::test] fn semantic_overlay_recolours_a_rust_macro_and_drops_stale_results(cx) {}
\`\`\`

- [ ] **Step 3: Run them to see them fail.**
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Run the tests and gates.** Compare a Rust file with VS Code + rust-analyzer side by side (\`sbs\`); colours should match token for token.
- [ ] **Step 6: Commit.** \`feat(workbench): LSP semantic highlighting\`

---

### Task 12: Real-server smoke tests and report

**Files:**
- Create: \`crates/workbench/tests/real_servers.rs\` (\`#[ignore]\`)
- Create: \`docs/look/languages.md\`

- [ ] **Step 1: Write ignored tests.** Each one skips with a message when its server is not on \`PATH\`:
  - rust-analyzer: diagnostics and hover on a temp cargo project;
  - clangd: diagnostics on a temp \`.c\` file;
  - gopls: definition on a temp module;
  - basedpyright: completion on a temp \`.py\` file.
- [ ] **Step 2: Run them.** \`cargo test -p edoctsur-workbench --offline --test real_servers -- --ignored\`. Record which servers ran.
- [ ] **Step 3: Write \`docs/look/languages.md\`:**
  - what works per server;
  - the side-by-side captures from Tasks 3, 5, 7 and 11;
  - the \`shortcut:\` list (full sync, hint squiggles, peek, resource operations);
  - the PENDING OWNER checks: install basedpyright and the JSON/CSS/HTML servers (\`npm i -g basedpyright vscode-langservers-extracted\`), then a day of Rust and C++ editing.
- [ ] **Step 4: Run the gates. Commit.** \`docs: Languages report\`
