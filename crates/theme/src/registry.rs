//! Colour registry defaults and transform evaluator, loaded from `assets/color-registry.json`.
//!
//! Supported transforms (matching Code-OSS's colour registry dump):
//! - `darken`
//! - `lighten`
//! - `transparent`
//! - `opaque`
//! - `oneOf`
//! - `lessProminent`
//! - `ifDefinedThenElse`
//! - `mix`

use crate::color::{Rgba, ThemeKind};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug)]
struct Color {
    r: u8,
    g: u8,
    b: u8,
    a: f64,
}

impl Color {
    const TRANSPARENT: Color = Color { r: 0, g: 0, b: 0, a: 0.0 };

    fn new(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self {
            r: r.clamp(0.0, 255.0) as u8,
            g: g.clamp(0.0, 255.0) as u8,
            b: b.clamp(0.0, 255.0) as u8,
            a: round_float(a.clamp(0.0, 1.0), 3),
        }
    }

    fn from_rgba(c: Rgba) -> Self {
        Self { r: c.r, g: c.g, b: c.b, a: round_float(c.a as f64 / 255.0, 3) }
    }

    fn to_rgba(self) -> Rgba {
        Rgba { r: self.r, g: self.g, b: self.b, a: (self.a * 255.0).round() as u8 }
    }

    fn to_hsla(self) -> (u16, f64, f64, f64) {
        let r = self.r as f64 / 255.0;
        let g = self.g as f64 / 255.0;
        let b = self.b as f64 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let l = (min + max) / 2.0;
        let chroma = max - min;
        let (h, s) = if chroma > 0.0 {
            let s = if l <= 0.5 { chroma / (2.0 * l) } else { chroma / (2.0 - 2.0 * l) }.min(1.0);
            let mut h = if max == r {
                (g - b) / chroma + if g < b { 6.0 } else { 0.0 }
            } else if max == g {
                (b - r) / chroma + 2.0
            } else {
                (r - g) / chroma + 4.0
            };
            h = (h * 60.0).round();
            (h.clamp(0.0, 360.0) as u16, s)
        } else {
            (0, 0.0)
        };
        (h, round_float(s.clamp(0.0, 1.0), 3), round_float(l.clamp(0.0, 1.0), 3), round_float(self.a.clamp(0.0, 1.0), 3))
    }

    fn from_hsla(h: u16, s: f64, l: f64, a: f64) -> Self {
        let h = (h.min(360) as f64) / 360.0;
        let s = round_float(s.clamp(0.0, 1.0), 3);
        let l = round_float(l.clamp(0.0, 1.0), 3);
        let a = round_float(a.clamp(0.0, 1.0), 3);
        let (r, g, b) = if s == 0.0 {
            (l, l, l)
        } else {
            let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
            let p = 2.0 * l - q;
            (hue_to_rgb(p, q, h + 1.0 / 3.0), hue_to_rgb(p, q, h), hue_to_rgb(p, q, h - 1.0 / 3.0))
        };
        Self::new((r * 255.0).round(), (g * 255.0).round(), (b * 255.0).round(), a)
    }

    fn darken(self, factor: f64) -> Self {
        let (h, s, l, a) = self.to_hsla();
        Self::from_hsla(h, s, l - l * factor, a)
    }

    fn lighten(self, factor: f64) -> Self {
        let (h, s, l, a) = self.to_hsla();
        Self::from_hsla(h, s, l + l * factor, a)
    }

    fn transparent(self, factor: f64) -> Self {
        Self::new(self.r as f64, self.g as f64, self.b as f64, self.a * factor)
    }

    fn make_opaque(self, bg: Self) -> Self {
        if self.a == 1.0 || bg.a != 1.0 {
            return self;
        }
        Self::new(
            bg.r as f64 - self.a * (bg.r as f64 - self.r as f64),
            bg.g as f64 - self.a * (bg.g as f64 - self.g as f64),
            bg.b as f64 - self.a * (bg.b as f64 - self.b as f64),
            1.0,
        )
    }

    fn mix(self, other: Self, ratio: f64) -> Self {
        let t = ratio.clamp(0.0, 1.0);
        Self::new(
            self.r as f64 + (other.r as f64 - self.r as f64) * t,
            self.g as f64 + (other.g as f64 - self.g as f64) * t,
            self.b as f64 + (other.b as f64 - self.b as f64) * t,
            self.a + (other.a - self.a) * t,
        )
    }

    fn relative_luminance(self) -> f64 {
        let lin = |v: u8| {
            let c = v as f64 / 255.0;
            if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        round_float(0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b), 4)
    }
}

fn round_float(n: f64, decimals: u32) -> f64 {
    let scale = 10_f64.powi(decimals as i32);
    (n * scale).round() / scale
}

