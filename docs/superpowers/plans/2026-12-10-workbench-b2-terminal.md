# Workbench B2a: Integrated Terminal Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A VS Code-style Terminal panel tab: shells run in ConPTY, output is drawn from our own terminal emulator, and keys, IME, copy/paste, scrollback, several terminals and the terminal settings work as in VS Code.

**Architecture:**
- A new pure crate, `edoctsur-terminal` (no gpui). It owns the screen model (grid, scrollback, alternate screen, modes), feeds bytes through the `vte` parser, encodes keys and pastes into bytes, and wraps ConPTY to spawn shells. Shell profiles are resolved here too.
- The screen model is checked against xterm.js, the emulator VS Code uses. Golden tests feed the same byte streams to `@xterm/headless` in Node (from `.cache/code-oss/node_modules`), and the Rust snapshot must match.
- The workbench gets a `TerminalView` per terminal: a gpui element that paints the grid, takes keys and IME text, and handles selection. The panel's Terminal tab shows the active terminal and, when there are two or more, a tabs list on the right.
- Keys go to the shell unless they are bound to a command in the "skip shell" set, the way Code-OSS's `commandsToSkipShell` works.

**Tech Stack:** Rust 2024, gpui (rev ce8287d), `vte` (the VT parser; new), `unicode-width` 0.2 (in the local cache; new to the workspace), `windows` 0.62 (already a dependency; new features for ConPTY). Node 24 with `@xterm/headless` 6.1.0-beta.303 and `@xterm/addon-unicode11` from `.cache/code-oss/node_modules` for goldens.

**Spec:** `docs/superpowers/specs/2026-12-06-edoctsur-design.md` (Everyday feature set → Workbench: "Terminal … panels"; Architecture → "shells ── ConPTY (Git Bash by default)"; Code ownership rule; Build order → Workbench → "terminal"). Prior plan: `docs/superpowers/plans/2026-12-07-workbench-b1.md`. The importers are a separate plan: `docs/superpowers/plans/2026-12-10-workbench-b2-importers.md`.

## Global Constraints

- Spec, verbatim: "Third-party crates are allowed for well-defined standards and data structures: rope, regex, JSON/JSONC, LSP/DAP type definitions, the VT escape parser, ConPTY bindings, archive/zip. No gpui widget libraries (gpui-component and similar): widgets are built here."
  - So `vte` parses escapes, and only that. The grid, the modes and the key encoder are ours. Don't add `alacritty_terminal`, `wezterm-term`, `vt100` or `portable-pty`.
  - `unicode-width` is read as the Unicode East Asian Width standard.
- Spec, verbatim: "Architecture … shells ── ConPTY (Git Bash by default)". This is the owner's decision and differs from VS Code, which picks PowerShell when `terminal.integrated.defaultProfile.windows` is unset.
- Spec, verbatim: "**Code-OSS logic is a reference, not a source.** … Each is checked by golden tests: the Code-OSS implementation runs in Node on recorded inputs, and the Rust output must match. TypeScript is never translated line by line." xterm.js is treated the same way.
- Spec, verbatim: "Windows 11 comes first, but the code must not be needlessly Windows-specific." ConPTY lives in one `#[cfg(windows)]` module. The screen model and key encoder are platform-free.
- Don't copy code from Zed, Lapce, Helix, Alacritty, WezTerm or gpui's examples.
- Code-OSS strings, CSS values, colour keys and defaults may be used as data. List each new source in `assets/NOTICE.md` under "Other Code-OSS data (MIT)". xterm.js (MIT) goes there too if any value is taken from it.
- Every user-visible string is Code-OSS's exact text.
- No machine-specific paths or user names in committed files.
- `vte` is not in the local cargo cache. Run `cargo fetch` once, online, after adding it. Everything after that runs `--offline`.
- Gates for every task:
  - `cargo test --workspace --offline`
  - `cargo clippy --workspace --all-targets --offline -- -D warnings`

Code-OSS 1.143 defaults this plan uses (from `terminalConfiguration.js` and `terminal.js`):

| Setting | Default |
|---|---|
| `terminal.integrated.fontFamily` | `""`: use `editor.fontFamily` |
| `terminal.integrated.fontSize` | 14 |
| `terminal.integrated.lineHeight` | 1 (multiplies the font size) |
| `terminal.integrated.cursorStyle` | `"block"`; when unfocused, `"outline"` |
| `terminal.integrated.cursorBlinking` | false |
| `terminal.integrated.scrollback` | 1000 |
| `terminal.integrated.copyOnSelection` | false |
| `terminal.integrated.rightClickBehavior` | `"copyPaste"` on Windows |
| `terminal.integrated.wordSeparators` | space and `()[]{}',"`, a backtick, then `─‘’“”\|` |
| `terminal.integrated.defaultProfile.windows` | unset (edoctsur: Git Bash, see above) |
| `terminal.integrated.profiles.windows` | the detected profiles |
| `terminal.integrated.cwd` | unset: the workspace folder, else the user's home |
| `terminal.integrated.commandsToSkipShell` | `[]`, added to `DEFAULT_COMMANDS_TO_SKIP_SHELL` (`"-id"` removes one) |
| `terminal.integrated.tabs.hideCondition` | `"singleTerminal"` |

