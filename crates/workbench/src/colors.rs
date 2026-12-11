//! Theme colours for the views. A key the theme does not know paints magenta so gaps show up.
use edoctsur_extensions::ColorContribution;
use edoctsur_theme::{Rgba, Theme, ThemeKind};
use gpui::{App, Global, Hsla, rgb, rgba};
use serde_json::Value;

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

/// Parses a CSS colour string (`#hex`, `rgb(...)`, `rgba(...)`, `hsl(...)`, `hsla(...)`,
/// `"transparent"`, or common CSS named colours).
pub fn parse_css_color(s: &str) -> Option<Rgba> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if s.starts_with('#') {
        return Rgba::parse(s);
    }
    let lower = s.to_ascii_lowercase();
    if lower == "transparent" {
        return Some(Rgba { r: 0, g: 0, b: 0, a: 0 });
    }
    if let Some(inner) = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return parse_rgb_args(inner);
    }
    if let Some(inner) = lower
        .strip_prefix("hsla(")
        .or_else(|| lower.strip_prefix("hsl("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return parse_hsl_args(inner);
    }
    named_css_color(&lower)
}

fn parse_channel(tok: &str) -> Option<u8> {
    let tok = tok.trim();
    if let Some(pct) = tok.strip_suffix('%') {
        let v: f32 = pct.trim().parse().ok()?;
        Some((v * 2.55).round().clamp(0.0, 255.0) as u8)
    } else {
        let v: f32 = tok.parse().ok()?;
        Some(v.round().clamp(0.0, 255.0) as u8)
    }
}

fn parse_alpha(tok: &str) -> Option<u8> {
    let tok = tok.trim();
    let v = if let Some(pct) = tok.strip_suffix('%') {
        pct.trim().parse::<f32>().ok()? / 100.0
    } else {
        tok.parse::<f32>().ok()?
    };
    Some((v * 255.0).round().clamp(0.0, 255.0) as u8)
}

fn split_func_args(inner: &str) -> Vec<&str> {
    if inner.contains(',') {
        inner.split(',').map(str::trim).filter(|s| !s.is_empty()).collect()
    } else {
        let mut parts = Vec::new();
        for seg in inner.split('/') {
            parts.extend(seg.split_ascii_whitespace());
        }
        parts
    }
}

fn parse_rgb_args(inner: &str) -> Option<Rgba> {
    let parts = split_func_args(inner);
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    let r = parse_channel(parts[0])?;
    let g = parse_channel(parts[1])?;
    let b = parse_channel(parts[2])?;
    let a = if parts.len() == 4 { parse_alpha(parts[3])? } else { 255 };
    Some(Rgba { r, g, b, a })
}

fn parse_hsl_args(inner: &str) -> Option<Rgba> {
    let parts = split_func_args(inner);
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    let h_str = parts[0].strip_suffix("deg").unwrap_or(parts[0]).trim();
    let h = h_str.parse::<f32>().ok()?.rem_euclid(360.0) / 360.0;
    let s = parts[1].strip_suffix('%')?.trim().parse::<f32>().ok()?.clamp(0.0, 100.0) / 100.0;
    let l = parts[2].strip_suffix('%')?.trim().parse::<f32>().ok()?.clamp(0.0, 100.0) / 100.0;
    let a = if parts.len() == 4 { parse_alpha(parts[3])? } else { 255 };

    let (r, g, b) = if s == 0.0 {
        (l, l, l)
    } else {
        let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
        let p = 2.0 * l - q;
        let hue = |mut t: f32| {
            if t < 0.0 { t += 1.0; }
            if t > 1.0 { t -= 1.0; }
            if t < 1.0 / 6.0 { p + (q - p) * 6.0 * t }
            else if t < 0.5 { q }
            else if t < 2.0 / 3.0 { p + (q - p) * (2.0 / 3.0 - t) * 6.0 }
            else { p }
        };
        (hue(h + 1.0 / 3.0), hue(h), hue(h - 1.0 / 3.0))
    };
    Some(Rgba {
        r: (r * 255.0).round().clamp(0.0, 255.0) as u8,
        g: (g * 255.0).round().clamp(0.0, 255.0) as u8,
        b: (b * 255.0).round().clamp(0.0, 255.0) as u8,
        a,
    })
}

fn named_css_color(name: &str) -> Option<Rgba> {
    let hex = match name {
        "black" => "#000000",
        "white" => "#ffffff",
        "red" => "#ff0000",
        "lime" => "#00ff00",
        "blue" => "#0000ff",
        "yellow" => "#ffff00",
        "cyan" | "aqua" => "#00ffff",
        "magenta" | "fuchsia" => "#ff00ff",
        "silver" => "#c0c0c0",
        "gray" | "grey" => "#808080",
        "maroon" => "#800000",
        "olive" => "#808000",
        "green" => "#008000",
        "purple" => "#800080",
        "teal" => "#008080",
        "navy" => "#000080",
        "orange" => "#ffa500",
        "pink" => "#ffc0cb",
        "brown" => "#a52a2a",
        "gold" => "#ffd700",
        "coral" => "#ff7f50",
        "crimson" => "#dc143c",
        "indigo" => "#4b0082",
        "violet" => "#ee82ee",
        "darkred" => "#8b0000",
        "darkgreen" => "#006400",
        "darkblue" => "#00008b",
        "lightgray" | "lightgrey" => "#d3d3d3",
        "darkgray" | "darkgrey" => "#a9a9a9",
        "lightblue" => "#add8e6",
        "lightgreen" => "#90ee90",
        "lightyellow" => "#ffffe0",
        "rebeccapurple" => "#663399",
        _ => return None,
    };
    Rgba::parse(hex)
}

