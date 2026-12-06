# Look: acceptance

Date: 2026-12-06 · Plan: `docs/superpowers/plans/2026-12-06-look.md` · Release build, Windows 11.

## Gates

- `cargo test --workspace`: 338 passed, 0 failed, 2 ignored (the release-only bracket and colouring benchmarks).
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- Golden coverage against Code-OSS 1.143.1:
  - all 109 colorize fixtures tokenize exactly as VS Code does;
  - token foregrounds match for all ten themes in the results, and font styles match for 2026 Dark;
  - 945 colour-registry keys match for five themes;
  - 178 language-detection cases;
  - 239 language-configuration editing cases;
  - bracket pairs, bracket matching and indent guides on 5 fixtures.

## Measurements

| | before Look | after Look |
|---|---|---|
| Idle RAM, private working set, a folder open and no editor | 18 MB | 20 MB |
| Bracket depth at the end of a 100k-line Rust file | n/a | 4.4 ms cold, 0.009 ms cached |
| Colouring a 100k-line Rust file, in 4 ms slices | n/a | 3.0 s CPU, 753 slices |
| Input handler to end of paint, typing in a small Rust file | n/a | median 2.6 ms, worst 4.6 ms (61 keys) |

The colouring figure comes from `bench_colour_100k_rust_lines` (`cargo test --release -p edoctsur-syntax --test token_colors -- --ignored --nocapture`). The editor colours one 4 ms slice per frame. In the release app, after opening a 100k-line Rust file and pressing Ctrl+End, the last screen took about 9 s to colour (timed twice from screen pixels).

The latency figure is CPU time from the input handler to the end of the editor's paint, logged when `EDOCTSUR_TRACE_LATENCY` is set. It does not include the compositor or the display.

## Visual check

Screenshots of edoctsur in 2026 Dark with Seti: Rust colours, bracket pair colours and indent guides render, the preview tab is italic, and Seti file glyphs show in the explorer and tabs.

Side by side with VS Code 1.143.1 on a clean profile (`--user-data-dir` and `--extensions-dir` pointing at empty folders, Dark 2026), both windows the same size, the same Rust file open. The screenshots stay out of the repo. Findings:

- Syntax colours, bracket colours, indent guides and Seti glyphs match.
- Seti glyph size: Code-OSS sets file-icon glyphs to the theme font's `size` (150%) of the 13 px workbench text (`fileIconThemeData.ts`), which is what edoctsur draws. Measured glyph and label boxes agree within 1 px once scale is accounted for.
- Windows text size: edoctsur reads `TextScaleFactor` at startup and while running and multiplies every UI size by it, as VS Code does. It was checked side by side at one non-default setting, where the editor line pitch and explorer row pitch agree with VS Code to within a pixel.
- The remote item at the bottom left had a blue background in edoctsur. VS Code paints `statusBarItem.remoteBackground` only while connected to a remote. Fixed.
- Differences still open:
  - Fixed: Modern UI cards (activity bar, sidebar and editor as rounded cards with 4 px gaps on `modernUI.shellBackground`), the active activity item as a 32 px pill, the "Explorer" title in title case, the root folder header at 28 px in its own case and semibold, and inset rounded explorer rows. The explorer's twistie indent and Seti's file icons in the twistie slot (`align-icons-and-twisties`) follow Code-OSS's tree CSS. Side by side, chevrons, icons and labels sit within 2 physical px of VS Code.
  - Fixed: connected editor tabs (tinted strip, active tab joined to the editor with rounded top corners and curved shoulders, no top border), the status bar (28 px tall, no top border, 6 px inset, rounded hover pills), the panel as a rounded card under the editor with title-case pill tabs, and rounded scrollbar sliders. The editor scrollbar stays 14 px: Modern UI's 8 px default does not reach `editor.scrollbar.verticalScrollbarSize`. Checked side by side against VS Code.
  - Title bar and command center: Modern UI's rules for them apply only on macOS or to the agent status pill, so on Windows nothing changes.
  - Breadcrumbs, the minimap and the Outline and Timeline views are missing. Later plans cover them.

Live settings: changing `workbench.colorTheme` and `editor.fontSize` in a running edoctsur re-themes and re-sizes the open editor within about a second; a broken file keeps the current settings with a warning; deleting the file restores defaults.

## Open items

- **PENDING OWNER:** Telex with three cursors.
- **PENDING OWNER:** the Material icon theme in the GUI. A fixture test covers loading it.
- **Bracket depth cache:** it is thread-local, keyed by buffer address, version and sampled lines. A collision would only miscolour brackets.
- **Single-cursor IME:** it keeps the old replace path. Multi-cursor IME uses `CompositionType`.
- **Colouring large files:** one 4 ms slice per frame leaves the bottom of a 100k-line file uncoloured for about 9 s after a jump to the end.
- **Modern UI, not covered:** list scrollbars (edoctsur draws none yet), the compact density, the "pill" tab style setting, and VS Code's back/forward and layout buttons in the title bar (not part of Modern UI). The panel's default height differs from VS Code's.
- **Text size at other values:** only one non-default setting was compared against VS Code. The card borders stay 1 physical px at every scale.
