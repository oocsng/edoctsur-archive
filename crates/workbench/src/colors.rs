//! Theme colours for the views. A key the theme does not know paints magenta so gaps show up.
use edoctsur_theme::Theme;
use gpui::{App, Global, Hsla, rgb, rgba};

pub struct ThemeGlobal(pub Theme);
impl Global for ThemeGlobal {}

pub fn hsla(c: edoctsur_theme::Rgba) -> Hsla {
    rgba(u32::from_be_bytes([c.r, c.g, c.b, c.a])).into()
}

pub fn color(cx: &App, key: &str) -> Hsla {
    match cx.global::<ThemeGlobal>().0.color(key) {
        Some(c) => hsla(c),
        None => rgb(0xff00ff).into(),
    }
}
