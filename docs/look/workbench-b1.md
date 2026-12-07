# Workbench B1: acceptance

Date: 2026-12-07 · Plan: `docs/superpowers/plans/2026-12-07-workbench-b1.md` · Debug build, Windows 11, 125% display scale.

## Gates

- `cargo test --workspace --offline`: 556 passed, 0 failed, 7 ignored.
- `cargo clippy --workspace --all-targets --offline -- -D warnings`: clean.
- Golden tests against Code-OSS 1.143.1: JSON edits (`setProperty` plus formatting, 54 cases) and Settings search matching and ranking.

## Side by side with VS Code

Done on 2026-12-07. edoctsur ran with a scratch user folder, and VS Code 1.143.1 with a clean scratch profile. Both were open on the same scratch folder at 1200x800. In VS Code, `workbench.editor.useModal` was set to `off` so that Settings opens as a tab, as it does in edoctsur. Each app ran the whole flow, one after the other. Widths in VS Code were read through the DevTools protocol.

Matched VS Code already:
- **`settings.json` text:** toggling Find: Loop writes `"editor.find.loop": false`, and toggling it back removes the key. A color theme pick writes the theme's settings id.
- **`keybindings.json` text:** byte for byte the same as VS Code for:
  - Ctrl+B defined on View: Toggle Panel Visibility, which also writes the `-` entry for Ctrl+J;
  - Remove on the user row;
  - Reset, which leaves `[]`.
- **Number validation:** the message reads "Value must be less than or equal to 100.", and an invalid value is not written.
- **Keyboard Shortcuts editor:**
  - the define-keybinding widget;
  - record-keys mode with the "Recording Keys" badge;
  - the order and enablement of the context menu entries;
  - the "-" shown for an empty When.

Fixed after the comparison:
- **TOC at narrow width:** on first open at a narrow width, the table of contents stayed visible. It now hides below 700 px, as in Code-OSS's `layoutSplitView`. The cause was that the first frame measured the window, not the editor.
- **User tab:** it now has the Modern UI pill style (on by default in VS Code), and the rule under the header is gone. The gap between a setting's title and its description matches VS Code's measured 23 px.
- **Setting links:** a link to a setting outside our schema now reads "Files: Auto Save", not `files.autoSave`.
- **Validation message:** it floats under its input box at the input's width (200 px for numbers, 420 px for text) and covers the rows below, clipped to the list. It used to push them down at full width.
- **Gear menu:** Reset Setting is always enabled, followed by a separator, as in Code-OSS.
- **No-op edits:** an edit that changes nothing writes nothing. Resetting a setting that is not set no longer saves an open `settings.json` that has unsaved changes, and no longer creates a missing file.
- **Dropdown:**
  - color themes are sorted by label (ICU collation, as `localeCompare` does);
  - every option shows its value as dim detail text, and the default value has a "default" tag on the right;
  - the list stays inside the window (32 px bottom margin), scrolls, and keeps the focused row in view;
  - it opens upward when fewer than 3 rows fit below.
- **Command ids:** they use the editor font at 90%, as `.command-id.code` does.
- **Removed default:** a command whose only default keybinding was removed shows Source "User", and Reset is enabled on it. This is Code-OSS's `isDefault` rule for unbound commands.
- **Context menu key labels:**
  - "Add Keybinding..." shows Enter on an unbound row;
  - "Remove Keybinding" shows Del.

Differences left:
- **Opening style:** VS Code 1.143 opens Settings and Keyboard Shortcuts as a centered modal by default (`workbench.editor.useModal` is `"some"`). edoctsur opens them as editor tabs.
- **Settings:**
  - only the 24 supported settings are listed, so search counts are lower ("theme": 3 against 22);
  - no Workspace tab and no "Backup and Sync Settings" button;
  - no clear or filter buttons in the search box.
- **Settings table of contents:** groups are always expanded. VS Code shows them collapsed, with chevrons.
- **Gear menu:** no Copy Setting as URL and no Apply Setting to all Profiles.
- **Dropdown:** no visible scrollbar.
- **Keyboard Shortcuts:**
  - matched key chips are not highlighted when searching by key;
  - fewer commands, so "2 existing commands have this keybinding" for Ctrl+B in VS Code reads "1" here.
- **Menus:**
  - File > Preferences is a heading with the entries listed under it, not a submenu;
  - the Manage menu has only Command Palette, Settings and Keyboard Shortcuts.

## Needs a person

- **Typing with an IME** (for example Vietnamese Telex) in the search boxes and setting inputs. The test script pastes text, because synthetic keys go through the IME.
- **Look and feel at other display scales.** The tests ran only at 125%.
- **Defining keys that the OS or IME takes first** in the define-keybinding widget, such as Alt+Tab, Win combinations and the IME toggle.
