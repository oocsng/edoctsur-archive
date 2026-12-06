#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    /// `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`.
    pub fn parse(s: &str) -> Option<Rgba> {
        let hex = s.strip_prefix('#')?;
        if !hex.is_ascii() {
            return None;
        }
        let nibble = |i: usize| u8::from_str_radix(&hex[i..=i], 16).ok().map(|n| n * 17);
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        match hex.len() {
            3 => Some(Rgba { r: nibble(0)?, g: nibble(1)?, b: nibble(2)?, a: 255 }),
            4 => Some(Rgba { r: nibble(0)?, g: nibble(1)?, b: nibble(2)?, a: nibble(3)? }),
            6 => Some(Rgba { r: byte(0)?, g: byte(2)?, b: byte(4)?, a: 255 }),
            8 => Some(Rgba { r: byte(0)?, g: byte(2)?, b: byte(4)?, a: byte(6)? }),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeKind {
    Dark,
    Light,
    HcDark,
    HcLight,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_forms() {
        assert_eq!(Rgba::parse("#1f1f1f"), Some(Rgba { r: 0x1f, g: 0x1f, b: 0x1f, a: 255 }));
        assert_eq!(Rgba::parse("#3994BCB3").unwrap().a, 0xB3);
        assert_eq!(Rgba::parse("#abc").unwrap().r, 0xaa);
        assert_eq!(Rgba::parse("#abcd"), Some(Rgba { r: 0xaa, g: 0xbb, b: 0xcc, a: 0xdd }));
        assert!(Rgba::parse("red").is_none());
        assert!(Rgba::parse("#12345").is_none());
        assert!(Rgba::parse("#gggggg").is_none());
        assert!(Rgba::parse("#é1é1é1").is_none());
    }
}
