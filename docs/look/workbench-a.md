# Workbench A: acceptance

Date: 2026-12-07 · Plan: `docs/superpowers/plans/2026-12-07-workbench-a.md` · Release build, Windows 11.

## Gates

- `cargo test --workspace --offline`: 487 passed, 0 failed, 7 ignored.
- `cargo clippy --workspace --all-targets --offline -- -D warnings`: clean.
- Golden tests against Code-OSS 1.143.1: the command palette filter (300 cases), Quick Open ranking and highlights (150 queries over a recorded file list) and replace patterns (200 cases).

## Checked live

Run in the release build on this repo, with an empty profile. Keys were sent by script and the results read from screenshots.

- **Command palette:** Ctrl+Shift+P, typing "tog pan" lists "View: Toggle Panel Visibility" with "Tog" and "Pan" highlighted and the Ctrl+J chips. Enter toggles the panel.
- **Quick Open:** Ctrl+P "edview" lists the files in `crates/workbench/src/editor_view` with the folder as description and "file results". Enter opens `mod.rs`.
- **Go to Line:** Ctrl+G ":40" moves the cursor to line 40.
- **Find and replace:** Ctrl+F "fn" shows "2 of 47" and highlights the matches. Ctrl+H shows the replace row. Escape closes the widget.
- **Search across files:** Ctrl+Shift+F "KEYMAP" reports "111 results in 21 files". Nothing comes from `target/` or `.cache/`. Each match has its own row, and long lines are cut before the match as in VS Code.
- **`keybindings.json`:** the file was written while edoctsur was running. Within about two seconds, the removed Ctrl+J did nothing and Ctrl+B toggled the panel.

## Fixed during review

- Palette entries for editor commands did nothing. They now go through `EditorView::run_command`.
- An include glob could bring back gitignored files. Include globs no longer override `.gitignore`.
- Search results showed one row per line, starting at the beginning of the line. They now show one row per match, cut like Code-OSS's `MatchImpl.preview` does.

## Known limits

- **Not built in this plan:** symbol search in Quick Open (`@`, `#`), the Search Editor, search and replace history, preserve case, the replace preview diff, persistent palette history, `args` in keybindings, and find matches in the overview ruler.
- **Regex:** lookarounds and backreferences are not supported, because the `regex` crate has neither. They are reported as an invalid pattern.
- **`when` clauses:** only a subset is supported (`!`, `&&`, `||`, parentheses, `==`, `!=`). An entry using `=~`, `in` or comparisons is skipped with a warning.
- **Search view:** results appear when the search finishes, not as they arrive. Replace All writes closed files on the UI thread.
- **Find in Selection:** the selection range does not move with edits made while the option is on.
- **Shortcut labels:** the shortcuts shown in the palette and the menus come from the default keymap, not from `keybindings.json`.

## Pending owner

- A side-by-side look against VS Code for the quick input, the find widget and the Search view.
- Telex typing in the find box and the Search box.
