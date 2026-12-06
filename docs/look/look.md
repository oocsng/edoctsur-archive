# Look: acceptance

Date: 2026-12-06 · Plan: `docs/superpowers/plans/2026-12-06-look.md` · Release build, Windows 11.

## Gates

- `cargo test --workspace`: 320 passed, 0 failed, 2 ignored (the release-only bracket and colouring benchmarks).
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
- VS Code scales its whole UI by the Windows accessibility text-size setting; edoctsur does not (see open items).
- The remote item at the bottom left had a blue background in edoctsur. VS Code paints `statusBarItem.remoteBackground` only while connected to a remote. Fixed.
- Differences still open:
  - The sidebar title reads "Explorer" in VS Code 1.143 and "EXPLORER" in edoctsur. The root folder row is plain lowercase in VS Code, bold uppercase in edoctsur.
  - VS Code 1.143 draws the sidebar and the editor as separate rounded panels with gaps between them. edoctsur's layout is flat.
  - Breadcrumbs, the minimap and the Outline and Timeline views are missing. Later plans cover them.

Live settings: changing `workbench.colorTheme` and `editor.fontSize` in a running edoctsur re-themes and re-sizes the open editor within about a second; a broken file keeps the current settings with a warning; deleting the file restores defaults.

## Open items

- **PENDING OWNER:** Telex with three cursors.
- **PENDING OWNER:** the Material icon theme in the GUI. A fixture test covers loading it.
- **Bracket depth cache:** it is thread-local, keyed by buffer address, version and sampled lines. A collision would only miscolour brackets.
- **Single-cursor IME:** it keeps the old replace path. Multi-cursor IME uses `CompositionType`.
- **Windows text size:** VS Code scales the whole UI by the Windows accessibility text-size setting; edoctsur ignores it, so with that setting above 100% everything in edoctsur looks smaller than in VS Code.
- **Colouring large files:** one 4 ms slice per frame leaves the bottom of a 100k-line file uncoloured for about 9 s after a jump to the end.
- **Sidebar and panel styling:** title case, root folder row, and rounded panels, as listed under Visual check.