Tabs list sizes (`TerminalTabsListSizes`): row height 22, narrow 46, wide minimum 80, default width 120.

## Review Focus

1. **The shell can't start** (Git Bash missing, a bad `path` in `profiles.windows`, a missing `cwd`). The terminal shows Code-OSS's message, "The terminal process failed to launch: …", and stays open. No panic, and the panel still works. *Test in Task 4.*
2. **Output floods in** (`seq 1 1000000`, a big `cat`). The UI stays responsive: the reader thread batches bytes and the view repaints at most once a frame. The scrollback stops at `terminal.integrated.scrollback` lines. *Test in Task 1 (cap) and Task 5 (batching).*
3. **The app closes or a terminal is killed while the shell is busy.** No `bash.exe` or `conhost.exe` is left running, and the UI doesn't hang. `ClosePseudoConsole` blocks until its output pipe is drained, so the reader keeps draining until then, and the close runs off the UI thread. *Test in Task 3.*
4. **Vietnamese Telex (IME) typing.** Composed text reaches the shell once, when committed. The keystrokes that build it are not also sent as raw keys. *Test in Task 5; the owner checks Telex by hand (scripts can't drive UniKey).*
5. **A multi-line paste.** Line ends become `\r`. With bracketed paste on (`ESC[?2004h`, which bash turns on), the text is wrapped in `ESC[200~` … `ESC[201~`. *Test in Task 2.*
6. **The panel is made tiny or the window is minimised.** Columns and rows never go below 1, because ConPTY rejects 0. *Test in Task 3.*

---

## File map

| File | Task | Responsibility |
|---|---|---|
| `tools/golden/terminal.mjs`, `crates/terminal/tests/golden/terminal.json`, `crates/terminal/tests/screen_golden.rs` | 1 | xterm.js goldens |
| `crates/terminal/src/{lib,screen,cell}.rs` | 1 | Grid, scrollback, alternate screen, modes, VT handling |
| `crates/terminal/src/input.rs` | 2 | Key and paste encoding |
| `crates/terminal/src/{pty,profiles}.rs` | 3 | ConPTY process; shell profiles |
| `tools/golden/color-registry.mjs`, `assets/color-registry.json` | 4 | The 16 `terminal.ansi*` colours |
| `crates/workbench/src/terminal/{mod,view,element}.rs` | 4, 5 | Terminal instances, the view, painting, input |
| `crates/workbench/src/{panel,commands,keymap,app,settings,title_bar}.rs` | 4, 6 | Panel tab, commands, keys, settings, menu |

---

### Task 1: Screen model, checked against xterm.js

**Files:**
- Create: `crates/terminal/Cargo.toml` (package `edoctsur-terminal`), `crates/terminal/src/{lib,screen,cell}.rs`, `crates/terminal/tests/screen_golden.rs`
- Already committed before this task (Claude runs it; agy can't run Node against `.cache`): `tools/golden/terminal.mjs` and its output `crates/terminal/tests/golden/terminal.json`
- Modify: `Cargo.lock`

**Interfaces:**
- Produces:
  - `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Color { Default, Indexed(u8), Rgb(u8, u8, u8) }`
  - `bitflags`-free `#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)] pub struct Flags(pub u16)` with consts `BOLD, DIM, ITALIC, UNDERLINE, BLINK, INVERSE, INVISIBLE, STRIKETHROUGH, OVERLINE`
  - `#[derive(Clone, Debug, PartialEq)] pub struct Cell { pub ch: char, pub combining: Option<Box<str>>, pub width: u8, pub fg: Color, pub bg: Color, pub flags: Flags }` with `pub fn text(&self) -> String`. A blank cell is `' '`, width 1; `width: 0` marks the right half of a wide char. Ordinary cells never allocate (a `String` per cell made 200k lines take 3.5 s).
  - `pub fn is_wrapped(&self, index: usize) -> bool`
  - `pub struct Screen`:
    - `pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self`
    - `pub fn advance(&mut self, bytes: &[u8])`
    - `pub fn take_responses(&mut self) -> Vec<u8>`: bytes the terminal must send back (DSR, DA)
    - `pub fn resize(&mut self, cols: u16, rows: u16)`
    - `pub fn cols(&self) -> u16`, `pub fn rows(&self) -> u16`
    - `pub fn scrollback_len(&self) -> usize`
    - `pub fn line(&self, index: usize) -> &[Cell]`: index 0 is the oldest scrollback line; `scrollback_len()..scrollback_len() + rows` is the screen
    - `pub fn cursor(&self) -> (u16, u16)` (column, row on screen); `pub fn cursor_visible(&self) -> bool`
    - `pub fn title(&self) -> &str`
    - `pub fn modes(&self) -> Modes` with `pub struct Modes { pub app_cursor: bool, pub bracketed_paste: bool, pub alt_screen: bool }`
    - `pub fn text_range(&self, start: (usize, u16), end: (usize, u16)) -> String`: line index and column, end exclusive; wrapped lines join without `\n`, trailing blanks of a hard line are dropped
- Consumes: `vte` (`vte::Parser`, `vte::Perform`), `unicode-width`.

- [ ] **Step 1 (Claude, before handing the task out): write and run the golden generator.**
  - `tools/golden/terminal.mjs <code-oss dir> <out.json>` loads `@xterm/headless` and `@xterm/addon-unicode11` (activate it and set `unicode.activeVersion = '11'`, as VS Code does).
  - Each case is `{ name, cols, rows, scrollback, input }`. `input` is a JS string with escapes. The generator writes it, waits for the write callback, then records:
    - `lines`: every buffer line, scrollback first. Each line is an array of `[text, width, fg, bg, flags]` cells, with trailing default blank cells dropped. `fg`/`bg` are `"d"`, `"i<n>"` or `"#rrggbb"`; flags are the letters `b d i u k v h s o` for bold, dim, italic, underline, blink, inverse, invisible, strikethrough, overline.
    - `cursor` `[x, y]`, `cursorVisible`, `title`, `modes` (`applicationCursorKeysMode`, `bracketedPasteMode`, alternate buffer active), and `responses` (everything `onData` emitted, as a string).
  - Cases (about 40):
    - text and wrapping at the last column; CR, LF, BS, HT, and tab stops;
    - SGR: each flag on and off, 16 colours, bright colours (`90–97`, `100–107`), 256 colours, truecolor (`38;2`, `48;2`), `0` reset, `39`/`49`;
    - cursor: CUP, CUU/CUD/CUF/CUB, CHA, VPA, CNL/CPL, DECSC/DECRC, `?25l`/`?25h`;
    - erase: ED 0/1/2/3, EL 0/1/2, ECH;
    - edit: ICH, DCH, IL, DL;
    - scrolling: SU, SD, DECSTBM with IND, RI and LF inside and outside the region;
    - `?1049h`/`?1049l` with content on both screens; `?1h`; `?2004h`; `?7l` (no autowrap);
    - wide chars (CJK, emoji) at the last column; combining marks (`e\u0301`); Vietnamese precomposed text;
    - OSC 0 and OSC 2 titles; DSR `6n` and DA `c` responses;
    - 30 lines into a 5-row, scrollback-10 terminal (the cap);
    - RIS (`ESC c`).
  - Run it, commit the generator and `crates/terminal/tests/golden/terminal.json`, and add "xterm.js (MIT), golden behaviour only" to `assets/NOTICE.md`.

- [ ] **Step 2: Write the failing test `screen_golden`.** For every case: `Screen::new(cols, rows, scrollback)`, `advance(input bytes as UTF-8)`, then assert, with the case name in the message:
  - every line equals the golden line (same trimming of trailing default blanks);
  - `cursor()`, `cursor_visible()`, `title()`, `modes()` and `take_responses()` equal the golden values.
  - Unit tests in `screen.rs`:
    - `split_utf8_across_advance`: `"é"` fed as two one-byte calls gives one cell `"é"`;
    - `resize_clamps_cursor`: cursor at (79, 23), resize to 40×10 → cursor (39, 9);
    - `text_range_joins_wrapped_lines`: 12 chars into 10 columns → `text_range((0,0),(1,2)) == "abcdefghijkl"`.

- [ ] **Step 3: Run it to make sure it fails.** `cargo test -p edoctsur-terminal --offline`: fails to compile.

- [ ] **Step 4: Implement `Screen`.**
  - Add the crate to the workspace (`crates/*` already matches). Add `vte` (latest release) and `unicode-width = "0.2"`, then `cargo fetch` once online.
  - `Screen` implements `vte::Perform`. Keep the parser in the struct so a sequence split across `advance` calls still parses.
  - Lines are a `VecDeque<Vec<Cell>>` plus a per-line `wrapped` flag. When scrollback exceeds the cap, drop the oldest line. The alternate screen has no scrollback.
  - Widths come from `unicode-width` (`UnicodeWidthChar::width`). A width-0 char joins the previous cell. A wide char that doesn't fit in the last column wraps first, as xterm does.
  - `resize` doesn't reflow wrapped lines. *shortcut: no reflow on resize; ConPTY repaints the screen after a resize, so only old scrollback keeps its old wrapping. Upgrade if users see it.*
  - Where xterm.js and this plan's description disagree, the golden wins.

- [ ] **Step 5: Run the tests.** `cargo test -p edoctsur-terminal --offline`: all pass. Then the gates.

- [ ] **Step 6: Commit.** `git commit -m "feat(terminal): screen model checked against xterm.js"`

---

### Task 2: Key and paste encoding

**Files:**
- Create: `crates/terminal/src/input.rs`

**Interfaces:**
- Produces:
  - `#[derive(Clone, Copy, Default)] pub struct KeyMods { pub ctrl: bool, pub alt: bool, pub shift: bool }`
  - `pub fn encode_key(key: &str, mods: KeyMods, app_cursor: bool) -> Option<Vec<u8>>`. `key` uses gpui's key names (`"up"`, `"enter"`, `"f5"`, `"a"`, `"space"`). `None` means the key sends nothing by itself (plain printable text comes through IME text input, Task 5).
  - `pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8>`
- Consumes: `Modes` from Task 1 (the caller passes `app_cursor` and `bracketed_paste`).

- [ ] **Step 1: Write the failing test `encodes_like_xterm`** with these pairs (`m` is xterm's modifier parameter: 1 + shift(1) + alt(2) + ctrl(4)):

| key, mods | bytes |
|---|---|
| up / down / right / left | `ESC[A` `ESC[B` `ESC[C` `ESC[D`; with `app_cursor`: `ESCOA` … `ESCOD` |
| ctrl+up | `ESC[1;5A` (`app_cursor` doesn't change it) |
| home / end | `ESC[H` `ESC[F`; with `app_cursor`: `ESCOH` `ESCOF` |
| insert / delete / pageup / pagedown | `ESC[2~` `ESC[3~` `ESC[5~` `ESC[6~` |
| shift+delete | `ESC[3;2~` |
| f1–f4 | `ESCOP` `ESCOQ` `ESCOR` `ESCOS`; ctrl+f1 → `ESC[1;5P` |
| f5–f12 | `ESC[15~` `ESC[17~` `ESC[18~` `ESC[19~` `ESC[20~` `ESC[21~` `ESC[23~` `ESC[24~`; shift+f5 → `ESC[15;2~` |
| enter / alt+enter | `\r` / `ESC\r` |
| backspace / ctrl+backspace / alt+backspace | `\x7f` / `\x08` / `ESC\x7f` |
| tab / shift+tab | `\t` / `ESC[Z` |
| escape | `ESC` |
| ctrl+a … ctrl+z | `\x01` … `\x1a` |
| ctrl+space, ctrl+2 / ctrl+[ / ctrl+\ / ctrl+] / ctrl+6 / ctrl+- | `\x00` / `ESC` / `\x1c` / `\x1d` / `\x1e` / `\x1f` |
| alt+x, alt+shift+x | `ESCx`, `ESCX` |
| a, shift+a, space | `None` (text input sends them) |

  - `paste_converts_line_ends`: `encode_paste("a\r\nb\nc", false) == b"a\rb\rc"`.
  - `paste_bracketed`: `encode_paste("x", true) == b"\x1b[200~x\x1b[201~"`.
  - `paste_strips_bracket_end`: a pasted `"\x1b[201~"` is removed from the text before wrapping, so a paste can't end bracketed mode early.

- [ ] **Step 2: Run it to make sure it fails.**
- [ ] **Step 3: Implement `input.rs`.** A table for the named keys and a rule for ctrl+letter and alt-prefixing; nothing else.
- [ ] **Step 4: Run the tests, then the gates.**
- [ ] **Step 5: Commit.** `git commit -m "feat(terminal): key and paste encoding"`

---

### Task 3: ConPTY process and shell profiles

**Files:**
- Create: `crates/terminal/src/pty.rs` (`#[cfg(windows)]`), `crates/terminal/src/profiles.rs`
- Modify: `crates/terminal/Cargo.toml` (`serde_json` 1 and `async-channel` 2, both already in the lock; `windows` 0.62 with features `Win32_Foundation`, `Win32_Security`, `Win32_Storage_FileSystem`, `Win32_System_Console`, `Win32_System_Pipes`, `Win32_System_Threading`)

**Interfaces:**
- Produces:
  - `pub struct Pty`:
    - `pub fn spawn(profile: &Profile, cwd: &Path, cols: u16, rows: u16) -> std::io::Result<(Pty, async_channel::Receiver<PtyEvent>)>` (`async-channel` 2, already in the lock)
    - `pub fn write(&self, bytes: &[u8]) -> std::io::Result<()>`
    - `pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()>`: values below 1 become 1
    - `pub fn kill(&self)`: ends the process tree and closes the pseudoconsole off the calling thread
    - `impl Drop for Pty` calls `kill`.
  - `pub enum PtyEvent { Output(Vec<u8>), Exited(Option<u32>) }`
  - `#[derive(Clone, Debug, PartialEq)] pub struct Profile { pub name: String, pub path: PathBuf, pub args: Vec<String>, pub env: Vec<(String, Option<String>)> }`
  - `pub fn windows_profiles(user: Option<&serde_json::Value>, env: &dyn Fn(&str) -> Option<String>, exists: &dyn Fn(&Path) -> bool) -> Vec<Profile>`: `user` is `terminal.integrated.profiles.windows`
  - `pub fn default_profile(profiles: &[Profile], setting: Option<&str>) -> Option<&Profile>`: `setting` is `terminal.integrated.defaultProfile.windows`

- [ ] **Step 1: Write the failing tests.**
  - In `profiles.rs` (fake `env` and `exists`):
    - `detects_like_code_oss`: with `SystemRoot=C:\Win`, the list has, in this order, "PowerShell" (only when a `pwsh.exe` is found), "Windows PowerShell" (`C:\Win\System32\WindowsPowerShell\v1.0\powershell.exe`), "Git Bash" (args `["--login", "-i"]`), "Command Prompt" (`C:\Win\System32\cmd.exe`).
    - Git Bash search order (Code-OSS `getGitBashPaths` in `terminalProfiles.js`, checked): the base folders are, in order, the folder two levels above `git.exe` found on `PATH`, `%ProgramW6432%`, `%ProgramFiles%`, `%ProgramFiles(X86)%` and `%LocalAppData%\Program` (sic: Code-OSS's text; keep it). Duplicates are dropped. For each base: `<base>\Git\bin\bash.exe`, `<base>\Git\usr\bin\bash.exe`, `<base>\usr\bin\bash.exe`. Then `%UserProfile%\scoop\apps\git\current\bin\bash.exe` and `%UserProfile%\scoop\apps\git-with-openssh\current\bin\bash.exe`. The first that exists wins. Test: `git.exe` on `PATH` at `D:\Tools\Git\cmd\git.exe` (base `D:\Tools`) and `D:\Tools\Git\bin\bash.exe` existing wins over `C:\PF\Git\bin\bash.exe`.
    - PowerShell search order (Code-OSS `enumeratePowerShellInstallations`, `base/node/powershell.js`): `<ProgramFiles>\PowerShell\<version>\pwsh.exe` (newest version first; also the other bitness's Program Files), then `%LocalAppData%\Microsoft\WindowsApps\Microsoft.PowerShell_*\pwsh.exe`, then `%UserProfile%\.dotnet\tools\pwsh.exe`, then `%UserProfile%\scoop\apps\pwsh\current\pwsh.exe`.
    - `user_profile_overrides`: `{"Git Bash": null, "My Sh": {"path": "C:\\x\\sh.exe", "args": ["-l"]}}` removes Git Bash and adds "My Sh".
    - `default_is_git_bash_then_first`: setting `None` → Git Bash when present, else the first profile; setting `"Command Prompt"` → that one; an unknown name → same as `None`.
  - In `pty.rs` (`#[cfg(windows)]`):
    - `echo_round_trip`: spawn `cmd.exe /d /q /k`, write `"echo hi-there\r"`, and within 5 s an `Output` event's text, fed through a `Screen`, shows `hi-there` on its own line.
    - `exit_code`: spawn `cmd.exe /d /c exit 3` → `Exited(Some(3))` within 5 s.
    - `kill_leaves_no_process`: spawn `cmd.exe /d /k`, take the child PID, `kill()`; within 5 s that PID no longer runs, and the call returned in under 100 ms.
    - `resize_zero_is_clamped`: `resize(0, 0)` returns `Ok`.
- [ ] **Step 2: Run them to make sure they fail.**
- [ ] **Step 3: Implement.**
  - `CreatePseudoConsole` with two anonymous pipes, `InitializeProcThreadAttributeList` with `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE`, then `CreateProcessW` with `EXTENDED_STARTUPINFO_PRESENT` and the profile's env merged into the current env (`None` removes a variable).
  - Quote the command line with the Windows argv rules (`CommandLineToArgvW` inverse).
  - A reader thread reads up to 64 KiB at a time and sends `Output`. It keeps reading until the pipe breaks, so `ClosePseudoConsole` can't block on unread output.
  - A waiter thread waits on the process handle and sends `Exited` with `GetExitCodeProcess`.
  - `kill` runs `TerminateProcess` and `ClosePseudoConsole` on a spawned thread.
- [ ] **Step 4: Run the tests, then the gates.**
- [ ] **Step 5: Commit.** `git commit -m "feat(terminal): ConPTY process and shell profiles"`

---

### Task 4: Terminal instances in the panel

**Files:**
- Create: `crates/workbench/src/terminal/mod.rs`
- Modify: `crates/workbench/src/{panel,settings,app,lib}.rs`, `crates/workbench/Cargo.toml` (`edoctsur-terminal`), `tools/golden/color-registry.mjs` and `assets/color-registry.json` (Claude regenerates them first), `assets/settings/schema.json` (Claude regenerates it if the new keys are missing)

**Interfaces:**
- Produces:
  - `pub struct TerminalSettings { pub font_family: Option<Vec<String>>, pub font_size: f32, pub line_height: f32, pub cursor_style: CursorStyle, pub cursor_blinking: bool, pub scrollback: usize, pub copy_on_selection: bool, pub right_click: RightClick, pub word_separators: String, pub default_profile: Option<String>, pub profiles: Option<serde_json::Value>, pub cwd: Option<PathBuf>, pub commands_to_skip_shell: Vec<String> }` in `settings.rs`, read the way the existing `*Settings` structs are, with `Default` = the table in Global Constraints.
  - `pub enum CursorStyle { Block, Line, Underline }`, `pub enum RightClick { CopyPaste, Default, Paste, SelectWord, Nothing }`
  - `pub struct TerminalInstance { pub id: u64, pub title: String, pub screen: Screen, pub pty: Option<Pty>, pub exit: Option<String> }`
  - `pub struct Terminals { pub list: Vec<Entity<TerminalView>>, pub active: usize }` on `Workbench`, with:
    - `pub(crate) fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>)`
    - `pub(crate) fn kill_terminal(&mut self, index: usize, cx: &mut Context<Self>)`
  - `TerminalView` is created here with only output handling and a plain painted grid. Task 5 adds input and selection.
- Consumes: Tasks 1–3.

- [ ] **Step 1 (Claude, before handing the task out):** add `terminalColorRegistry.js` to the imports in `tools/golden/color-registry.mjs`, regenerate `assets/color-registry.json`, and check that `terminal.ansiBlack` … `terminal.ansiBrightWhite` resolve for Dark 2026 (`terminal.ansiRed` = `#cd3131`). If `assets/settings/schema.json` lacks the `terminal.integrated.*` keys above, regenerate it.
- [ ] **Step 2: Write the failing tests** (gpui `TestAppContext`, a fake shell: `cmd.exe /d /q /k` through a `profiles.windows` entry in a temp user dir, as `keybindings_editor` tests do):
  - `terminal_tab_creates_first_terminal`: clicking the "Terminal" panel tab with no terminals creates one, and its title becomes the shell executable's name (`cmd`), Code-OSS's default `${process}` tab title.
  - `output_reaches_screen`: writing `echo b2-ok\r` shows `b2-ok` in the view's screen within 5 s.
  - `exit_zero_closes`: `exit` closes the terminal and the list becomes empty.
  - `exit_nonzero_notifies_and_closes`: `exit 3` disposes the terminal and shows an Error notification toast `The terminal process "{0}" terminated with exit code: {1}.` (Code-OSS `terminalInstance.ts`, checked) with an "Open Help" action. `{0}` is the command line: the path, then the args as `'a', 'b'`, e.g. `The terminal process "C:\Windows\System32\cmd.exe '/d', '/q', '/k'" terminated with exit code: 3.`; with no args it is just the path.
  - `launch_failure_message`: a profile whose path doesn't exist shows `The terminal process failed to launch: A native exception occurred during launch (Cannot create process, error code: 2).`; a `terminal.integrated.cwd` that doesn't exist shows `The terminal process failed to launch: Invalid starting directory "{cwd}", review your terminal.integrated.cwd setting.` (both Code-OSS texts, checked). Nothing panics.
  - `settings_defaults`: an empty `settings.json` gives the defaults table; `"terminal.integrated.fontSize": 16` gives 16.
  - `ansi_colors_from_theme`: `Color::Indexed(1)` paints `terminal.ansiRed`; `Indexed(16..=255)` uses the xterm 256-colour cube and grey ramp.
- [ ] **Step 3: Run them to make sure they fail.**
- [ ] **Step 4: Implement.**
  - `panel.rs`: `panel_tab == 3` renders the active `TerminalView`, filling the panel body.
  - Each `TerminalView` owns a `TerminalInstance`. A task reads `PtyEvent`s, drains everything queued into `Screen::advance`, writes `take_responses()` back to the pty, and calls `cx.notify()` once per batch.
  - `cwd`: `terminal.integrated.cwd` if set, else the open folder, else `%USERPROFILE%`.
  - Cell size comes from the terminal font: `fontFamily` (else the editor's), `fontSize`, and `lineHeight × fontSize`. Resizing the panel computes cols and rows from the body size minus 20 px left padding (Code-OSS `terminal.css`: "All terminals have at least 20px left padding") and calls `Screen::resize` and `Pty::resize`.
  - Colours: `terminal.background` (falls back to `panel.background`), `terminal.foreground`, `terminal.ansi*`, `terminalCursor.foreground`, `terminal.selectionBackground`. Bold text uses the bright variant of colours 0–7 (`drawBoldTextInBrightColors` true).
  - Add the new keys to `SUPPORTED_SETTINGS`; `reload.rs` already re-reads settings on change.
  - *shortcut: `terminal.integrated.minimumContrastRatio` (4.5 in VS Code) is not applied, so some dim colours look darker than in VS Code. Upgrade if the side-by-side check shows it in normal use.*
- [ ] **Step 5: Run the tests, then the gates.**
- [ ] **Step 6: Commit.** `git commit -m "feat(workbench): terminal panel with ConPTY shells"`

---

### Task 5: Input, IME, selection and scrolling

**Files:**
- Create: `crates/workbench/src/terminal/{view,element}.rs` (split out of `mod.rs` if it grows past ~500 lines)
- Modify: `crates/workbench/src/{app,when}.rs` (context keys)

**Interfaces:**
- Consumes: `encode_key`, `encode_paste`, `Screen::text_range` (Tasks 1–2), `TerminalSettings` (Task 4), `command_for` and `run_command` (`app.rs`).
- Produces: context keys `terminalFocus`, `terminalTextSelected`, `terminalHasBeenCreated`, `terminalProcessSupported` (true on Windows).

- [ ] **Step 1: Write the failing tests.**
  - `keys_go_to_shell`: with the terminal focused, Up writes `ESC[A`; Ctrl+C writes `\x03` when nothing is selected.
  - `skip_shell_commands_run`: Ctrl+Shift+P opens the command palette and writes nothing; Ctrl+P opens Quick Open; Ctrl+B (not in the skip list) goes to the shell as `\x02`.
  - `commands_to_skip_shell_setting`: `"terminal.integrated.commandsToSkipShell": ["workbench.action.toggleSidebarVisibility"]` makes Ctrl+B toggle the side bar; `["-workbench.action.quickOpen"]` sends Ctrl+P to the shell as `\x10`.
  - `ime_commit_sends_text_once`: simulated IME composition "ê" then commit writes `"ê"` once, and no bytes are written during composition.
  - `copy_and_paste`: dragging over `b2-ok` selects it (`terminalTextSelected` true); Ctrl+C puts it on the clipboard, clears the selection and writes nothing; Ctrl+V writes the clipboard through `encode_paste` with the screen's bracketed mode.
  - `right_click_copy_paste`: right-click with a selection copies and clears it; without one, it pastes.
  - `double_click_selects_word`: on `foo(bar)`, double-click on `bar` selects `bar` (`wordSeparators`).
  - `wheel_scrolls_scrollback`: after 50 lines into 10 rows, a wheel up shows older lines; typing a key scrolls back to the bottom.
  - `wheel_in_alt_screen_sends_arrows`: with `?1049h` on and no mouse mode, a 3-line wheel down writes `ESC[B` once (xterm.js sends one arrow per wheel event) (`ESCOB` with `app_cursor`).
- [ ] **Step 2: Run them to make sure they fail.**
- [ ] **Step 3: Implement.**
  - Key flow, in `TerminalView`'s key handler:
    1. Resolve the keystroke with `command_for` under the current context keys.
    2. If it resolves to a command in the skip set (`DEFAULT_COMMANDS_TO_SKIP_SHELL` from Code-OSS `terminal.js` plus the workbench commands it lists that edoctsur has, adjusted by `commandsToSkipShell`), run it.
    3. Otherwise `encode_key` and write the bytes.
    4. Chords: a keystroke that starts a chord (`is_chord_prefix`) goes to the workbench (`terminal.integrated.allowChords` default true).
  - The skip set is `DEFAULT_COMMANDS_TO_SKIP_SHELL` (Code-OSS `terminal/common/terminal.js`) kept as data. Only ids edoctsur registers matter, so store the full list as a `const` and let unknown ids sit unused; Claude pastes it into the brief.
  - Text and IME: implement gpui's `EntityInputHandler` the way `text_input.rs` does. `replace_text_in_range` writes the committed text; marked text is drawn at the cursor and not sent.
  - Selection: mouse down/drag/up in cell coordinates over the whole line index (scrollback included). Double-click selects a word using `wordSeparators`; triple-click selects the line. The highlight uses `terminal.selectionBackground`, or `terminal.inactiveSelectionBackground` when unfocused.
  - Cursor: block when focused, outline when not; `line` and `underline` per `cursorStyle`; hidden when `cursor_visible()` is false or when scrolled away from the bottom. No blink when `cursorBlinking` is false.
- [ ] **Step 4: Run the tests, then the gates.**
- [ ] **Step 5: Commit.** `git commit -m "feat(workbench): terminal input, IME, selection and scrolling"`

---

### Task 6: Several terminals, commands, keys and menus

**Files:**
- Modify: `crates/workbench/src/{terminal/mod,panel,commands,keymap,title_bar,app}.rs`

**Interfaces:**
- Consumes: `Terminals`, `new_terminal`, `kill_terminal` (Task 4).

- [ ] **Step 1: Write the failing tests.**
  - `commands_registered` (titles are Code-OSS's): `workbench.action.terminal.toggleTerminal` "Toggle Terminal" (View), `workbench.action.terminal.new` "Create New Terminal", `workbench.action.terminal.kill` "Kill the Active Terminal Instance", `workbench.action.terminal.focus` "Focus Terminal", `workbench.action.terminal.focusNext` "Focus Next Terminal Group", `workbench.action.terminal.focusPrevious` "Focus Previous Terminal Group", `workbench.action.terminal.copySelection` "Copy Selection", `workbench.action.terminal.copyAndClearSelection` "Copy and Clear Selection", `workbench.action.terminal.paste` "Paste into Active Terminal", `workbench.action.terminal.selectAll` "Select All", `workbench.action.terminal.clear` "Clear", `workbench.action.terminal.scrollUp` "Scroll Up (Line)", `scrollDown` "Scroll Down (Line)", `scrollUpPage` "Scroll Up (Page)", `scrollDownPage` "Scroll Down (Page)", `scrollToTop` "Scroll to Top", `scrollToBottom` "Scroll to Bottom". All titles checked against `terminalActions.js`, `terminalStrings.js` and `terminal.clipboard.contribution.js`. "Toggle Terminal" comes from `viewsService.js` ("Toggle {0}" for a panel view container), category View; the others are category Terminal.
  - `default_keys` (Windows, from Code-OSS):
    - `` ctrl+` `` → toggleTerminal; `` ctrl+shift+` `` → new;
    - `ctrl+c` → `workbench.action.terminal.copyAndClearSelection` ("Copy and Clear Selection", Windows only) and `ctrl+shift+c` → copySelection, both when `terminalTextSelected && terminalFocus`; `ctrl+v` and `ctrl+shift+v` → paste when `terminalFocus` (Code-OSS `terminal.clipboard.contribution.js`, checked);
    - `ctrl+pagedown` / `ctrl+pageup` → focusNext / focusPrevious when `terminalFocus`;
    - `ctrl+alt+pageup` / `ctrl+alt+pagedown` → scrollUp / scrollDown; `shift+pageup` / `shift+pagedown` → scrollUpPage / scrollDownPage; `ctrl+home` / `ctrl+end` → scrollToTop / scrollToBottom; all when `terminalFocus && !terminalAltBufferActive`.
  - `toggle_terminal`: Ctrl+\` opens the panel on the Terminal tab and focuses the terminal; pressed again while the terminal has focus, it hides the panel.
  - `tabs_list_shows_at_two`: one terminal → no tabs list; Ctrl+Shift+\` → a 120 px list on the right with two 22 px rows, the active row highlighted; clicking a row activates it; its trash icon kills it.
  - `terminal_menu`: the title bar's Terminal menu starts with "New Terminal" (Ctrl+Shift+\`), Code-OSS's `miNewTerminal` in group `1_create`. Its other Code-OSS entries ("New Terminal Window", "Split Terminal", "Run Active File", "Run Selected Text", and the Tasks entries) need features this plan doesn't build and stay out.
- [ ] **Step 2: Run them to make sure they fail.**
- [ ] **Step 3: Implement.**
  - Panel title actions while the Terminal tab is active: "New Terminal" (`add` codicon) and "Kill Terminal" (`trash` codicon), right-aligned like Code-OSS's view actions.
  - A terminal's title is the shell executable's name (Code-OSS `terminal.integrated.tabs.title` default `${process}`); OSC titles are ignored, as `${sequence}` is not in the default.
  - Not in this plan: split panes, rename, colour and icon pickers, the profile dropdown, terminals in the editor area, shell integration (command decorations), link detection, find in terminal, mouse reporting to apps (`?1000h`), persistent sessions. Each can be added later on its own.
- [ ] **Step 4: Run the tests, then the gates.**
- [ ] **Step 5: Commit.** `git commit -m "feat(workbench): several terminals, terminal commands, keys and menu"`

---

### Task 7: Side-by-side acceptance (Claude runs this)

**Files:** Create `docs/look/workbench-b2-terminal.md`.

- [ ] **Step 1: Release build.** Launch it with an empty `APPDATA` next to a clean VS Code profile (`--user-data-dir` and `--extensions-dir` in the scratchpad), both 1200×800 on a scratch folder. In VS Code, set `terminal.integrated.defaultProfile.windows` to "Git Bash" in that scratch profile so both run the same shell.
- [ ] **Step 2: Same keys to both, screenshots compared.**
  - Ctrl+\` (panel, prompt, cursor, padding, font, colours);
  - `ls --color`, `git log --oneline -5 --color`, a 256-colour and truecolor test line;
  - `vim` or `less` (alternate screen; wheel; leaving restores the screen);
  - `seq 1 100000` (stays responsive; scrollback stops at 1000);
  - select + Ctrl+C, Ctrl+V of a multi-line text, right-click;
  - Ctrl+Shift+\` (tabs list), Ctrl+PageDown, kill;
  - `exit` and `exit 3`;
  - resize the panel and the window; check `tput cols` matches.
- [ ] **Step 3: Close both apps and check that no `bash.exe` started by them is still running.**
- [ ] **Step 4: Fix the differences.** Re-run the gates and commit each fix.
- [ ] **Step 5: Write `docs/look/workbench-b2-terminal.md`:** the gates, what was checked, what was fixed, the differences left, and the Telex check left to the owner.
