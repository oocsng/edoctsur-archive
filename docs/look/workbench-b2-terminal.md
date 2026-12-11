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

## Differences closed after B2

Each item below was rechecked side by side with VS Code in a release build, using the same scratch profile, folder and driver script. Gates on `main` at `a56e2ce`: 687 passed, 0 failed; clippy clean.

- **Non-zero exit** (`45ae5a2`): the terminal closes and an error toast says "The terminal process "…\bash.exe '--login', '-i'" terminated with exit code: 3." with Open Help, as in VS Code. There are now notification toasts, a status-bar bell and a notification center.
- **Panel header** (`5130751`): the profile label, New Terminal with the profile dropdown, Split, Kill, More Actions, Maximize and Hide. Split terminals sit side by side with sashes; the tabs list marks a group with ┌ └.
- **Tab icons and titles** (`5130751`): the Git Bash icon, and the title follows the process running in the shell, as Code-OSS's process-tree check does.
- **Shell integration** (`701a572`, `d1ad80c`): Code-OSS's `shellIntegration-bash.sh` is injected. You get gutter circles (blue for success, red for an error, a hollow circle at the prompt), scrollbar markers, and sticky scroll that keeps the prompt's colours. Ctrl+Up and Ctrl+Down jump between commands, and Go to Recent Directory and Run Recent Command are added. `~/.bashrc` aliases still load.
- **Terminal emulation** (`c5a3f22`): reflow on resize, the mouse-tracking modes, cursor blink, minimum contrast ratio 4.5, and the selection now follows scrollback trims.
- **Layout defaults** (`91fb037`): the side bar takes min(300, width/4) and the panel height/3, from the window, as Code-OSS.
- **Terminal suggest** (`cdd1222`, `81c18dc`, `6c0323e`, `a56e2ce`):
  - the hint "Show suggestions Ctrl+Space. Start typing to dismiss or don't show this again."
  - Ctrl+Space opens the widget with "Selection Mode: Partial (Tab)", and the list flips above the cursor over the editor when the panel is short.
  - `cd` lists `./.git/`, `-`, `.`, `../` and `~` in VS Code's order, and `git ch` lists the git subcommands.

Closed after that (B4): the hint wraps word by word (`557266b`); the panel header hides tabs first, then actions, into "..." menus, with the toolbar separator (`96ba652`, `f355fc3`); all 115 Code-OSS command specs ship as data under `assets/terminal/specs`, generated by `tools/terminal-specs/convert.mjs` (`2dee717`, `23a4bc8`); a spec applies only when its command is a builtin or on PATH (`b551f91`). Gates: 697 passed at `814fdd4`.

Still different:
- With Git Bash from MSYS2 (UCRT64), VS Code lists no PATH programs at the command position: it reads the shell's colon-separated PATH and splits it on `;` (`pathExecutableCache.ts`). We list them. This is a VS Code bug, left unmatched.
- VS Code's initial hint advertises Copilot CLI ("Type copilot to use Copilot CLI"); ours shows the suggestions hint, as Code-OSS does without the Copilot extension.
- The "+ v" menu has no JavaScript Debug Terminal or Agent Host entries: in VS Code they come from extensions (js-debug, agent host) that need a debugger and an extension host.

### B5 and B6

Closed since the list above, each checked side by side or by tests:
- Every spec generator in Code-OSS terminal-suggest is ported, including programs and network (npm registry, cargo metadata, brew, gh, yarn, pnpm, apt, kill, lsof, ssh, and more), with `parserDirectives.alias` for git, gh and yarn. Generators run off the UI thread. A test fails if a generator in the specs has no hook.
- File suggestions use Code-OSS order and file icons; hidden system files are listed, as VS Code does.
- Suggest rows keep the label whole and end the detail with "…".
- Terminal find widget, sash grips and tabs list styling.
- Panel menus: "+ v" and "..." open at their buttons, show keybinding labels, hide the button tooltip while open, and list the Code-OSS items: Run Active File, Run Selected Text, New Terminal Window, Run Task..., Configure Tasks..., Start Dictation.
- Profiles follow Code-OSS detection: pwsh hides Windows PowerShell, WSL distros are listed (build check, `wslpath`), the default profile is stored in `terminal.integrated.profiles.windows`.
- After a split, the pane that lost focus keeps the initial hint.
- Terminals in the editor area, moving between panel and editor, and New Terminal Window as a compact auxiliary window (title bar actions, working pin).
- Tasks: `tasks.json`, Run Task / Run Build Task / Run Test Task / Configure Tasks quick picks, task terminals with the echo and reuse lines, problem matchers into Problems, npm/tsc/gulp/grunt/jake detection.
- Dictation through Windows speech recognition (no extension needed). Only a fake speech provider is tested; live microphone use is unchecked.

## Left to the owner

- Vietnamese typing through UniKey Telex in the terminal (preedit and commit). The automated keys can't drive the IME.

Note: the first key lost after a window resize, in both apps, comes from the test driver. To bring the window forward again, it taps Alt, and that swallows the next key. It is not an app bug.