fn resolve_color_id(
    id: &str,
    theme: &Theme,
    contributed: &[ColorContribution],
    depth: usize,
) -> Option<Rgba> {
    if depth > 16 || id.is_empty() {
        return None;
    }
    if let Some(c) = theme.color(id) {
        return Some(c);
    }
    let contrib = contributed.iter().rev().find(|c| c.id == id)?;
    let def = match theme.kind {
        ThemeKind::Light => contrib.light.as_str(),
        ThemeKind::Dark => contrib.dark.as_str(),
        ThemeKind::HcDark => contrib.high_contrast.as_deref().unwrap_or(&contrib.dark),
        ThemeKind::HcLight => contrib.high_contrast_light.as_deref().unwrap_or(&contrib.light),
    };
    if let Some(c) = parse_css_color(def) {
        return Some(c);
    }
    resolve_color_id(def, theme, contributed, depth + 1)
}

/// Resolves a CSS colour string or a ThemeColor reference (`{"id": "..."}`).
/// A theme colour wins over a contributed default; contributed defaults may chain to other colour ids.
pub fn resolve_color(v: &Value, theme: &Theme, contributed: &[ColorContribution]) -> Option<Hsla> {
    match v {
        Value::String(s) => parse_css_color(s).map(hsla),
        Value::Object(obj) => obj
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| resolve_color_id(id, theme, contributed, 0))
            .map(hsla),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn load_theme(rel: &str, ui_theme: &str) -> Theme {
        Theme::load(&crate::resources::resources_dir().join(rel), ui_theme).unwrap()
    }

    #[test]
    fn theme_color_ref_resolves() {
        let dark = load_theme("extensions/theme-defaults/themes/2026-dark.json", "vs-dark");
        let expected = hsla(dark.color("tab.inactiveBackground").unwrap());
        let resolved = resolve_color(&json!({ "id": "tab.inactiveBackground" }), &dark, &[]);
        assert_eq!(resolved, Some(expected));

        // Direct CSS rgba string (trailing-spaces shape).
        let red = resolve_color(&json!("rgba(255, 0, 0, 0.3)"), &dark, &[]).unwrap();
        let expected_red = hsla(Rgba { r: 255, g: 0, b: 0, a: 77 });
        assert_eq!(red, expected_red);
    }

    #[test]
    fn contributed_color_default_by_theme_kind() {
        let dark = load_theme("extensions/theme-defaults/themes/2026-dark.json", "vs-dark");
        let light = load_theme("extensions/theme-defaults/themes/2026-light.json", "vs");

        let contributed = vec![
            ColorContribution {
                id: "rainbowtrack2".into(),
                description: "Rainbow column 2".into(),
                light: "#112233".into(),
                dark: "#445566".into(),
                high_contrast: Some("#778899".into()),
                high_contrast_light: None,
            },
            ColorContribution {
                id: "rainbowtrack_chain".into(),
                description: "Chains to rainbowtrack2".into(),
                light: "rainbowtrack2".into(),
                dark: "tab.inactiveBackground".into(),
                high_contrast: None,
                high_contrast_light: None,
            },
            ColorContribution {
                // Theme colour must win over contributed default.
                id: "tab.inactiveBackground".into(),
                description: "Override attempt".into(),
                light: "#000000".into(),
                dark: "#000000".into(),
                high_contrast: None,
                high_contrast_light: None,
            },
        ];

        assert_eq!(
            resolve_color(&json!({ "id": "rainbowtrack2" }), &dark, &contributed),
            Some(hsla(Rgba::parse("#445566").unwrap())),
        );
        assert_eq!(
            resolve_color(&json!({ "id": "rainbowtrack2" }), &light, &contributed),
            Some(hsla(Rgba::parse("#112233").unwrap())),
        );
        // Chained contributed default -> another contributed colour (light) or theme colour (dark).
        assert_eq!(
            resolve_color(&json!({ "id": "rainbowtrack_chain" }), &light, &contributed),
            Some(hsla(Rgba::parse("#112233").unwrap())),
        );
        assert_eq!(
            resolve_color(&json!({ "id": "rainbowtrack_chain" }), &dark, &contributed),
            Some(hsla(dark.color("tab.inactiveBackground").unwrap())),
        );
        // Theme colour wins over contributed default.
        assert_eq!(
            resolve_color(&json!({ "id": "tab.inactiveBackground" }), &dark, &contributed),
            Some(hsla(dark.color("tab.inactiveBackground").unwrap())),
        );
    }
}
