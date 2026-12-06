# Shell acceptance report

Build: release, commit at the end of Task 10 (see `git log`). Machine: Windows 11, 1920x1080 at 100 % (gpui reports DPI 96). Folder open: this repo. Window: 1440x900 (outer 1456x908 with the 8 px invisible frame; the screenshots below are cropped to the 1440x900 client area).

Reference: the installed VS Code 1.143.1 (same version as the pinned Code-OSS), default 2026 Dark theme, started with a throw-away profile (`--user-data-dir` and `--extensions-dir` in the temp folder, settings `chat.disableAIFeatures`, `telemetry.telemetryLevel: off`, `workbench.startupEditor: none`, `--disable-workspace-trust`) and `--force-device-scale-factor=1`. Without that flag VS Code drew at about 1.25x on this machine (activity bar about 60 px instead of 48), which breaks a 1:1 comparison; edoctsur has no such scaling. Built-in extensions were left on. No personal settings or extensions were used.

## Tests

- `cargo test --workspace`: 97 passed, 0 failed.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean. (Fixed one lint in `spikes/gpui-probe` to get there.)

## Measurements

Method (`PowerShell`, scratch script outside the repo): start the process, poll the window every 10 ms. "Window" = main window handle exists. "First content" = the window shows at least 6 distinct colours on a 24x14 sample grid. "Status bar painted" = the pixel in the middle of the status bar equals the 2026 Dark status bar colour (`#191a1b`). The last one is the closest thing to "the workbench is on screen". Each run is a cold start of a new process; 3 runs each. RAM: working set and private bytes summed over the process tree 8 s after opening 5 files: `.gitignore`, `Cargo.lock`, `Cargo.toml`, `LICENSE`, `README.md` by double click in edoctsur; `README.md`, `Cargo.toml`, `LICENSE`, `.gitignore`, `rust-toolchain.toml` through the CLI in VS Code (small text files either way).

| | edoctsur | VS Code 1.143.1 |
|---|---|---|
| Window handle exists | 406 / 417 / 470 ms | 282 / 317 / 325 ms |
| First content | 429 / 459 / 548 ms | 308 / 354 / 412 ms |
| Status bar painted | 606 / 640 / 658 ms | 688 / 810 / 2662 ms |
| Working set after 5 files | 105 MB (1 process) | 1504 MB (8 processes) |
| Private bytes after 5 files | 117 MB | 1271 MB |

Reading against the spec ("Startup to an editable file: well under VS Code's. Idle RAM without the extension host: well under VS Code's"):

- RAM: met by a wide margin, about 14x lower.
- Startup: **not met by this measure.** edoctsur is about even with VS Code on a warm disk cache (0.61-0.66 s against 0.69-0.81 s, VS Code's 2.7 s run is an outlier), and VS Code's window and first pixels come earlier. The gpui spike measured 283-304 ms for a bare first frame, so about 300 ms is ours (theme load, font registration, folder listing, 14 views). Not profiled yet. The measure is crude: it polls screenshots (about 20-40 ms per poll) and does not time "editable file" separately.
- Numbers are one machine, three runs. They are not a benchmark.

## Screenshots (1440x900, this repo, README.md active)

| edoctsur | VS Code 1.143.1 (reference) |
|---|---|
| ![edoctsur](shell-edoctsur.png) | ![VS Code](shell-vscode.png) |

The tab order and one file (`Cargo.lock` against `rust-toolchain.toml`) differ because VS Code's files were opened through the CLI.

## Visible differences

Layout numbers match (title bar 35, activity bar 48, side bar 300, tabs 35, status bar 22, list rows 22, line height 19) and the 2026 Dark colours resolve. What differs:

1. **Card layout.** VS Code 1.143 draws the side bar, editor and right bar as rounded cards with a gap; edoctsur draws flat parts with 1 px borders.
2. **Right bar.** VS Code shows an empty secondary side bar (Chat is disabled but the bar stays); edoctsur has none.
3. **Title bar.** VS Code has the logo, back/forward arrows, a wider command centre and four layout-toggle icons; edoctsur has the menus, a narrower command centre box (not clickable) and the window buttons.
4. **Explorer.** VS Code: title "Explorer" with a "..." action, folder row with four action icons, Seti-style file icons, collapsed Outline and Timeline panes. edoctsur: "EXPLORER" in capitals, uppercase bold folder row, no icons, no actions, no extra panes. Row height, indent and chevrons match.
5. **Tabs.** VS Code: file icons, breadcrumb row under the tabs, split/more actions at the right. edoctsur: text tabs, close or dirty dot, no breadcrumbs, no actions. The active top border and the italic preview title are there in both.
6. **Editor.** VS Code wraps Markdown, colours `# edoctsur` and `docs/spikes/`, shows a minimap and a thin scrollbar. edoctsur: no wrap (one long line scrolls sideways), no syntax colours, no minimap, a 14 px slider always visible. Gutter width, line numbers, Consolas 14 px, line highlight and cursor match.
7. **Status bar.** VS Code: branch, sync, language "Markdown" with a brace icon, no coloured remote block. edoctsur: coloured remote block, "Plain Text", no branch. Ln/Col, Spaces, UTF-8, LF match.
8. **Menus.** File, Edit... open on click in both; only File, View and Appearance have items in edoctsur.

All of these are known and belong to the next plan (Look) or later, except 1 and 3, which are choices still open.

## Deviations from the plan

- No native title-bar fallback was needed: gpui's `window_control_area` works on Windows for drag, minimise, maximise and close.
- The reference VS Code needed `--force-device-scale-factor=1` (see above).
- Window size is 1440x900 logical; the measured outer rectangle is 1456x908 because of the invisible 8 px frame.
- The dirty-prompt check (Task 10 step 3) was driven through the native dialogs by a script, not by hand: Cancel, Don't Save, read-only save error and window close were all exercised. See the ledger for the outputs.

## PENDING OWNER

These are not claimed as passed.

1. **Telex typing in the editor.** Run `target\release\edoctsur.exe .`, double-click `README.md`, switch the keyboard to Vietnamese Telex, type `tieesng Vieejt`. Expect "tiếng Việt" with the word being composed underlined until you press space, Backspace after "ế" to remove the whole composed character, and Ctrl+Z to undo a whole word at once. I could not drive a real IME from a script, so none of this has been seen working.
2. **Task Manager RAM.** Open Task Manager, Details tab. Start edoctsur on this folder, open 5 small files, wait 10 s, read "Memory (active private working set)" for `edoctsur.exe`. Do the same for VS Code (sum all `Code.exe` rows, or use the Processes tab group total). My scripted numbers above use working set and private bytes, which are not the same counters.
3. **Look sign-off.** Say whether the eight differences above are acceptable for the shell, or which ones to fix before Look.
