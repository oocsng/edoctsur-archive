//! Windows accessibility "Text size" scale factor (TextScaleFactor, 100..=225 -> 1.0..=2.25).
use gpui::{App, Global};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiScale(pub f32);

impl Global for UiScale {}

impl Default for UiScale {
    fn default() -> Self {
        Self(1.0)
    }
}

/// Current UI scale factor from the `UiScale` global, defaulting to 1.0 when unset.
pub fn ui_scale(cx: &App) -> f32 {
    cx.try_global::<UiScale>().map_or(1.0, |s| s.0)
}

/// Converts a Windows TextScaleFactor percentage (100..=225) into a scale multiplier (1.0..=2.25).
/// A missing value yields 1.0; out-of-range values clamp to 1.0..=2.25.
pub fn scale_from_percent(percent: Option<u32>) -> f32 {
    match percent {
        Some(p) => p.clamp(100, 225) as f32 / 100.0,
        None => 1.0,
    }
}

/// Reads Windows' `TextScaleFactor` from `HKCU\Software\Microsoft\Accessibility` (1.0 on missing/invalid or non-Windows).
pub fn system_scale() -> f32 {
    #[cfg(windows)]
    {
        let pct = windows_registry::CURRENT_USER
            .open(r"Software\Microsoft\Accessibility")
            .and_then(|k| k.get_u32("TextScaleFactor"))
            .ok();
        scale_from_percent(pct)
    }
    #[cfg(not(windows))]
    {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_converts_and_clamps_to_range() {
        assert_eq!(scale_from_percent(None), 1.0);
        assert_eq!(scale_from_percent(Some(100)), 1.0);
        assert_eq!(scale_from_percent(Some(150)), 1.5);
        assert_eq!(scale_from_percent(Some(225)), 2.25);
        assert_eq!(scale_from_percent(Some(0)), 1.0);
        assert_eq!(scale_from_percent(Some(50)), 1.0);
        assert_eq!(scale_from_percent(Some(300)), 2.25);
        assert_eq!(scale_from_percent(Some(u32::MAX)), 2.25);
    }
}
