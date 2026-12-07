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
- **Search across files:** Ctrl+Shift+F "KEYMAP" reports "111 results in 21 files" (113 in 22 at the side-by-side below, after later commits added matches). Nothing comes from `target/` or `.cache/`. Each match has its own row, and long lines are cut before the match as in VS Code.
- **`keybindings.json`:** the file was written while edoctsur was running. Within about two seconds, the removed Ctrl+J did nothing and Ctrl+B toggled the panel.

## Fixed during review

- Palette entries for editor commands did nothing. They now go through `EditorView::run_command`.
- An include glob could bring back gitignored files. Include globs no longer override `.gitignore`.
- Search results showed one row per line, starting at the beginning of the line. They now show one row per match, cut like Code-OSS's `MatchImpl.preview` does.

## Side by side with VS Code

Done on 2026-12-07: edoctsur and a clean VS Code profile (Dark 2026), both open on this repo at 1200x800, received the same keys, and the screenshots were compared.

Matched VS Code already:
- Quick Open "app.rs": same order, same highlights.
- Palette "tog pan": same highlights and key chips.
- Find "fn": "1 of 38".
- Search "KEYMAP": "113 results in 22 files", same file order and same previews.

Fixed after the comparison:
- The quick input sat below the title bar. It now opens 6 px from the window top, over the command center.
- Find selects the current match and centres it when it is off screen. It used to put a caret and scroll the least it could.
- Go to Line always centres the target line.
- Go to Line shows its prompt as the highlighted list row, not as grey text.
- Ctrl+H focuses the Replace box when the find box has focus, or when it seeds the search from a one-line selection.
- The Replace box is as wide as the find box, with its buttons right after it.
- A long file name in the Search view no longer pushes the count badge out of the row. Names and previews end in "…".
- A text box shows its selection only while focused.
- The status bar shows the selection like VS Code: "Ln 80, Col 31 (26 selected)", "2 selections (6 characters selected)", "2 selections".
- Search view file rows show the name first and cut the folder first, as VS Code does.
- A click on the command center in the title bar did nothing on Windows: the title-bar drag area under it took the click. It now opens Quick Open.

Differences left:
- Find on a match a few lines from the bottom: VS Code centres it because sticky scroll (on by default) adds 5 lines of margin above and 4 below a reveal. edoctsur has no sticky scroll, so it acts like VS Code with sticky scroll off and does not scroll.
- The default sidebar is wider in edoctsur (443 px against 368 px at this size). This predates Workbench A.
- No preserve-case toggle in Replace.
- No row action buttons: the palette gear, and Open to the Side in Quick Open.
- No "Open in editor" link in the Search view.
- No breadcrumbs, sticky scroll or minimap.
- No "Toggle Maximized Panel" command.
- The Explorer does not dim gitignored folders.

## Known limits

- **Not built in this plan:** symbol search in Quick Open (`@`, `#`), the Search Editor, search and replace history, preserve case, the replace preview diff, persistent palette history, `args` in keybindings, and find matches in the overview ruler.
- **Regex:** lookarounds and backreferences are not supported, because the `regex` crate has neither. They are reported as an invalid pattern.
- **`when` clauses:** only a subset is supported (`!`, `&&`, `||`, parentheses, `==`, `!=`). An entry using `=~`, `in` or comparisons is skipped with a warning.
- **Search view:** results appear when the search finishes, not as they arrive. Replace All writes closed files on the UI thread.
- **Find in Selection:** the selection range does not move with edits made while the option is on.
- **Shortcut labels:** the shortcuts shown in the palette and the menus come from the default keymap, not from `keybindings.json`.

## Pending owner

- Telex typing in the find box and the Search box.
