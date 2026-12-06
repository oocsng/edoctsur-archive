# Languages: acceptance

Date: 2026-12-07 · Plan: `docs/superpowers/plans/2026-12-06-languages.md` · Windows 11.

## Gates

- `cargo test --workspace --offline`: 428 passed, 0 failed, 7 ignored (2 release-only benchmarks and 5 real-server smoke tests).
- `cargo test -p edoctsur-workbench --offline --test real_servers -- --ignored`: 5 passed (3 ran live, 2 skipped cleanly).
- `cargo clippy --workspace --all-targets --offline -- -D warnings`: clean.

## Real-server smoke tests

Smoke tests live in `crates/workbench/tests/real_servers.rs` (`#[ignore]`). Each test resolves its server from `PATH` + `PATHEXT` and probes `--version` (or `version` for `gopls`), skipping cleanly with a message when the server is missing or unusable.

| Server | Status | What ran |
|---|---|---|
| `clangd` | Ran live | `clangd_diagnostics` and `clangd_features` on a temp C project (`main.c`) |
| `gopls` | Ran live | `gopls_definition` on a temp Go module (`go.mod` + `main.go`) |
| `rust-analyzer` | Skipped cleanly | Rustup component missing; `rust_analyzer_diagnostics_and_hover` printed a skip line and passed |
| `basedpyright` | Skipped cleanly | `basedpyright-langserver` not on `PATH`; `basedpyright_completion` printed a skip line and passed |
| `vscode-json-language-server`, `vscode-css-language-server`, `vscode-html-language-server` | Not installed | Covered by `edoctsur-lsp` resolver tests and fake-server tests only |

## Features checked live against clangd

Checked end to end through `LanguageServers` (`initialize`, `initialized`, `textDocument/didOpen`, feature requests, `shutdown`, `exit`) on a temporary C file:

- **Diagnostics:** `textDocument/publishDiagnostics` reported an error diagnostic on undeclared identifiers.
- **Hover:** `textDocument/hover` on a function call returned hover text for `add_nums`.
- **Go to definition:** `textDocument/definition` from a call site resolved to the definition on line 0.
- **References:** `textDocument/references` returned both the declaration and the call site.
- **Formatting:** `textDocument/formatting` returned text edits that converted via `edoctsur_lsp::edits::to_buffer_edits` and applied cleanly to `Buffer`.
- **Completion:** `textDocument/completion` after prefix `add_` returned `add_nums`.
- **Signature help:** `textDocument/signatureHelp` inside `add_nums(1, 2)` returned the `add_nums` signature.
- **Rename:** `textDocument/prepareRename` returned the symbol range, and `textDocument/rename` returned edits for both declaration and call site.
- **Code actions:** `textDocument/codeAction` on a typo diagnostic returned a quick-fix `CodeAction`.
- **Semantic highlighting:** `textDocument/semanticTokens/full` returned encoded token data that decoded through `edoctsur_syntax::semantic::decode` with `function` tokens.

## Known limits and `shortcut:` items

- **Full-text sync only:** `didChange` sends the entire document; incremental sync is deferred (`crates/workbench/src/lsp/mod.rs`).
- **Diagnostics stay pinned until republished:** diagnostics do not shift with local edits until the server publishes a fresh list.
- **Hint-severity diagnostics draw nothing:** no 2 px dotted underline is drawn for `Hint` (`crates/workbench/src/editor_view/element.rs`).
- **No `workspace/semanticTokens/refresh`:** server-initiated semantic token refreshes are not handled.
- **No semantic token delta:** only `textDocument/semanticTokens/full` is requested.
- **Code action menu has no scroll:** long lists of code actions do not scroll.
- **Rename box has no clipboard:** copy/cut/paste are not wired in the inline rename input.
- **Parameter-hint chevrons are display only:** overload switching uses Up/Down keys; above/below placement uses a `3 * line_height` heuristic without measuring widget height (`crates/workbench/src/parameter_hints.rs`).
- **No inline peek widget:** multiple definition/reference locations open the References view instead (`crates/workbench/src/references.rs`); long lines in that view are shown whole.
- **No resource operations in workspace edits:** `create`, `rename` and `delete` file operations reject the whole `WorkspaceEdit` without applying partial changes (`crates/workbench/src/lsp/apply.rs`).

## Open items

- **PENDING OWNER:** install `rust-analyzer` (`rustup component add rust-analyzer`), `basedpyright` and the JSON/CSS/HTML servers (`npm i -g basedpyright vscode-langservers-extracted`), then re-run `cargo test -p edoctsur-workbench --offline --test real_servers -- --ignored`.
- Checked by eye in the edoctsur window with clangd: squiggles and Problems counts, hover, completion with match highlights, parameter hints, F2 rename, light bulb and quick fix, semantic colours (Dark+, on against off).
- **PENDING OWNER:** side-by-side visual checks against VS Code for diagnostics, hover, completion and semantic highlighting (Tasks 3, 5, 7 and 11).
- **PENDING OWNER:** a day of Rust and C++ editing in edoctsur.
