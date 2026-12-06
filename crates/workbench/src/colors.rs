//! Theme colours for the views. A key the theme does not know paints magenta so gaps show up.
use edoctsur_theme::{Rgba, Theme};
use gpui::{App, Global, Hsla, rgb, rgba};

pub struct ThemeGlobal(pub Theme);
impl Global for ThemeGlobal {}

pub fn hsla(c: Rgba) -> Hsla {
    rgba(u32::from_be_bytes([c.r, c.g, c.b, c.a])).into()
}

pub fn color(cx: &App, key: &str) -> Hsla {
    match cx.global::<ThemeGlobal>().0.color(key) {
        Some(c) => hsla(c),
        None => rgb(0xff00ff).into(),
    }
}

/// Resolves the first defined theme colour key in `keys`, following CSS `var(--a, var(--b))` fallbacks.
pub fn rgba_or(cx: &App, keys: &[&str]) -> Option<Rgba> {
    let theme = &cx.global::<ThemeGlobal>().0;
    keys.iter().find_map(|k| theme.color(k))
}

/// Like [`color`], trying fallback keys in order before falling back to magenta.
pub fn color_or(cx: &App, keys: &[&str]) -> Hsla {
    rgba_or(cx, keys).map_or_else(|| rgb(0xff00ff).into(), hsla)
}

/// Composites `fg` over opaque `bg` in sRGB with `weight` in `0.0..=1.0` (CSS `color-mix(in srgb, fg p%, bg)`).
pub fn mix_srgb(fg: Rgba, bg: Rgba, weight: f32) -> Rgba {
    let w = (weight * (fg.a as f32 / 255.0)).clamp(0.0, 1.0);
    let blend = |a: u8, b: u8| (a as f32 * w + b as f32 * (1.0 - w)).round().clamp(0.0, 255.0) as u8;
    Rgba { r: blend(fg.r, bg.r), g: blend(fg.g, bg.g), b: blend(fg.b, bg.b), a: 255 }
}
