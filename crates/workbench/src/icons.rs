//! Codicon name to code point. Names and values come from Code-OSS (see assets/NOTICE.md).
use gpui::{Div, Font, Hsla, ParentElement, SharedString, StyledText, Styled, TextRun, div, px};
use std::collections::HashMap;
use std::sync::OnceLock;

pub fn codepoint(name: &str) -> Option<char> {
    static MAP: OnceLock<HashMap<String, u32>> = OnceLock::new();
    let map = MAP.get_or_init(|| {
        serde_json::from_str(include_str!("../../../assets/codicons/codicons.json")).expect("codicons.json is valid")
    });
    map.get(name).copied().and_then(char::from_u32)
}

/// A codicon glyph from the bundled font (registered in app.rs), `size` px square, in `color`.
/// The font has no space glyph and gpui derives its tab stop from the first run's font (a zero tab stop is
/// rejected by DirectWrite and the whole line fails to lay out), so the glyph follows a zero-width space
/// set in the UI font.
pub fn icon(name: &str, size: f32, color: Hsla) -> Div {
    glyph("codicon", codepoint(name), size, color)
}

/// One glyph of font `family` (see `icon` for the leading zero-width space).
pub fn glyph(family: impl Into<SharedString>, ch: Option<char>, size: f32, color: Hsla) -> Div {
    const LEAD: &str = "\u{200b}";
    let glyph = ch.map(String::from).unwrap_or_default();
    let run = |len: usize, family: SharedString| TextRun {
        len,
        font: Font { family, features: Default::default(), weight: Default::default(), style: Default::default(), fallbacks: None },
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let runs = vec![run(LEAD.len(), "Segoe UI".into()), run(glyph.len(), family.into())];
    div().text_size(px(size)).line_height(px(size)).w(px(size)).h(px(size)).child(StyledText::new(format!("{LEAD}{glyph}")).with_runs(runs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_activity_bar_icons() {
        for n in ["files", "search", "source-control", "debug-alt", "extensions", "account", "settings-gear", "chevron-right", "close", "circle-filled"] {
            assert!(codepoint(n).is_some(), "{n}");
        }
    }
}
