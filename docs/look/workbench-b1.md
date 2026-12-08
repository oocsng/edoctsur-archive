# Workbench B1: acceptance

Date: 2026-12-07 · Plan: `docs/superpowers/plans/2026-12-07-workbench-b1.md` · Debug build, Windows 11, display scale 100%, Text size 125%.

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

## Other scales

Done on 2026-12-08, with both apps running side by side the whole time:
- Text size 100% and 150% (Accessibility). Both apps rescale live without a restart.
- Display scale 150% with Text size 100%, applied live, and with a cold start of edoctsur.
- Display scale 150% with Text size 125% (1.875 in total).

At every scale these match VS Code:
- the table of contents hides below 700 px, including on first open;
- the dropdown has the same rows, row height and bottom edge;
- the validation box is as wide as its input and clipped to the list;
- the context menu opens at the click;
- the Keyboard Shortcuts rows and column weights are the same (0.3 / 0.2 / 0.35 / 0.15).

Found, outside B1, then fixed:
- **Title bar at a narrow logical width:** the menu bar ran under the command center. At 100% this cut off "Help". At 1.875 the command center also covered "Edit" and the window buttons. Now, as in Code-OSS:
  - the command center is 38% of the width, at most 600 px, and shrinks to keep clear of the window buttons;
  - menus that do not fit move into a "…" button (menubar `updateOverflowAction`);
  - when a quarter or fewer of the menus would fit, a single ☰ button holds them all.
  - Difference: clicking a menu name in the "…" or ☰ list shows its entries in place of the list. Code-OSS opens a fly-out submenu. edoctsur also switches to "…" later than VS Code, because its title bar has no app icon, back and forward buttons or layout buttons.

Found, small:
- **Hover tooltip:** the tooltip on a Keyboard Shortcuts row could stay on screen while its context menu was open. Fixed: the rows attach no tooltips while a context menu is open. gpui keeps a tooltip whose element is covered after it shows (a TODO in its `div.rs`).

## Tested by a person (2026-12-08)

- **Telex IME:** passes in the editor, Find and Replace, the Search view, the command palette, Settings search, the Font Family input and Keyboard Shortcuts search.
- **Define-keybinding widget:**
  - Ctrl+W, Ctrl+Shift+P and Alt+F4 are recorded and not run;
  - Ctrl+Shift alone (the UniKey toggle) records nothing;
  - Alt+Tab away and back leaves no stuck Alt;
  - Win+. opens the emoji panel.
- **Win+J was recorded as a bare "j".** Saving it bound `j` to Toggle Panel. Fixed: key names now keep Win, so a Win combo never runs a binding meant for the bare key. `keybindings.json` now reads `win+`, `meta+` and `cmd+` as the Windows key, as VS Code does on Windows. The widget records Win combos, and they dispatch. Windows still takes some Win combos (Win+., Win+E) before the app sees them.
- **Win keys after the fix:**
  - Win+J in the widget records nothing and saves nothing;
  - `"key": "win+j"` in `keybindings.json` is skipped, with a warning on stderr only and no notice in the window, and Ctrl+J still works;
  - Win+J in the editor types "j", as a plain Windows text box does;
  - record-keys search showed `"win-j"` and now shows `"win+j"`.
- **Modifiers pressed alone:** VS Code shows "ctrl+shift" and "alt" in the widget. edoctsur showed nothing. Fixed: edoctsur now shows them as an unfinished chord, which the next key replaces, as Code-OSS `printKeybinding` does. Enter on an unfinished chord saves it as the key, as VS Code does. For example, `"ctrl+shift"` is saved for Toggle Panel, plus a `-` entry that removes Ctrl+J. `keybindings.json` now reads modifier-only keys. Neither app fires them: in VS Code 1.143, a `"ctrl+shift"` binding did nothing when Ctrl+Shift was pressed (checked with a clean profile), and edoctsur gets no key-down for modifiers alone.
- **Modifier order:** labels and `keybindings.json` now use Code-OSS's order (ctrl, shift, alt, win). For example, "shift+alt+f" was written "alt+shift+f".
- **Telex "aa" in the widget (left as is):** VS Code shows "unknown" and edoctsur shows a Backspace. Both come from the keys UniKey injects.

## Needs a person

- **Two monitors with different scales:** drag the window from one to the other. Only one monitor was connected for the tests.
