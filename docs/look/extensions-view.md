# Extensions view acceptance

Side by side: edoctsur (release build) and a clean-profile VS Code 1.143.1, both at 1200x800, 2026 Dark, display 100% / text 125%.
edoctsur uses Open VSX; VS Code uses the Visual Studio Marketplace.

## Flows

| Flow | Result |
|---|---|
| Search "rainbow", install Rainbow CSV from the row, open a `.csv` | Pass: columns coloured and its status bar items (Query, Align, CSVLint) appear with no restart. |
| Install `vscjava.vscode-java-pack` | Pass: the pack and its 6 members installed (Installed 5 → 12). |
| Disable a running extension | Pass: "All extensions require a restart to apply updates." banner with Show / Restart Extensions / dismiss, row shows "Restart Required", activity badge 1. |
| Restart Extensions | Pass: banner and badge clear; the extension is disabled and dimmed. |
| Enable it again | Pass: enabled without a restart. |
| Uninstall an extension that is not running | Pass: removed at once, details editor shows Install. |
| Install from a downloaded `.vsix` (Extensions: Install from VSIX...) | Pass: "Completed installing extension.", listed in Installed. |
| Install by id (`@id:esbenp.prettier-vscode`) | Pass: exactly that extension listed; Install works. |
| Offline (proxy pointed at a closed port) | Pass: "Unable to search the Marketplace when offline, please check your network connection. Showing local extensions." with local matches; Installed lists all 13. |
| `extensions.allowed` blocking a publisher | Pass: applies live; "Some extensions are disabled because they are configured not to be allowed." banner; blocked row marked and restart required. |

## Bugs found and fixed during acceptance

- `@id:` ran a text search. Added `@id:`, `@recentlyUpdated`, `@workspaceUnsupported`, `@contribute:`, `@exe:`, the `@recommended:` forms, `@tag:`, `@featured`, and their filter menu and `@` suggestions.
- The restart prompt was a link row Code-OSS does not have. Replaced with Code-OSS's notification banner: restart required (honours `extensions.autoRestart`), deprecated, disallowed, incompatible and invalid; dismissal stored per key; `@restartrequired` query.
- `extensions.allowed` and invalid / incompatible extensions were not tracked. Both now disable the extension the way Code-OSS does.
- Banner text did not wrap around "Show"; the row's "Restart Required" had no refresh icon.
- The search header used Code-OSS's base padding; VS Code 1.143 runs the modern UI padding (4px 8px).
- A context menu opened at a point that fit neither below nor above ran off the window; it now slides up as Code-OSS's context view does.
- Output panel: the filter box did not shrink, so the active Output tab left the header.

## Remaining differences

- Publisher names and verified badges come from Open VSX, as in other Open VSX builds (Error Lens: "usernamehw" here, "Alexander" on the Visual Studio Marketplace). The Visual Studio Marketplace is not queried: its terms limit it to Microsoft's products.
- `@mcp` and `@agentPlugins` are absent: they feed a chat feature edoctsur does not have.
- `@featured` sends Code-OSS's Featured filter, but Open VSX keeps no featured list, so it returns ordinary results.
- `@recommended:keymaps`, `:languages`, `:remotes` and `@exe:` list nothing until edoctsur ships its own tip lists (planned).
- Extension host profiler: "Debug Extension Host" shows the inspector port instead of starting a debugger (no JavaScript debug adapter); there is no "Open Extension Host Profile" viewer and no slow-extension report.
