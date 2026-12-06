# Look: acceptance

Date: 2026-12-06 · Plan: `docs/superpowers/plans/2026-12-06-look.md` · Release build, Windows 11.

## Gates

- `cargo test --workspace`: 314 passed, 0 failed, 1 ignored (the release-only bracket benchmark).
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

Not measured: time to colour a 100k-line file, and keystroke-to-paint latency. Both need timing hooks in the view.

## Visual check

Screenshots of edoctsur in 2026 Dark with Seti: Rust colours, bracket pair colours and indent guides render, the preview tab is italic, and Seti file glyphs show in the explorer and tabs.

The side-by-side comparison with VS Code is not in the repo, because it would show one machine's VS Code settings.

## Open items

- **PENDING OWNER:** Telex with three cursors.
- **PENDING OWNER:** the Material icon theme in the GUI. A fixture test covers loading it.
- **Python indent guides:** they ignore `folding.offSide`, so guides on blank lines can differ from VS Code.
- **Bracket depth cache:** it is thread-local, keyed by buffer address, version and sampled lines. A collision would only miscolour brackets.
- **Seti glyph size:** 150% of 13 px, an unconfirmed guess.
- **Single-cursor IME:** it keeps the old replace path. Multi-cursor IME uses `CompositionType`.
- **Settings:** they are still read only at startup.
