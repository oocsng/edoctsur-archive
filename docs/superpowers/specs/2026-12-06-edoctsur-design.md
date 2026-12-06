# edoctsur — design

Date: 2026-12-06 · Status: draft for approval · Repo: https://github.com/oocsng/edoctsur (empty)

## Intent

A code editor that **looks and feels like VS Code** but is written in Rust: fast to start, light on RAM.
Built by one person as a side project they will **use every day** and put on their **CV**.
Other Rust editors (Zed, Lapce, Helix) were rejected because they look too different from VS Code.

Reference: a local install of VS Code 1.143.1. It is a behaviour/look reference only. Its bundled JS is under Microsoft's product licence and is not used.

**The repository ships a fresh, default-configured editor.** No personal settings, keybindings or extension lists are committed. The owner imports their own VS Code setup locally, with the same importer every user gets. *(Owner's decision.)*

### Reference extension set (compatibility tests)

A typical developer setup, used to drive and test extension support:
- Languages: C/C++ (clangd, clang-format, CMake), Rust (rust-analyzer), Python (black, debugpy), Java (jdtls stack, Gradle/Maven), Go, PowerShell.
- Workbench: Material Icon Theme, indent-rainbow, Error Lens, Code Spell Checker, trailing-spaces, rainbow-csv, Marp, PDF viewer.

## Goals

1. Looks like VS Code: same layout, metrics, colours, icons, and the same keybindings and command palette.
2. Fast: native GPU UI. No JavaScript in the UI process. Extension JS runs in a separate process that starts only when needed.
3. Daily-usable for the owner's languages through **built-in** LSP and DAP clients.
4. Runs open-licence VS Code extensions from Open VSX, through three layers (below).
5. A codebase the owner can show on a CV: their own editor code, not a fork.
6. **The everyday feature set of a normal developer using VS Code**, with no "v1/v2" cut. *(Owner's decision.)* Work goes in the build order below until all of it is done.
7. **Import settings from another editor.** *(Owner's decision.)* Offered on first run and from the command palette. It writes only to the user's local edoctsur config directory and never touches the source editor.
   - **VS Code family** (VS Code, VSCodium, Cursor, Windsurf, Code-OSS): one importer, because they share a format; only the profile path differs. It copies `settings.json`, `keybindings.json` and `snippets/`, and installs every listed extension that Open VSX has. A report lists what it couldn't bring over, with open replacements where they exist (Pylance → basedpyright).
   - **Zed:** `settings.json` and `keymap.json`, using a mapping table from Zed setting names and actions to VS Code ones. Unmapped entries go in the report. Zed extensions are not converted.
   - **Other editors** (JetBrains, Sublime, Vim/Neovim, …): not yet. Each importer is a separate source module, so more can be added when there's demand. *(My call.)*

### Everyday feature set

- **Editor:** multi-cursor, find/replace, folding, bracket matching and colourising, auto-close, auto-indent, snippets, sticky scroll, breadcrumbs, outline, word wrap, diff editor, merge-conflict resolution.
- **Workbench:** command palette, quick open, search across files, file explorer, split editors and editor groups, Problems, Output, Terminal and Debug Console panels, status bar, Settings UI and JSON, Keyboard Shortcuts UI and JSON, a theme picker, an Extensions view (Open VSX gallery), workspace trust, multi-root workspaces, hot exit and session restore.
- **Languages:** completion, hover, signature help, diagnostics, go to definition/references/implementation, rename, code actions, formatting and format on save, semantic highlighting, inlay hints.
- **Run and debug:** `tasks.json`, `launch.json`, breakpoints, stepping, watch, call stack, debug console, a test explorer.
- **Source control:** git changes view, staging, commit, branches, inline change markers in the gutter, blame on hover.
- **Project tooling** (through extensions, see below): CMake Tools, Java project/Gradle/Maven, the Python interpreter and venv picker, test explorers.
- **Webviews:** Markdown preview, Marp, the PDF viewer, other extension webviews.
- **Notebooks**, through the open-licence Jupyter extension.

## Non-goals

- Microsoft-only extensions and services: Pylance, ms-vscode.cpptools, the Visual Studio Marketplace, Settings Sync, Live Share, Copilot/AI chat, and the Remote SSH/WSL/Containers extensions. Their licences forbid use outside Microsoft's VS Code. Where an open alternative exists (basedpyright, clangd, codelldb), it is used instead, and the importer says so.
- The web build.
- macOS and Linux builds, for now. Windows 11 comes first, but the code must not be needlessly Windows-specific.

## Anti-goals (failure even if it works)

- Startup or idle RAM in the same range as VS Code.
- Looks noticeably different from VS Code in normal use.
- **Code copied from Zed, Lapce, Helix or another editor.** gpui is used only as a dependency. Editor, workbench and widget code is written for this project. *(Owner's explicit rule.)*
- JavaScript running in the UI process.
- VS Code's name or logo used as edoctsur's own branding.

## Constraints

- Rust stable (1.100 on the dev machine), Windows 11, MSVC toolchain.
- UI framework: **gpui** (crates.io, Apache-2.0), used as a library. *(Owner's decision.)* Pin a crates.io version. If crates.io lags behind, pinning a Zed git revision is fine. No fork. If a gpui bug blocks progress, fix it in a `[patch]` checkout, written by us. gpui's own examples count as Zed code: don't copy them. *(My call.)*
- Extension host: **VS Code's real extension host built from Code-OSS source (MIT)**, run on Node. *(Owner's decision.)* Pin one Code-OSS tag, matching the reference install (1.143.x).
- Node: the system Node (v24 on the dev machine). Whether to bundle Node is decided when packaging comes up.
- Licence: Code-OSS assets may be reused with attribution: the default themes, built-in grammars, language configurations, CSS metric values and the extension host. Codicons are CC-BY-4.0.
- **Code-OSS logic is a reference, not a source.** *(Owner's decision.)* Behaviour-critical parts are written fresh in Rust: the TextMate tokenizer, when-clause and keybinding resolution, cursor and word movement, Enter and auto-indent rules, auto-closing, snippet parsing. Each is checked by golden tests: the Code-OSS implementation runs in Node on recorded inputs, and the Rust output must match. TypeScript is never translated line by line.

## Approaches considered

### Extension support

- **Built-in LSP/DAP only, no extensions.** Fast, but rejected: the owner wants open-licence VS Code extensions too.
- **Hybrid (chosen).** Built-in language support, plus declarative extensions read natively, plus a lazily started extension host for extensions that run code.

### What runs inside the extension host

- **A. A hand-written `vscode` API stand-in** over our own JSON-RPC. Quick first result, but the API is re-implemented forever and every extension finds a different gap (the Theia path).
- **B. Code-OSS's real extension host, with Rust implementing the main-thread side of its internal RPC protocol (chosen by the owner).** Extensions see the real API. Unimplemented services fail cleanly. More upfront work, and the protocol is internal and unstable, so the Code-OSS version is pinned.

### UI

- **gpui, a native GPU UI (chosen by the owner).** Proven on a large editor, with a DirectX backend on Windows. The VS Code look is rebuilt by hand. Text rendering (DirectWrite) differs very slightly from Chromium.
- **Code-OSS's real HTML workbench in WebView2 with a Rust backend.** Rejected: it keeps the heavy workbench JS, gives little speed or RAM gain, and makes "written in Rust" a weak claim.
- **iced, Floem or egui.** Rejected: less proven for editors, and egui's redraw-everything model makes matching VS Code exactly hard.

## Architecture

Processes:

```
edoctsur.exe (Rust, gpui)  ── UI, buffers, workbench, settings, extension manifests
 ├─ language servers        ── LSP over stdio (clangd, rust-analyzer, basedpyright, jdtls, gopls, …)
 ├─ debug adapters          ── DAP over stdio/TCP (debugpy, codelldb, delve, java-debug)
 ├─ shells                  ── ConPTY (Git Bash by default)
 └─ node extensionHost.js   ── Code-OSS extension host, started on first activation of a code extension
                               RPC: Code-OSS protocol over a named pipe; Rust implements the MainThread* side
```

### Three extension layers

1. **Built-in (Rust).** LSP client, DAP client, terminal, git, file explorer, search, formatting. When the built-in layer handles a language, extensions that only wrap that language's server (rust-analyzer, vscode-clangd, Go) **do not activate**. A fixed list in the build says which extension IDs are covered.
   - Built-in languages: C/C++ (clangd), Rust (rust-analyzer), Python (basedpyright), Go (gopls), JSON/CSS/HTML (the standalone vscode-*-language-servers), PowerShell (PowerShellEditorServices). Built-in debuggers: codelldb, debugpy, delve.
   - **Java is the exception.** It goes through the redhat.java extension in the extension host, because the Gradle, Maven, test and debug extensions depend on its API. *(My call.)*
2. **Declarative (Rust reads `package.json` contributions; no JS).** Colour themes, icon themes, TextMate grammars, snippets, language configuration, keybindings, configuration defaults. Code-OSS's built-in extensions (themes, grammars) ship in this form.
3. **Code (Node extension host, lazy).** Activation events are evaluated in Rust. Node starts only when an extension in this layer has to activate.

**Project tooling goes through extensions, not built-in code.** *(My call.)* CMake Tools, the Java pack, the Python environments extension and test explorers already exist as open-licence extensions on Open VSX. They aren't on the hot path, so running them in the extension host costs no editing speed and saves rebuilding each one.

MainThread services are implemented in this order, each driven by real extensions:
1. commands, configuration, document and editor sync, decorations, diagnostics, language providers, status bar, output channel, messages, quick pick (indent-rainbow, trailing-spaces, Error Lens, Code Spell Checker, rainbow-csv);
2. tree views, tasks, terminals, workspace file system, file watchers, debug configuration providers, testing (CMake Tools, the Java pack, Python environments);
3. webviews and custom editors through WebView2 panels (Markdown preview, Marp, PDF);
4. notebooks (Jupyter).

Any service not yet implemented logs "not implemented" and returns an error to the extension.

Extensions install as `.vsix` files: "Install from VSIX…" for a local file, and "Install by ID", which downloads the latest version from the Open VSX API. Extension dependencies and extension packs are resolved at install time. *(My call.)* A browsable Extensions view (Open VSX gallery) is part of the everyday feature set.

Code-OSS's built-in extensions that run code (JSON, Markdown, …) use a standalone language server as a built-in LSP where one exists (for example `vscode-json-language-server`). The rest run in the extension host. *(My call.)*

### Look fidelity

- Workbench colours come from the theme's colour keys (`editor.background`, `sideBar.background`, …). The default theme is the reference install's default, Code-OSS's "2026 Dark" (`2026-dark.json`, which includes `dark_modern.json` → `dark_plus.json` → `dark_vs.json`).
- Metrics come from Code-OSS's CSS (35px tabs, 22px list rows, 48px activity bar, 22px status bar, and so on). Measure each from the pinned tag; don't guess.
- Icons: the codicons font, plus icon themes from layer 2 (Material Icon Theme).
- Syntax colours: a **TextMate tokenizer written for this project** on Oniguruma regexes (`onig` crate), plus LSP semantic tokens. Tree-sitter is not used for colouring, because VS Code's colours come from TextMate scopes.
- Settings and keybindings use VS Code's file formats and key names (JSONC `settings.json`, `keybindings.json`), so the owner can copy theirs over. Unknown keys are ignored.

### Code ownership rule

Workspace crates are this project's own code. Third-party crates are allowed for well-defined standards and data structures: rope, regex, JSON/JSONC, LSP/DAP type definitions, the VT escape parser, ConPTY bindings, archive/zip. No gpui widget libraries (gpui-component and similar): widgets are built here.

## Build order

No version cuts. Work goes in this order, and each step leaves a runnable editor.

- **Spike: extension host (throwaway).** A Rust stub launches the pinned Code-OSS extension host on Node, completes the init handshake, and activates indent-rainbow far enough to receive its decoration calls.
  - Pass: go on with B. Fail or too costly: stop and decide with the owner (fallback: approach A).
- **Spike: gpui on Windows (throwaway).** A text input with IME (Vietnamese Telex), DirectWrite text with JetBrains Mono Nerd Font and ligatures, and a 60fps scroll over 100k lines. Any blocker goes to the owner before the shell is built. *(My call.)*
- **Shell.** Window, workbench layout, file explorer, open, edit and save, undo, multi-cursor, 2026 Dark theme, codicons.
- **Look.** TextMate tokenizer, theme scopes, declarative extensions, screenshot comparison.
- **Languages.** The LSP client and the built-in language servers.
- **Workbench.** Command palette, quick open, find/replace, search, settings and keybindings (files and UIs), terminal, the VS Code-family and Zed importers.
- **Extension host.** The real one, with the first group of MainThread services, Open VSX install, the Extensions view.
- **Run and debug.** DAP, `tasks.json`, `launch.json`, plus the second group of MainThread services (project tooling).
- **Source control.** Git view, gutter markers, diff editor, merge conflicts, blame.
- **Webviews, then notebooks.**
- **Session polish.** Hot exit and restore, multi-root workspaces, workspace trust, sticky scroll, inlay hints, anything else on the everyday list not done yet.

## Success checks

- Startup to an editable file: well under VS Code's on the same machine. Idle RAM without the extension host: well under VS Code's. Numbers to be fixed once the shell is built and measured.
- A screenshot of the same file and theme at the same window size looks the same as the reference install at normal viewing (layout, colours, icons, metrics). Font antialiasing may differ.
- The TextMate tokenizer produces the same scopes as Code-OSS's `vscode-textmate` on recorded fixtures (golden tests, generated in Node).
- The reference extension set works: indent-rainbow, trailing-spaces, Error Lens, Code Spell Checker, rainbow-csv, Material Icon Theme, CMake Tools, the Java pack, Marp, the PDF viewer.
- Importing a VS Code profile gives the same settings and keybindings and installs every open-licence extension that has an Open VSX build. Importing a Zed profile maps every setting in the table, and the report lists the rest.
- The owner uses edoctsur instead of VS Code for a week of normal work without falling back.

## Left to the builder

Crate layout; buffer and rope design; how gpui views are organised; RPC serialisation details; how Node is located; the exact pinned Code-OSS tag; LSP server configuration defaults per language.
