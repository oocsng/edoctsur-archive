# Spike: gpui ligatures and startup, and the pin

Date: 2026-12-06 · Release builds, Rust stable MSVC, Windows 11, a laptop with hybrid graphics (the discrete GPU is enumerated first, the integrated GPU drives the display) and a large set of installed fonts. Font under test: JetBrainsMono Nerd Font 14 px.

## Verdict: pin Zed `main` at `ce8287d2db6a529656c58b26161187b499652caf`

Rule from the plan (pin the version where `ligature: yes` and startup is within 300 ms; crates.io wins a tie): gpui 0.2.2 loses on startup and only gets ligatures through a workaround. Zed main gets ligatures with default settings and starts about twice as fast. Root `Cargo.toml` now has `gpui` and `gpui_platform` at that rev in `[workspace.dependencies]`; every crate uses `.workspace = true`.

Licences of the crates taken from the Zed repo (`cargo metadata`, 22 packages): gpui, gpui_platform, gpui_windows, gpui_d3d11, gpui_util, gpui_shared_string, gpui_macros, gpui_wgpu, gpui_web, refineable, derive_refineable, sum_tree, http_client, scheduler: Apache-2.0. zed-font-kit, zed-scap, oo7: MIT or MIT/Apache. No GPL crate comes from that repo (`r-efi` and `self_cell` offer a GPL option but are dual-licensed with MIT/Apache).

## Ligatures

Probe: `spikes/gpui-probe`, `--font "JetBrainsMono Nerd Font"`. It shapes `->`, `!=`, `=>`, `==`, `www` and each character alone with `shape_line`, and says `ligature: yes` when the glyph ids of the pair differ from the ids of its parts. `--show` opens a window with the same text drawn three ways (checked by screenshot).

| gpui | default `FontFeatures` | explicit `calt+liga+clig` | `disable_ligatures()` |
|---|---|---|---|
| 0.2.2 | **no** (`->` = glyphs 17, 34, the parts) | yes (12502, 12284) | no |
| main `ce8287d` | **yes** (12502, 12284) | yes | no |

(`www` is not a ligature in this font: no on every row.)

**Cause (answers the owner's open question).** In 0.2.2 `apply_font_features` returns early when the feature list is empty, but the empty `IDWriteTypography` is still applied with `SetTypography`, and that turns off DirectWrite's default `liga`/`clig`/`calt`. Any non-empty list works, because the function then always adds those three tags. Fix on main: the early return is gone. Fallback if ever needed: on 0.2.2 set `FontFeatures(Arc::new(vec![("calt".into(), 1)]))` on every editor font.

**Paint positions.** Both versions paint each glyph at its shaped position: `ShapedGlyph.position.x` comes from DirectWrite advances (8.4 px each for this font at 14 px), and `paint_line` accumulates `glyph.position.x - previous`. `force_width` (optional) snaps each glyph to `index * force_width` when it differs by more than 1 px. A ligature is two glyphs (a blank-looking first one, then the joined shape) on the normal grid, so cursor math by character index stays valid.

## Startup

Times since `main()`, five runs each, `--startup` (window opens, then quits after the first render):

| | `Application` constructor returns | run callback | first render |
|---|---|---|---|
| 0.2.2 | 477-565 ms | same (platform init is inside the constructor) | 535-630 ms |
| main | 15-19 ms | 220-241 ms | 283-304 ms (one run of five was over 300) |

The constructor times are **not comparable**: main moved platform init into `run`. Compare the run callback (467-581 ms vs 220-241 ms) and the first render. First render on main is **at the 300 ms line**, not clearly under it. `spike-gpui --autoscroll` on main: first render 302 ms, p50 3.32 ms, p95 3.79 ms over 2996 frames (unchanged from 0.2.2).

**Cause.** `--win-timing` calls the same Windows APIs one by one, without gpui:

| call | time |
|---|---|
| OleInitialize | 1.6 ms |
| CreateDXGIFactory2 | 18-20 ms |
| D3D11CreateDevice, adapter 0 (discrete GPU) | 162-189 ms, every call |
| D3D11CreateDevice, adapter 1 (integrated GPU) | 18-21 ms |
| D3D11CreateDevice, adapter 2 (software) | 2 ms |
| GetSystemFontCollection(checkForUpdates=true) | 87-91 ms (large font set) |
| same with checkForUpdates=false | 0.0 ms |

Both theories hold, in different amounts. The discrete-GPU wake-up dominates: gpui takes `EnumAdapters(0)`, which on hybrid-graphics machines is often the discrete GPU, and 0.2.2 creates a device on it twice (a probe, then the real one) for about 350 ms. The font collection with the update check adds about 90 ms; gpui has no way to limit it. Sum for 0.2.2: about 460 ms, which matches the measured 467-505 ms. Main creates the device once (about 175 ms) and passes `checkForUpdates=false` in `DirectWriteTextSystem::new`, so it lands near 285 ms. What is left is mostly the one discrete-GPU device. Not done: choosing the low-power adapter (about 20 ms) would save about 150 ms more; it needs a gpui patch or the per-app Windows graphics preference. A candidate for the Look plan if the 300 ms line matters.

## What changed in the code

- Root `Cargo.toml`: `[workspace.dependencies]` with the two git deps.
- `spikes/gpui-win` ported to main (it uses `gpui.workspace = true`): `gpui_platform::application()` instead of `Application::new()`, `open_window(...).detach()` instead of `.unwrap()` (it returns a `Task`), `window.focus(&handle, cx)`, `track_scroll(&handle)`, and `ShapedLine::paint` takes `TextAlign` and an optional align width. Its numbers in `gpui-windows.md` are for 0.2.2.
- API differences Task 7 onward must use: `gpui_platform::application()` starts an app; `cx.open_window` returns `Task<Result<WindowHandle>>`; `Styled::text_style()` returns `&mut TextStyleRefinement` (not an `Option`).
- `spikes/gpui-probe` builds against main only. `--win-timing` has no gpui in it.

## Risk

Zed main is a moving target. The rev is pinned and Cargo caches the checkout, but each upgrade can break the API as this one did. Upgrade deliberately, not by accident.
