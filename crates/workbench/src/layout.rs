//! Workbench layout math: where each part sits for a window size. Pure numbers, no UI.
//! Default sizes are Code-OSS's (DEFAULT_CUSTOM_TITLEBAR_HEIGHT, ActivitybarPart.ACTION_HEIGHT,
//! StatusbarPart.HEIGHT, EDITOR_TAB_HEIGHT, sideBar/panel size defaults and minimums).

pub const TITLE_BAR_HEIGHT: f32 = 35.0;
pub const ACTIVITY_BAR_WIDTH: f32 = 44.0;
/// 22 plus the 6 px Modern UI adds under floating panels (`StatusbarPart.FLOATING_BOTTOM_PADDING`).
pub const STATUS_BAR_HEIGHT: f32 = 28.0;
/// Modern UI connected tab strip height (31px row height + 1px bottom border, matching 32px part title).
pub const TAB_HEIGHT: f32 = 32.0;
pub const SIDEBAR_TITLE_HEIGHT: f32 = 32.0;
pub const PANEL_TITLE_HEIGHT: f32 = 32.0;
pub const EXPLORER_HEADER_HEIGHT: f32 = 28.0;
pub const LIST_ROW_HEIGHT: f32 = 22.0;
pub const CARD_GAP: f32 = 4.0;
pub const CARD_RADIUS: f32 = 8.0;
pub const SIDEBAR_DEFAULT: f32 = 300.0;
pub const SIDEBAR_MIN: f32 = 170.0;
pub const PANEL_DEFAULT: f32 = 300.0;
pub const PANEL_MIN: f32 = 77.0;
/// DEFAULT_WORKSPACE_WINDOW_SIZE in Code-OSS.
pub const DEFAULT_WINDOW_W: f32 = 1440.0;
pub const DEFAULT_WINDOW_H: f32 = 900.0;
/// Narrowest the editor part may get: DEFAULT_EDITOR_MIN_DIMENSIONS (220 x 70) in
/// out/vs/workbench/browser/parts/editor/editor.js at the pinned Code-OSS.
pub const EDITOR_MIN_WIDTH: f32 = 220.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutState {
    pub sidebar_visible: bool,
    /// Stored or user-resized side bar width in logical px; `None` derives from the window size.
    pub sidebar_width: Option<f32>,
    pub panel_visible: bool,
    /// Stored or user-resized panel height in logical px; `None` derives from the window size.
    pub panel_height: Option<f32>,
    pub panel_maximized: bool,
}

impl Default for LayoutState {
    fn default() -> Self {
        Self { sidebar_visible: true, sidebar_width: None, panel_visible: false, panel_height: None, panel_maximized: false }
    }
}

impl LayoutState {
    /// Resolves unset default sizes once from the window's client area in device px,
    /// matching Code-OSS's `LayoutStateModel.load` (`src/vs/workbench/browser/layout.ts:3026, 3066`).
    /// Stored or already-resolved sizes stay untouched; a zero-sized viewport is ignored.
    pub fn init_defaults(&mut self, window_w: f32, window_h: f32, scale: f32) {
        if window_w > 0.0 && self.sidebar_width.is_none() {
            self.sidebar_width = Some(default_sidebar_width(window_w / scale));
        }
        if window_h > 0.0 && self.panel_height.is_none() {
            self.panel_height = Some(default_panel_height(window_h / scale));
        }
    }
}

/// Default side bar width in logical px (`Math.min(300, mainContainerWidth / 4)` in
/// `src/vs/workbench/browser/layout.ts`, clamped to `SIDEBAR_MIN`).
pub fn default_sidebar_width(logical_w: f32) -> f32 {
    (logical_w / 4.0).clamp(SIDEBAR_MIN, SIDEBAR_DEFAULT)
}

/// Default bottom panel height in logical px (`mainContainerHeight / 3` in
/// `src/vs/workbench/browser/layout.ts`, clamped to `PANEL_MIN`).
pub fn default_panel_height(logical_h: f32) -> f32 {
    (logical_h / 3.0).max(PANEL_MIN)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parts {
    pub title_bar: Rect,
    pub activity_bar: Rect,
    pub side_bar: Option<Rect>,
    pub editor: Rect,
    pub panel: Option<Rect>,
    pub status_bar: Rect,
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w: w.max(0.0), h: h.max(0.0) }
}

