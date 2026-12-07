# Spike: gpui on Windows

Date: 2026-12-06 · gpui 0.2.2 from crates.io (`gpui = "=0.2.2"`), Rust 1.100 stable MSVC, Windows 11, high-refresh display on a laptop with hybrid graphics

## Verdict: conditional GO (two items FAILED: first render > 500 ms; ligatures not rendered)

gpui 0.2.2 builds and runs on current stable with no git pin and no patch. Scrolling 100k lines, DirectWrite text with the Nerd Font, Vietnamese text and Vietnamese Telex IME input (checked by the owner) all work. Two items are open and go to the shell plan's first task: the startup bar was **missed** (the cost is inside gpui's platform init, not our code), and **ligatures do not render** (the owner checked by eye).

## Results against the plan's bars

| Check | Bar | Result | Status |
|---|---|---|---|
| p95 time between renders, 10 s autoscroll, release | <= 16.7 ms | p50 3.32 ms, p95 3.72-3.96 ms over 8 runs; ~2995 frames per run | pass (see note) |
| max frame interval | (reported only) | 11.7-19.3 ms (19.3 ms was the first, cold run) | n/a |
| first render after `main()` | <= 500 ms | 519-610 ms over 13 runs | **FAIL** |
| Ligatures (`->`, `!=`, `=>`) and Vietnamese text, by eye | looks right | agent saw a screenshot: arrows and `!=` look joined, `tiếng việt` renders with correct diacritics | **FAILED (owner, 2026-12-06)**: ligatures do not render. Vietnamese text renders correctly. The font loads (log: `font: JetBrainsMono Nerd Font`), and gpui 0.2.2's DirectWrite path enables `liga`/`clig`/`calt` by default, so the cause is not settled. Investigate in the shell plan. |
| Vietnamese Telex typing `Tieesng Vieejt` -> `Tiếng Việt`, underline, candidate window at caret, emoji from Win+. | works | owner typed it | **PASS (owner, 2026-12-06)**: Telex and Win+. emoji both work |
| Idle window RAM | (reported only) | `Get-Process`: working set 85.7 MB, private 115 MB, release build, window open, 6 s idle | Not re-measured on the spike; edoctsur itself idles at 31.3–31.6 MB in Task Manager (`docs/look/shell.md`) |

Note on the frame numbers: the test display refreshes at 300 Hz, so frames are ~3.3 ms apart and "p95 <= 16.7 ms" is easy here. On a 60 Hz display the interval floor is 16.7 ms, so a p95 bar of exactly 16.7 ms would be borderline by construction. The 2995 frames in 10 s show that the loop requests one frame per vsync and each frame (one new line scrolled into a 100k-item `uniform_list`) fits well inside 3.3 ms of wall-clock. If the owner can test on a 60 Hz screen, the autoscroll should be re-run there.

### Startup: where the time goes

Startup breakdown printed by the spike (release, times since `main()` start):
- `Application::new()` returns at ~487-505 ms.
- run callback, font lookup: +0.4 ms.
- window created: ~532-554 ms. First `render()`: right after.

`Application::headless()` (no window, no GPU surface) also takes ~485 ms, so the cost is not window or swap-chain creation. It happens inside gpui's platform setup before any of our code runs. Two untested hypotheses: DirectWrite system-font collection loading with a large font set (the test machine has many font faces installed), or Direct3D adapter/device creation on a hybrid-graphics laptop waking the discrete GPU (`headless()` may still touch it). Next step if the bar matters: profile `Application::new()`, then try a machine or user profile with fewer fonts. If it is gpui itself, the spec allows a `[patch]` checkout. Our own startup code (font lookup, window, first render) is ~45-60 ms.

### Commands and output (final code)

```
cargo build -p spike-gpui --release
./target/release/spike-gpui.exe --autoscroll
startup: Application::new returned at 461.5 ms
startup: run callback at 461.6 ms
font: JetBrainsMono Nerd Font (checked at 462.0 ms)
startup: window created at 516.2 ms
first render: 516.3 ms after main()
frames: 2996  p50: 3.32 ms  p95: 3.72 ms  max: 12.39 ms
exit=0
```

The scroll really moves: a screenshot taken ~6 s into `--autoscroll` shows the first visible line number is 1505 (about 300 lines per second at one line per frame), so the frame intervals are not idle re-renders. Another screenshot, after typing `a -> b != c` into the input with SendKeys, shows the text and caret in the field (taken on the final input code).

## What was built (`spikes/gpui-win`)

