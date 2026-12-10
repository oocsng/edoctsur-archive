//! Terminal cell types: colour, style flags and cell storage.

/// Foreground or background colour of a terminal cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// Bitmask of SGR text style attributes.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Flags(pub u16);

impl Flags {
    pub const BOLD: Self = Self(1 << 0);
    pub const DIM: Self = Self(1 << 1);
    pub const ITALIC: Self = Self(1 << 2);
    pub const UNDERLINE: Self = Self(1 << 3);
    pub const BLINK: Self = Self(1 << 4);
    pub const INVERSE: Self = Self(1 << 5);
    pub const INVISIBLE: Self = Self(1 << 6);
    pub const STRIKETHROUGH: Self = Self(1 << 7);
    pub const OVERLINE: Self = Self(1 << 8);

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    #[inline]
    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }
}

/// One cell in the terminal grid.
///
/// `ch` is the base character and `combining` holds any combining marks (`None`
/// in almost every cell, avoiding heap allocation). A blank cell has `ch: ' '`
/// with `width: 1`; the right half of a wide character has `ch: ' '` with
/// `width: 0`.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub ch: char,
    pub combining: Option<Box<str>>,
    pub width: u8,
    pub fg: Color,
    pub bg: Color,
    pub flags: Flags,
}

impl Cell {
    pub fn blank() -> Self {
        Self::blank_with_bg(Color::Default)
    }

    pub fn blank_with_bg(bg: Color) -> Self {
        Self {
            ch: ' ',
            combining: None,
            width: 1,
            fg: Color::Default,
            bg,
            flags: Flags::default(),
        }
    }

    pub(crate) fn continuation(fg: Color, bg: Color, flags: Flags) -> Self {
        Self {
            ch: ' ',
            combining: None,
            width: 0,
            fg,
            bg,
            flags,
        }
    }

    /// Returns the cell's rendered text (`""` for wide-char continuations).
    pub fn text(&self) -> String {
        if self.width == 0 {
            return String::new();
        }
        match &self.combining {
            None => self.ch.to_string(),
            Some(extra) => {
                let mut s = String::with_capacity(self.ch.len_utf8() + extra.len());
                s.push(self.ch);
                s.push_str(extra);
                s
            }
        }
    }

    pub(crate) fn push_combining(&mut self, c: char) {
        let mut s = match self.combining.take() {
            Some(existing) => String::from(existing),
            None => String::new(),
        };
        s.push(c);
        self.combining = Some(s.into_boxed_str());
    }
}