/// The panel sits under the editor only (VS Code's default "center" alignment).
pub fn compute(window_w: f32, window_h: f32, s: &LayoutState, scale: f32) -> Parts {
    let w = window_w.max(0.0);
    let h = window_h.max(0.0);
    let gap = CARD_GAP * scale;
    let title_h = (TITLE_BAR_HEIGHT * scale).min(h);
    let status_h = (STATUS_BAR_HEIGHT * scale).min((h - title_h).max(0.0));
    let body_y = title_h;
    let body_h = (h - title_h - status_h).max(0.0);
    let card_h = (body_h - gap).max(0.0);
    let activity_x = gap.min(w);
    let activity_w = (ACTIVITY_BAR_WIDTH * scale).min((w - activity_x).max(0.0));
    let side_x = activity_x + activity_w;
    let side_w = if s.sidebar_visible {
        let logical_w = s.sidebar_width.unwrap_or_else(|| default_sidebar_width(w / scale));
        (logical_w * scale).min((w - side_x).max(0.0))
    } else {
        0.0
    };
    let editor_x = (side_x + side_w + gap).min(w);
    let editor_w = (w - editor_x - gap).max(0.0);
    let panel_h = if s.panel_visible {
        let logical_h = s.panel_height.unwrap_or_else(|| default_panel_height(h / scale));
        if s.panel_maximized { card_h } else { (logical_h * scale).min(card_h) }
    } else {
        0.0
    };
    let editor_h = if s.panel_visible {
        if s.panel_maximized { 0.0 } else { (card_h - panel_h - gap).max(0.0) }
    } else {
        card_h
    };
    Parts {
        title_bar: rect(0.0, 0.0, w, title_h),
        activity_bar: rect(activity_x, body_y, activity_w, card_h),
        side_bar: s.sidebar_visible.then(|| rect(side_x, body_y, side_w, card_h)),
        editor: rect(editor_x, body_y, editor_w, editor_h),
        panel: s.panel_visible.then(|| rect(editor_x, body_y + card_h - panel_h, editor_w, panel_h)),
        status_bar: rect(0.0, body_y + body_h, w, status_h),
    }
}

/// Clamped to [SIDEBAR_MIN, window_w - 3*CARD_GAP - ACTIVITY_BAR_WIDTH - EDITOR_MIN_WIDTH]; a window too small
/// for both minimums keeps SIDEBAR_MIN.
pub fn resize_sidebar(window_w: f32, s: &mut LayoutState, new_width: f32, scale: f32) {
    let max = (window_w / scale - 3.0 * CARD_GAP - ACTIVITY_BAR_WIDTH - EDITOR_MIN_WIDTH).max(SIDEBAR_MIN);
    s.sidebar_width = Some((new_width / scale).clamp(SIDEBAR_MIN, max));
}

