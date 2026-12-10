# Workbench B2: terminal acceptance

Date: 2026-12-10 · Plan: `docs/superpowers/plans/2026-12-10-workbench-b2-terminal.md` · Release build, Windows 11, display scale 100%, Text size 125%.

## Gates

- `cargo test --workspace --offline`: 613 passed, 0 failed, 7 ignored.
- `cargo clippy --workspace --all-targets --offline -- -D warnings`: clean.
- Golden tests against Code-OSS 1.143.1: the terminal settings schema and defaults, the ANSI colour registry, and the xterm.js screen model.

## Side by side with VS Code

Done on 2026-12-10. edoctsur ran with a scratch user folder, and VS Code 1.143.1 with a clean scratch profile (default profile Git Bash). Both were open on the same scratch git folder at 1184x792. A script drove each app in turn with the same keys, clicks, wheel notches, drags and window resizes, and took screenshots.

Matched VS Code already:
- **Cell grid:** 9 px cells and a 22 px row pitch; a 66-character prompt spans 591 px in both, and glyphs sit at the same offsets in their cells. The grid is bottom-aligned in the pane.
- **Columns and rows:** `tput cols` and `stty size` follow Code-OSS's formula (width less the 20 px left padding and the 10 px scrollbar, divided by the cell width). They update after a window resize (44, then 55 columns) and after a panel sash drag (15 to 20 rows). In a `stty size` loop that was running during a window resize, every line printed after the resize showed the new size, in both apps.
- **Output flood:** `time seq 1 100000` takes 8.4 s, against 8.7 s in VS Code, and the window stays responsive. Both keep 1000 lines of scrollback.
- **Wheel:** 3 lines per notch in the normal buffer, as in VS Code.
- **`less`:** the alternate screen opens and leaves the shell's screen as it was on `q`.
- **Selection:** a drag selection, then Ctrl+C, copies `alpha beta`. A double-click selects `bar` in `foo(bar)`, using the word separators. A right-click on a selection copies it.
- **Paste:** pasting two lines with Ctrl+V or a right-click uses bracketed paste: the shell shows both lines highlighted and runs neither.
- **Several terminals:** Ctrl+Shift+` opens a second terminal and shows the tabs list on the right. Ctrl+PageDown moves to the next terminal.
- **Exit:** `exit` closes the terminal. `exit 3` gives "The terminal process "…\bash.exe '--login', '-i'" terminated with exit code: 3."
- **Processes:** after the window closes, none of the shells the app started is running, nor a background `sleep 600 &`. A killed terminal's `bash.exe` ends too.

Fixed after the comparison:
- **Cell metrics** (`a159765`): the cell width, the row height and the glyph baseline now follow xterm.js's measurements at Chromium's device pixel ratio, and the grid is bottom-aligned. Before this, rows were taller and glyphs sat higher than in VS Code.
- **Wheel in the alternate screen** (`4c66115`): one arrow key per wheel event, as in xterm.js's `MouseService`. It used to send one per line, so `less` moved 3 lines per notch instead of 1. Checked in the app: two notches in `less` now move it 2 lines.
- **Tab titles** (`4c66115`): a terminal is named after its shell executable (`bash`), Code-OSS's default `${process}` title. It used to show the title the shell sets (`UCRT64:/…`), which Code-OSS shows only for `${sequence}`.
- **Sash focus** (`50d3546`): dragging the panel or side bar sash keeps the keyboard where it was. Before, the drag took focus off the terminal, so typing went nowhere.
- **Kill focus** (`28954b3`): killing a terminal (the trash button, the tabs list or the command) focuses the next one, as Code-OSS's `killInstance` does. Before, no terminal was focused after the trash button.
- **Last terminal** (`9d29133`): closing the last terminal hides the panel, as Code-OSS's `terminal.integrated.hideOnLastClosed` does by default. Before, an empty panel stayed open. The setting itself is not offered; it is fixed at its default.

## Differences left

- **Non-zero exit:** VS Code closes the terminal and shows an error notification with an "Open Help" button. edoctsur keeps the terminal and prints the same message in it, because there is no notification service yet.
- **Panel header:** VS Code shows the profile picker, split, maximize and close actions. edoctsur has New Terminal and Kill Terminal only.
- **Tab icons:** VS Code shows the profile's icon (the Git logo for Git Bash); edoctsur shows the plain terminal icon. Code-OSS can also change `${process}` while a program runs; edoctsur's title stays fixed.
- **Shell integration:** command decorations in the gutter, sticky scroll and scrollbar markers are not built.
- **Reflow:** wrapped lines are not re-joined when the terminal gets wider; xterm.js re-joins them.
- **Not built:** mouse-tracking modes, the cursor blink, and `terminal.integrated.minimumContrastRatio`.
- **Selection drift:** a selection can move while output trims the scrollback.
- **Layout:** the panel and side bar default sizes differ from VS Code. This was already so before the terminal work.

## Left to the owner

- Vietnamese typing through UniKey Telex in the terminal (preedit and commit). The automated keys can't drive the IME.

Note: in both apps, the first key typed right after a window resize or a sash drag was sometimes lost (`lear` for `clear`). It was not traced.
