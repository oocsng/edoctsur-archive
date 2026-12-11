# Workbench B2b: settings importers acceptance

Release build, run against copies of a real VS Code profile and a real Zed config in a scratch `APPDATA`/`USERPROFILE` pair. The real folders were only read, to make the copies.

## Gates

- `cargo test --workspace --offline`: 807 passed, 0 failed.
- `cargo clippy --workspace --all-targets --offline -- -D warnings`: clean.

## First run

With no edoctsur User folder, startup opens "Import settings from another editor?" listing VS Code and Zed (with their folders) and "Don't Import".

## Import from VS Code

Profile: 65 settings, 1 keybinding, 2 snippet files, 33 extensions.
- `settings.json`: every source key has the same value after import (compared as parsed JSON).
- `keybindings.json`: every source entry is there.
- Both snippet files copied.
- Extensions: 25 installed from Open VSX. The other 8, each in the report with its reason:
  - 4 covered by a built-in language server (rust-analyzer, clangd, Go, PowerShell); they are on Open VSX, but edoctsur ships their servers.
  - 3 Microsoft-only (Pylance, C/C++ and its extension pack), with the open replacement named.
  - 1 not on Open VSX (checked by hand: Open VSX answers 404).
- The report opens in an untitled Markdown tab.

## Import from Zed (command palette)

Config: 14 top-level settings, no keymap. 7 mapped into `settings.json` (fonts, font size, fallbacks, terminal font, minimap, cursor blink, format on save); the rest are in the report as having no equivalent, and the theme as not installed.

## Sources untouched

After both imports, every copied source file has the same SHA-1 and modified time as before.

## Not checked

- Themes and icon themes from installed extensions after a restart (needs a folder open; not looked at).
- Keymap mapping on a real Zed `keymap.json` (the config used has none; covered by unit tests).