- `scroll.rs`: `FrameStats` (nearest-rank percentile), 1 test.
- `main.rs`: 1280x800 window "edoctsur spike", `uniform_list` of 100,000 synthetic lines (`format!("{i:>6}  let x = a -> b != c => d;  // tiếng việt")`), font `JetBrainsMono Nerd Font` 14 px, line height 22 px, fallback to Consolas with a log line (not triggered here). `--autoscroll` scrolls one line per frame for 10 s, prints p50/p95/max and exits 0.
- `text_line.rs`: pure single-line text model with IME marked range, UTF-16 <-> byte conversion, backspace. 9 tests (the crate has 10 with the `FrameStats` one), including a surrogate-boundary range that must not panic, a 1-emoji backspace, and the Telex sequence `ti` -> `tiê` -> `tiếng`. Written test-first (7, then 2 more, failures seen before the code).
- `input.rs`: `EntityInputHandler` implementation for a view wrapping `TextLine`. Drawing is a `gpui::canvas` whose paint step registers the handler with `Window::handle_input`, shapes the line on demand (a `shape()` helper also used by `bounds_for_range` and `character_index_for_point`, so no layout is cached), underlines the marked range and draws the caret. Typing plain ASCII (via SendKeys from a test script) shows up in the field with the caret, so the handler is wired and focused.

## Provenance note for the owner (input.rs)

The author wrote `input.rs` from docs.rs signatures, the compiler, and the `gpui-0.2.2` Windows platform source (for IME behaviour only); gpui's bundled examples were not opened. The first version (commit 5699dd8, still in history) used a custom `Element` that a reviewer who did read gpui's own `input` example found structurally close to it (same element/field shapes). It was rewritten twice (canvas, then on-demand shaping) to remove that resemblance, but most of the shape is forced by the API (`handle_input` must be called in paint, `EntityInputHandler` has fixed methods, `shape_line` fixed signature). Whether that is acceptable under the no-gpui-examples rule, or the file should be rewritten from scratch by hand, is the owner's call. The history still contains 5699dd8.

## Owner steps (exact)

1. Ligatures and Vietnamese: `cargo run -p spike-gpui --release`. Look at the list: `->`, `!=`, `=>` should each draw as one joined glyph; `tiếng việt` should show correct diacritics.
2. Telex: switch Windows to the Vietnamese Telex keyboard (or run UniKey in Telex mode), click the top field, type `Tieesng Vieejt`. Expect `Tiếng Việt`, an underline under the text while composing, and the IME candidate window beside the caret. Repeat with an emoji from Win+. (emoji panel): it must appear as one character and Backspace must remove it whole.
3. RAM: Task Manager > Details > `spike-gpui.exe`, "Memory (active private working set)" for the idle window.

## gpui findings (API gaps, risks)

- docs.rs pages for 0.2.2 are thin: e.g. `ShapedLine::x_for_index` and `closest_index_for_x` are only reachable through `Deref<Target = LineLayout>`, and many `Styled` methods are listed without signatures. The compiler and the crate source were needed. Workaround: read the dependency source for behaviour. Not a blocker.
- Windows IME goes through legacy IMM32 (`WM_IME_COMPOSITION`, `ImmGetCompositionStringW`), not TSF, per the `gpui-0.2.2` Windows platform code. Composition cursor is reported relative to the composition string (matches the relative-selection handling in `TextLine::replace_and_mark`); candidate and composition windows are placed once, on `WM_IME_STARTCOMPOSITION`, from `bounds_for_range` of the selection. The Windows 11 Vietnamese Telex keyboard is a TSF service and normally works through the IMM32 bridge, but this is exactly what the owner check verifies. Risk: **unknown until step 2 is run**; if it fails, the fix is likely in a `[patch]` of the Windows platform layer.
- Emoji: surrogate pairs arriving as two `WM_CHAR` messages are recombined by gpui (pending-high-surrogate logic), so emoji from the Win+. panel should arrive as one string.
- Ligatures: gpui exposes `FontFeatures::disable_ligatures()` only (turns off `calt`); there is no documented helper to turn other OpenType features on. Default behaviour appears to keep `calt` on.
- Build: first release build of gpui and ~440 crates took about 3 minutes. Cargo reports a future-incompat warning for `proc-macro-error2 v2.0.1` (a gpui dependency).
- `Window::request_animation_frame` from inside `render` re-renders the view each vsync as expected; no frame-timing API was found, so frame intervals are measured with `Instant` inside `render`. That measures render-call spacing, not time-to-photons.