/// Clamped to [PANEL_MIN, editor card height - CARD_GAP - TAB_HEIGHT].
pub fn resize_panel(window_h: f32, s: &mut LayoutState, new_height: f32, scale: f32) {
    s.panel_maximized = false;
    let area = window_h / scale - TITLE_BAR_HEIGHT - STATUS_BAR_HEIGHT - CARD_GAP;
    let max = (area - CARD_GAP - TAB_HEIGHT).max(PANEL_MIN);
    s.panel_height = Some((new_height / scale).clamp(PANEL_MIN, max));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_1440x900() {
        let p = compute(1440.0, 900.0, &LayoutState::default(), 1.0);
        assert_eq!(p.title_bar, Rect { x: 0.0, y: 0.0, w: 1440.0, h: 35.0 });
        assert_eq!(p.activity_bar, Rect { x: 4.0, y: 35.0, w: 44.0, h: 833.0 });
        assert_eq!(p.side_bar, Some(Rect { x: 48.0, y: 35.0, w: 300.0, h: 833.0 }));
        assert_eq!(p.editor, Rect { x: 352.0, y: 35.0, w: 1084.0, h: 833.0 });
        assert_eq!(p.status_bar, Rect { x: 0.0, y: 872.0, w: 1440.0, h: 28.0 });
        assert_eq!(p.panel, None);
    }

    #[test]
    fn modern_ui_cards_at_scale_1_and_1_5() {
        for s in [1.0_f32, 1.5_f32] {
            let (win_w, win_h) = (1440.0, 900.0);
            let p = compute(win_w, win_h, &LayoutState::default(), s);
            let bottom = p.status_bar.y - 4.0 * s;
            assert_eq!(p.activity_bar.x, 4.0 * s);
            assert_eq!(p.activity_bar.w, 44.0 * s);
            assert_eq!(p.activity_bar.y, TITLE_BAR_HEIGHT * s);
            assert_eq!(p.activity_bar.y + p.activity_bar.h, bottom);
            let sb_w = default_sidebar_width(win_w / s);
            let sb = p.side_bar.unwrap();
            assert_eq!(sb.x, 48.0 * s);
            assert_eq!(sb.w, sb_w * s);
            assert_eq!(sb.y, TITLE_BAR_HEIGHT * s);
            assert_eq!(sb.y + sb.h, bottom);
            assert_eq!(p.editor.x, (48.0 + sb_w + 4.0) * s);
            assert_eq!(p.editor.x + p.editor.w, win_w - 4.0 * s);
            assert_eq!(p.editor.y, TITLE_BAR_HEIGHT * s);
            assert_eq!(p.editor.y + p.editor.h, bottom);
        }
    }

    #[test]
    fn panel_under_editor_only() {
        let s = LayoutState { panel_visible: true, ..Default::default() };
        let p = compute(1440.0, 900.0, &s, 1.0);
        assert_eq!(p.editor.h, 529.0);
        assert_eq!(p.panel, Some(Rect { x: 352.0, y: 568.0, w: 1084.0, h: 300.0 }));
        assert_eq!(p.side_bar.unwrap().h, 833.0);
    }

    #[test]
    fn hidden_sidebar_gives_editor_full_width() {
        let s = LayoutState { sidebar_visible: false, ..Default::default() };
        let p = compute(1440.0, 900.0, &s, 1.0);
        assert_eq!(p.side_bar, None);
        assert_eq!((p.editor.x, p.editor.w), (52.0, 1384.0));
    }

    #[test]
    fn sidebar_resize_clamps() {
        let mut s = LayoutState::default();
        resize_sidebar(1440.0, &mut s, 50.0, 1.0);
        assert_eq!(s.sidebar_width, Some(SIDEBAR_MIN));
        resize_sidebar(1440.0, &mut s, 5000.0, 1.0);
        assert_eq!(s.sidebar_width, Some(1440.0 - 4.0 - 44.0 - 4.0 - EDITOR_MIN_WIDTH - 4.0));
        resize_sidebar(300.0, &mut s, 5000.0, 1.0);
        assert_eq!(s.sidebar_width, Some(SIDEBAR_MIN));
    }

    #[test]
    fn panel_resize_clamps() {
        let mut s = LayoutState::default();
        resize_panel(900.0, &mut s, 10.0, 1.0);
        assert_eq!(s.panel_height, Some(PANEL_MIN));
        resize_panel(900.0, &mut s, 5000.0, 1.0);
        assert_eq!(s.panel_height, Some(900.0 - 35.0 - STATUS_BAR_HEIGHT - 2.0 * 4.0 - TAB_HEIGHT));
    }

    #[test]
    fn tiny_window_never_negative() {
        let s = LayoutState { panel_visible: true, ..Default::default() };
        for (w, h) in [(200.0, 100.0), (0.0, 0.0), (30.0, 10.0)] {
            let p = compute(w, h, &s, 1.0);
            let all = [Some(p.title_bar), Some(p.activity_bar), p.side_bar, Some(p.editor), p.panel, Some(p.status_bar)];
            for r in all.into_iter().flatten() {
                assert!(r.x >= 0.0 && r.y >= 0.0 && r.w >= 0.0 && r.h >= 0.0, "{w}x{h}: {r:?}");
                assert!(r.x + r.w <= w + 0.001 && r.y + r.h <= h + 0.001, "{w}x{h}: {r:?} leaves the window");
            }
        }
    }

    #[test]
    fn compute_at_scale_multiplies_every_part_size() {
        let s = 1.5;
        let state = LayoutState { panel_visible: true, ..Default::default() };
        let p = compute(1440.0, 900.0, &state, s);
        assert_eq!(p.title_bar.h, TITLE_BAR_HEIGHT * s);
        assert_eq!(p.status_bar.h, STATUS_BAR_HEIGHT * s);
        assert_eq!(p.activity_bar.x, 4.0 * s);
        assert_eq!(p.activity_bar.w, 44.0 * s);
        assert_eq!(p.side_bar.unwrap().x, 48.0 * s);
        let sb_w = default_sidebar_width(1440.0 / s);
        let pn_h = default_panel_height(900.0 / s);
        assert_eq!(p.side_bar.unwrap().w, sb_w * s);
        assert_eq!(p.panel.unwrap().h, pn_h * s);
        assert_eq!(p.editor.x, (48.0 + sb_w + 4.0) * s);
        assert_eq!(p.editor.y, TITLE_BAR_HEIGHT * s);
    }

    #[test]
    fn sidebar_resized_at_scale_computes_unscaled_at_scale_1() {
        let s = 1.5;
        let mut state = LayoutState::default();
        resize_sidebar(1440.0, &mut state, 450.0, s);
        let p_scaled = compute(1440.0, 900.0, &state, s);
        let p_unscaled = compute(1440.0, 900.0, &state, 1.0);
        assert_eq!(p_scaled.side_bar.unwrap().w, 450.0);
        assert_eq!(p_unscaled.side_bar.unwrap().w, 300.0);
    }

    #[test]
    fn modern_ui_panel_card_sits_under_editor_with_gap_at_scale_1_and_1_5() {
        let state = LayoutState { panel_visible: true, ..Default::default() };
        for s in [1.0_f32, 1.5_f32] {
            let (win_w, win_h) = (1440.0, 900.0);
            let p = compute(win_w, win_h, &state, s);
            let panel = p.panel.expect("panel should be present when visible");
            let gap = CARD_GAP * s;
            assert_eq!(p.editor.x + p.editor.w, win_w - gap);
            assert_eq!(panel.x, p.editor.x);
            assert_eq!(panel.w, p.editor.w);
            assert_eq!(panel.x + panel.w, win_w - gap);
            assert_eq!(panel.y - (p.editor.y + p.editor.h), gap);
            assert_eq!(p.status_bar.y - (panel.y + panel.h), gap);
            assert_eq!(panel.h, default_panel_height(win_h / s) * s);
        }
    }

    #[test]
    fn default_sizes_at_1184x792_scale_1_25() {
        let state = LayoutState { panel_visible: true, ..Default::default() };
        let p = compute(1184.0, 792.0, &state, 1.25);
        let sb = p.side_bar.unwrap();
        let panel = p.panel.unwrap();
        assert!((sb.w - 236.8 * 1.25).abs() < 0.01, "side bar width {}, expected 296.0", sb.w);
        assert!((sb.x + sb.w - 356.0).abs() < 0.01, "side bar right edge {}, expected 356.0", sb.x + sb.w);
        assert!((panel.h - 211.2 * 1.25).abs() < 0.01, "panel height {}, expected 264.0", panel.h);
    }

    #[test]
    fn default_sizes_at_1440x900_scale_1_stay_300() {
        let state = LayoutState { panel_visible: true, ..Default::default() };
        let p = compute(1440.0, 900.0, &state, 1.0);
        assert_eq!(p.side_bar.unwrap().w, 300.0);
        assert_eq!(p.panel.unwrap().h, 300.0);
    }

    #[test]
    fn default_sizes_respect_minimums_on_narrow_window() {
        let state = LayoutState { panel_visible: true, ..Default::default() };
        let p = compute(600.0, 200.0, &state, 1.0);
        assert_eq!(p.side_bar.unwrap().w, SIDEBAR_MIN);
        assert_eq!(p.panel.unwrap().h, PANEL_MIN);
    }

    #[test]
    fn stored_or_resized_size_wins_over_window_default() {
        let stored = LayoutState {
            sidebar_visible: true,
            sidebar_width: Some(260.0),
            panel_visible: true,
            panel_height: Some(180.0),
            panel_maximized: false,
        };
        let p = compute(1184.0, 792.0, &stored, 1.25);
        assert_eq!(p.side_bar.unwrap().w, 260.0 * 1.25);
        assert_eq!(p.panel.unwrap().h, 180.0 * 1.25);

        let mut resized = LayoutState { panel_visible: true, ..Default::default() };
        resize_sidebar(1440.0, &mut resized, 280.0, 1.0);
        resize_panel(900.0, &mut resized, 250.0, 1.0);
        let p = compute(1184.0, 792.0, &resized, 1.25);
        assert_eq!(p.side_bar.unwrap().w, 280.0 * 1.25);
        assert_eq!(p.panel.unwrap().h, 250.0 * 1.25);
    }
}