fn hue_to_rgb(p: f64, q: f64, mut t: f64) -> f64 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 0.5 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

#[derive(Clone, Debug)]
enum ColorExpr {
    Null,
    Hex(Rgba),
    Ref(String),
    Darken { value: Box<ColorExpr>, factor: f64 },
    Lighten { value: Box<ColorExpr>, factor: f64 },
    Transparent { value: Box<ColorExpr>, factor: f64 },
    Opaque { value: Box<ColorExpr>, background: Box<ColorExpr> },
    OneOf(Vec<ColorExpr>),
    LessProminent { value: Box<ColorExpr>, background: Box<ColorExpr>, factor: f64, transparency: f64 },
    IfDefinedThenElse { if_key: String, then_expr: Box<ColorExpr>, else_expr: Box<ColorExpr> },
    Mix { color: Box<ColorExpr>, with: Box<ColorExpr>, ratio: f64 },
}

#[derive(Clone, Debug)]
struct Defaults {
    dark: ColorExpr,
    light: ColorExpr,
    hc_dark: ColorExpr,
    hc_light: ColorExpr,
}

impl Defaults {
    fn for_kind(&self, kind: ThemeKind) -> &ColorExpr {
        match kind {
            ThemeKind::Dark => &self.dark,
            ThemeKind::Light => &self.light,
            ThemeKind::HcDark => &self.hc_dark,
            ThemeKind::HcLight => &self.hc_light,
        }
    }
}

pub(crate) struct ColorRegistry {
    entries: HashMap<String, Defaults>,
}

impl ColorRegistry {
    pub(crate) fn builtin() -> &'static ColorRegistry {
        static REG: OnceLock<ColorRegistry> = OnceLock::new();
        REG.get_or_init(|| ColorRegistry::from_json(include_str!("../../../assets/color-registry.json")))
    }

    pub(crate) fn from_json(json: &str) -> Self {
        let root: Value = serde_json::from_str(json).expect("color-registry.json is valid");
        let mut entries = HashMap::new();
        if let Some(obj) = root.as_object() {
            for (id, val) in obj {
                if let Some(d) = val.as_object() {
                    entries.insert(
                        id.clone(),
                        Defaults {
                            dark: parse_expr(d.get("dark")),
                            light: parse_expr(d.get("light")),
                            hc_dark: parse_expr(d.get("hcDark")),
                            hc_light: parse_expr(d.get("hcLight")),
                        },
                    );
                }
            }
        }
        Self { entries }
    }

    pub(crate) fn resolve(&self, key: &str, kind: ThemeKind, theme_colors: &HashMap<String, Rgba>) -> Option<Rgba> {
        let mut visiting = Vec::new();
        self.resolve_key(key, kind, theme_colors, &mut visiting).map(Color::to_rgba)
    }

    fn resolve_key<'a>(
        &'a self,
        key: &'a str,
        kind: ThemeKind,
        theme_colors: &HashMap<String, Rgba>,
        visiting: &mut Vec<&'a str>,
    ) -> Option<Color> {
        if let Some(c) = theme_colors.get(key) {
            return Some(Color::from_rgba(*c));
        }
        let defaults = self.entries.get(key)?;
        if visiting.contains(&key) {
            return None;
        }
        visiting.push(key);
        let result = self.eval(defaults.for_kind(kind), kind, theme_colors, visiting);
        visiting.pop();
        result
    }

    fn eval<'a>(
        &'a self,
        expr: &'a ColorExpr,
        kind: ThemeKind,
        theme_colors: &HashMap<String, Rgba>,
        visiting: &mut Vec<&'a str>,
    ) -> Option<Color> {
        match expr {
            ColorExpr::Null => None,
            ColorExpr::Hex(c) => Some(Color::from_rgba(*c)),
            ColorExpr::Ref(id) => self.resolve_key(id, kind, theme_colors, visiting),
            ColorExpr::Darken { value, factor } => Some(self.eval(value, kind, theme_colors, visiting)?.darken(*factor)),
            ColorExpr::Lighten { value, factor } => Some(self.eval(value, kind, theme_colors, visiting)?.lighten(*factor)),
            ColorExpr::Transparent { value, factor } => Some(self.eval(value, kind, theme_colors, visiting)?.transparent(*factor)),
            ColorExpr::Opaque { value, background } => {
                let bg = self.eval(background, kind, theme_colors, visiting);
                let fg = self.eval(value, kind, theme_colors, visiting)?;
                Some(match bg {
                    Some(bg) => fg.make_opaque(bg),
                    None => fg,
                })
            }
            ColorExpr::OneOf(values) => {
                for candidate in values {
                    if let Some(c) = self.eval(candidate, kind, theme_colors, visiting) {
                        return Some(c);
                    }
                }
                None
            }
            ColorExpr::IfDefinedThenElse { if_key, then_expr, else_expr } => {
                let branch = if theme_colors.contains_key(if_key.as_str()) { then_expr } else { else_expr };
                self.eval(branch, kind, theme_colors, visiting)
            }
            ColorExpr::Mix { color, with, ratio } => {
                let primary = self.eval(color, kind, theme_colors, visiting).unwrap_or(Color::TRANSPARENT);
                let other = self.eval(with, kind, theme_colors, visiting).unwrap_or(Color::TRANSPARENT);
                Some(primary.mix(other, *ratio))
            }
            ColorExpr::LessProminent { value, background, factor, transparency } => {
                let from = self.eval(value, kind, theme_colors, visiting)?;
                let Some(bg) = self.eval(background, kind, theme_colors, visiting) else {
                    return Some(from.transparent(*factor * *transparency));
                };
                let f = if *factor == 0.0 { 0.5 } else { *factor };
                let lum_from = from.relative_luminance();
                let lum_bg = bg.relative_luminance();
                let adjusted = if lum_from < lum_bg {
                    from.lighten(f * (lum_bg - lum_from) / lum_bg)
                } else if lum_from > lum_bg {
                    from.darken(f * (lum_from - lum_bg) / lum_from)
                } else {
                    from
                };
                Some(adjusted.transparent(*transparency))
            }
        }
    }
}

