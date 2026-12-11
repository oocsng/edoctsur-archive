//! Codicon name to code point. Names and values come from Code-OSS (see assets/NOTICE.md).
use gpui::{
    Animation, AnimationExt, Div, Font, Hsla, IntoElement, ParentElement, SharedString, Styled,
    StyledText, TextRun, div, px,
};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodiconSegment {
    Text(String),
    Icon { name: String, spin: bool },
}

/// Parses VS Code `$(icon)` / `$(icon~spin)` syntax (with `\$(...)` escape) into text and icon segments.
pub fn parse_codicon_text(input: &str) -> Vec<CodiconSegment> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 2 < bytes.len() && bytes[i + 1] == b'$' && bytes[i + 2] == b'(' {
            buf.push_str("$(");
            i += 3;
            continue;
        }
        if bytes[i] == b'$'
            && i + 1 < bytes.len()
            && bytes[i + 1] == b'('
            && let Some(close_rel) = input[i + 2..].find(')')
        {
            let inner = &input[i + 2..i + 2 + close_rel];
            let (name, spin) = match inner.split_once('~') {
                Some((n, modifier)) => (n, modifier == "spin"),
                None => (inner, false),
            };
            if !name.is_empty() && codepoint(name).is_some() {
                if !buf.is_empty() {
                    out.push(CodiconSegment::Text(std::mem::take(&mut buf)));
                }
                out.push(CodiconSegment::Icon {
                    name: name.to_owned(),
                    spin,
                });
                i += 2 + close_rel + 1;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }

    if !buf.is_empty() {
        out.push(CodiconSegment::Text(buf));
    }
    out
}

/// Renders text containing `$(icon)` / `$(icon~spin)` tokens as an inline flex row.
pub fn render_codicon_text(id_salt: &str, text: &str, icon_size: f32, color: Hsla) -> Div {
    let segments = parse_codicon_text(text);
    let mut row = div().flex().items_center().gap(px(3.0));
    for (idx, seg) in segments.into_iter().enumerate() {
        match seg {
            CodiconSegment::Text(s) => {
                row = row.child(s);
            }
            CodiconSegment::Icon { name, spin } => {
                let el = icon(&name, icon_size, color);
                if spin {
                    // shortcut: GPUI Div lacks CSS rotation transform, so ~spin pulses opacity; switch to rotate when GPUI adds Div transforms.
                    let anim_id = SharedString::from(format!("spin-{id_salt}-{idx}"));
                    row = row.child(el.with_animation(
                        anim_id,
                        Animation::new(Duration::from_millis(1200)).repeat(),
                        |el, delta| {
                            let alpha = 0.35 + 0.65 * (delta * std::f32::consts::TAU).cos().abs();
                            el.opacity(alpha)
                        },
                    ));
                } else {
                    row = row.child(el.into_any_element());
                }
            }
        }
    }
    row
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

    #[test]
    fn parses_codicon_tokens_and_spin() {
        assert_eq!(
            parse_codicon_text("$(repo-sync~spin) Issues \\$(check) $(not-a-real-icon-xyz)"),
            vec![
                CodiconSegment::Icon { name: "repo-sync".into(), spin: true },
                CodiconSegment::Text(" Issues $(check) $(not-a-real-icon-xyz)".into()),
            ]
        );
    }
}
