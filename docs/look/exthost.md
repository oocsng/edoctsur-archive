# Extension host acceptance

Side by side: edoctsur (release build) and a clean-profile VS Code 1.143.1, both at 1200x800, 2026 Dark, display 100% / text 125%.
Extensions from Open VSX, same versions in both: indent-rainbow 8.4.0, trailing-spaces 0.4.4, Error Lens 3.30.0, Code Spell Checker 4.10.0, rainbow-csv 3.24.1.
Sample files: a Rust file with one type error and trailing spaces, a Markdown file with misspellings and Vietnamese text, a 5-column CSV.

## Per extension

| Check | Result |
|---|---|
| indent-rainbow colours | Match (sampled pixels within 1 of VS Code's). |
| trailing-spaces highlight | Match. "Trailing Spaces: Delete" removes it; Ctrl+Z restores it in one step. |
| Error Lens inline message | Match: after the line end, 4ch margin, error colour, line tint. |
| Code Spell Checker marks and hover | Match after fixes (see below). |
| Ctrl+. suggestions, picking one | Match: same three items, same order; picking "(preferred)" fixes the word. |
| "Add … to user settings" | Match: both write `cSpell.userWords` (the extension's current key, not `cSpell.words`) at the top level of user settings. |
| `{}` language status | Same "N Spell / menu" entry. |
| rainbow-csv column colours | Match. |
| rainbow-csv status bar | Match after fix: Query, Align, CSVLint on the left; "Col 1: id" left of Ln/Col. |
| "Align" | Same aligned text, character for character. |

## Bugs found and fixed during acceptance

- Inline decoration backgrounds were never painted (gpui paints text-run backgrounds only on request).
- Whole-line decorations put their after-text at the decoration's start column; Code-OSS puts it at the line end (Error Lens).
- Status bar: no info count; the language status sat right of the language mode.
- Quick Fix menu used the autofix bulb for preferred fixes; Code-OSS's list uses the plain bulb for every quick fix.
- Configuration updates scoped to a language wrote `[markdown]` sections where Code-OSS writes the top-level key (it uses the language section only when that section already has the key).
- Marker hover: message now in the editor font with the source inline at 0.6 opacity, as in Code-OSS.
- Right-aligned extension status items above priority 100.5 now sit left of the editor items.
- A crash kept every editor's extension decorations; a restarted host numbering its types from 1 again could bring old ranges back. Now cleared, as in Code-OSS.
- Ctrl+Shift+U (Toggle Output) did nothing; the panel overflow's "Switch Output Channel" item opened Problems.

## Failure checks

- Kill `node.exe`: the status bar shows "The extension host terminated unexpectedly. Restarting...", the host restarts, decorations come back.
- Three kills within 5 minutes: Error notification "Extension host terminated unexpectedly 3 times within the last 5 minutes." with "Restart Extension Host"; decorations and language status are cleared; Restart brings them back.
- No Node on PATH: no host process, one notification ("Extensions that run code need Node.js on PATH…"), not repeated when more files open; editing and rust-analyzer diagnostics still work.

## Numbers (one machine, not a benchmark)

| | Result |
|---|---|
| Declarative built-ins only, 60 s after start with 3 files open | no `node.exe` child; process tree (edoctsur, rust-analyzer, conhost) 118 MB working set, 110 MB private bytes |
| Window shown -> first indent-rainbow decoration (open file by Ctrl+P) | 3.6 / 2.6 / 2.7 s (includes ~1.5 s of scripted typing) |
| File opened -> first indent-rainbow decoration | 2.1 / 0.9 / 1.2 s |
| `node.exe` private working set, 10 s after the first decoration | 113 / 72 / 73 MB |

## Still different

- Marker hover has no "View Problem (Alt+F8) / Quick Fix... (Ctrl+.)" row: edoctsur has no marker navigation (F8, Shift+F8, Alt+F8) yet.
- Language status hover rows have no pin button.
- Output: extension log channels (`createOutputChannel(name, { log: true })`, e.g. "Code Spell Checker", "Code Spell Checker Server") are not listed: `MainThreadLogger.$registerLogger` is ignored and logger files are not tailed. The Output toolbar has no filter, clear or scroll lock; the channel picker is a menu, not Code-OSS's select box.
- Not implemented, so the call fails and is logged; the rest of each extension keeps working:
  - called by the host itself at startup: `MainThreadDebugService.$registerDebugTypes`, `MainThreadSearch.$registerTextSearchProvider`, `MainThreadTask.$registerSupportedExecutions` / `$registerTaskSystem`, `MainThreadTerminalService.$registerProcessSupport`;
  - called by these extensions: `MainThreadFileSystemEventService.$watch` (extension file watchers), `MainThreadTreeViews` (`$registerTreeViewDataProvider`, `$refresh`, `$setBadge`, `$setMessage`, `$setTitle`), `MainThreadWebviewViews.$registerWebviewViewProvider`, `MainThreadTerminalService.$registerProfileProvider`, `MainThreadLanguageFeatures.$registerInlineCompletionsSupport`.
- Fixed during acceptance: error replies had an empty `stack`, and the host logs `err.stack`, so every such error was a blank `[error]` line.
- VS Code's built-in Markdown extension adds a link-validation entry to the language status; edoctsur ships no Node-based built-ins. VS Code's Copilot entries are product-only.

## Not checked

- Extension host stopping status message against VS Code's (its host cannot be killed the same way from outside).
- Format Selection in the running app (unit-tested only).