fn parse_expr(val: Option<&Value>) -> ColorExpr {
    let Some(val) = val else { return ColorExpr::Null };
    match val {
        Value::Null => ColorExpr::Null,
        Value::String(s) => {
            if s.starts_with('#') {
                Rgba::parse(s).map(ColorExpr::Hex).unwrap_or(ColorExpr::Null)
            } else {
                ColorExpr::Ref(s.clone())
            }
        }
        Value::Object(obj) => match obj.get("op").and_then(Value::as_str) {
            Some("darken") => ColorExpr::Darken {
                value: Box::new(parse_expr(obj.get("value"))),
                factor: obj.get("factor").and_then(Value::as_f64).unwrap_or(0.0),
            },
            Some("lighten") => ColorExpr::Lighten {
                value: Box::new(parse_expr(obj.get("value"))),
                factor: obj.get("factor").and_then(Value::as_f64).unwrap_or(0.0),
            },
            Some("transparent") => ColorExpr::Transparent {
                value: Box::new(parse_expr(obj.get("value"))),
                factor: obj.get("factor").and_then(Value::as_f64).unwrap_or(1.0),
            },
            Some("opaque") => ColorExpr::Opaque {
                value: Box::new(parse_expr(obj.get("value"))),
                background: Box::new(parse_expr(obj.get("background"))),
            },
            Some("oneOf") => ColorExpr::OneOf(
                obj.get("values")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(|v| parse_expr(Some(v))).collect())
                    .unwrap_or_default(),
            ),
            Some("lessProminent") => ColorExpr::LessProminent {
                value: Box::new(parse_expr(obj.get("value"))),
                background: Box::new(parse_expr(obj.get("background"))),
                factor: obj.get("factor").and_then(Value::as_f64).unwrap_or(0.5),
                transparency: obj.get("transparency").and_then(Value::as_f64).unwrap_or(1.0),
            },
            Some("ifDefinedThenElse") => ColorExpr::IfDefinedThenElse {
                if_key: obj.get("if").and_then(Value::as_str).unwrap_or_default().to_string(),
                then_expr: Box::new(parse_expr(obj.get("then"))),
                else_expr: Box::new(parse_expr(obj.get("else"))),
            },
            Some("mix") => ColorExpr::Mix {
                color: Box::new(parse_expr(obj.get("color"))),
                with: Box::new(parse_expr(obj.get("with"))),
                ratio: obj.get("ratio").and_then(Value::as_f64).unwrap_or(0.5),
            },
            _ => ColorExpr::Null,
        },
        _ => ColorExpr::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cyclic_reference_is_none_not_overflow() {
        let reg = ColorRegistry::from_json(
            r##"{
                "a": { "dark": "b", "light": "b", "hcDark": "b", "hcLight": "b" },
                "b": { "dark": "a", "light": "a", "hcDark": "a", "hcLight": "a" },
                "c": { "dark": { "op": "darken", "value": "c", "factor": 0.1 }, "light": null, "hcDark": null, "hcLight": null },
                "d": { "dark": "#112233", "light": "#112233", "hcDark": "#112233", "hcLight": "#112233" }
            }"##,
        );
        let empty = HashMap::new();
        assert_eq!(reg.resolve("a", ThemeKind::Dark, &empty), None);
        assert_eq!(reg.resolve("c", ThemeKind::Dark, &empty), None);
        assert_eq!(reg.resolve("d", ThemeKind::Dark, &empty), Rgba::parse("#112233"));
    }
}
