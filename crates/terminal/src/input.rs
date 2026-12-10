//! Terminal key and paste encoding (xterm-compatible).

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct KeyMods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl KeyMods {
    fn param(self) -> u8 {
        1 + u8::from(self.shift) + u8::from(self.alt) * 2 + u8::from(self.ctrl) * 4
    }
}

fn csi_letter(letter: u8, mods: KeyMods, ss3_when_plain: bool) -> Vec<u8> {
    let m = mods.param();
    if m == 1 {
        let prefix = if ss3_when_plain { b'O' } else { b'[' };
        vec![0x1b, prefix, letter]
    } else {
        format!("\x1b[1;{m}{}", letter as char).into_bytes()
    }
}

fn csi_tilde(code: u8, mods: KeyMods) -> Vec<u8> {
    let m = mods.param();
    if m == 1 {
        format!("\x1b[{code}~").into_bytes()
    } else {
        format!("\x1b[{code};{m}~").into_bytes()
    }
}

pub fn encode_key(key: &str, mods: KeyMods, app_cursor: bool) -> Option<Vec<u8>> {
    match key {
        "up" => return Some(csi_letter(b'A', mods, app_cursor)),
        "down" => return Some(csi_letter(b'B', mods, app_cursor)),
        "right" => return Some(csi_letter(b'C', mods, app_cursor)),
        "left" => return Some(csi_letter(b'D', mods, app_cursor)),
        "home" => return Some(csi_letter(b'H', mods, app_cursor)),
        "end" => return Some(csi_letter(b'F', mods, app_cursor)),
        "f1" => return Some(csi_letter(b'P', mods, true)),
        "f2" => return Some(csi_letter(b'Q', mods, true)),
        "f3" => return Some(csi_letter(b'R', mods, true)),
        "f4" => return Some(csi_letter(b'S', mods, true)),
        "insert" => return Some(csi_tilde(2, mods)),
        "delete" => return Some(csi_tilde(3, mods)),
        "pageup" => return Some(csi_tilde(5, mods)),
        "pagedown" => return Some(csi_tilde(6, mods)),
        "f5" => return Some(csi_tilde(15, mods)),
        "f6" => return Some(csi_tilde(17, mods)),
        "f7" => return Some(csi_tilde(18, mods)),
        "f8" => return Some(csi_tilde(19, mods)),
        "f9" => return Some(csi_tilde(20, mods)),
        "f10" => return Some(csi_tilde(21, mods)),
        "f11" => return Some(csi_tilde(23, mods)),
        "f12" => return Some(csi_tilde(24, mods)),
        "enter" => return Some(if mods.alt { b"\x1b\r".to_vec() } else { b"\r".to_vec() }),
        "backspace" => {
            let b = if mods.ctrl { 0x08 } else { 0x7f };
            return Some(if mods.alt { vec![0x1b, b] } else { vec![b] });
        }
        "tab" => {
            return Some(if mods.shift {
                b"\x1b[Z".to_vec()
            } else if mods.alt {
                b"\x1b\t".to_vec()
            } else {
                b"\t".to_vec()
            });
        }
        "escape" => return Some(vec![0x1b]),
        _ => {}
    }

    if mods.ctrl {
        let ctrl_byte = match key {
            "space" | "2" => Some(0x00),
            "[" => Some(0x1b),
            "\\" => Some(0x1c),
            "]" => Some(0x1d),
            "6" => Some(0x1e),
            "-" | "/" => Some(0x1f),
            s if s.len() == 1 => {
                let b = s.as_bytes()[0].to_ascii_lowercase();
                if b.is_ascii_lowercase() { Some(b - b'a' + 1) } else { None }
            }
            _ => None,
        }?;
        return Some(if mods.alt { vec![0x1b, ctrl_byte] } else { vec![ctrl_byte] });
    }

    if mods.alt {
        if key == "space" {
            return Some(b"\x1b ".to_vec());
        }
        let mut chars = key.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            let ch = if mods.shift && ch.is_ascii_lowercase() {
                ch.to_ascii_uppercase()
            } else {
                ch
            };
            let mut out = Vec::with_capacity(1 + ch.len_utf8());
            out.push(0x1b);
            let mut buf = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            return Some(out);
        }
    }

    None
}

pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let mut normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    if !bracketed {
        return normalized.into_bytes();
    }
    while normalized.contains("\x1b[201~") || normalized.contains("\x1b[200~") {
        normalized = normalized.replace("\x1b[201~", "").replace("\x1b[200~", "");
    }
    let mut out = Vec::with_capacity(normalized.len() + 12);
    out.extend_from_slice(b"\x1b[200~");
    out.extend_from_slice(normalized.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
}

use crate::screen::{MouseEncoding, MouseProtocol};

/// Mouse button for terminal mouse reporting (xterm.js `MouseStateService.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseReportButton {
    Left,
    Middle,
    Right,
    None,
    WheelUp,
    WheelDown,
}

/// Mouse action for terminal mouse reporting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseReportAction {
    Down,
    Up,
    Move,
}

/// Mouse event to encode for a terminal application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseReport {
    pub button: MouseReportButton,
    pub action: MouseReportAction,
    /// 1-based cell column.
    pub col: u16,
    /// 1-based cell row.
    pub row: u16,
    /// Pixel x coordinate for SGR-pixels (mode 1016).
    pub x: u16,
    /// Pixel y coordinate for SGR-pixels (mode 1016).
    pub y: u16,
    pub mods: KeyMods,
}

/// Encodes a mouse event according to the active protocol and encoding.
/// Matches xterm.js `MouseStateService.ts:13-151`.
pub fn encode_mouse(
    protocol: MouseProtocol,
    encoding: MouseEncoding,
    mut ev: MouseReport,
) -> Option<Vec<u8>> {
    match protocol {
        MouseProtocol::None => return None,
        MouseProtocol::X10 => {
            if ev.action != MouseReportAction::Down
                || matches!(
                    ev.button,
                    MouseReportButton::None | MouseReportButton::WheelUp | MouseReportButton::WheelDown
                )
            {
                return None;
            }
            ev.mods = KeyMods::default();
        }
        MouseProtocol::Vt200 => {
            if ev.action == MouseReportAction::Move {
                return None;
            }
        }
        MouseProtocol::Drag => {
            if ev.action == MouseReportAction::Move && ev.button == MouseReportButton::None {
                return None;
            }
        }
        MouseProtocol::Any => {}
    }

    let mut code: u8 = (if ev.mods.shift { 4 } else { 0 })
        | (if ev.mods.alt { 8 } else { 0 })
        | (if ev.mods.ctrl { 16 } else { 0 });

    let is_wheel = matches!(ev.button, MouseReportButton::WheelUp | MouseReportButton::WheelDown);
    match ev.button {
        MouseReportButton::WheelUp => code |= 64,
        MouseReportButton::WheelDown => code |= 65,
        _ => {
            let btn = match ev.button {
                MouseReportButton::Left => 0,
                MouseReportButton::Middle => 1,
                MouseReportButton::Right => 2,
                MouseReportButton::None => 3,
                MouseReportButton::WheelUp | MouseReportButton::WheelDown => unreachable!(),
            };
            match ev.action {
                MouseReportAction::Move => code |= 32 | btn,
                MouseReportAction::Up if encoding == MouseEncoding::Default => code |= 3,
                MouseReportAction::Down | MouseReportAction::Up => code |= btn,
            }
        }
    }

    match encoding {
        MouseEncoding::Default => {
            let b = u32::from(code) + 32;
            let c = u32::from(ev.col) + 32;
            let r = u32::from(ev.row) + 32;
            if b > 255 || c > 255 || r > 255 {
                return None;
            }
            Some(vec![0x1b, b'[', b'M', b as u8, c as u8, r as u8])
        }
        MouseEncoding::Sgr => {
            let fin = if ev.action == MouseReportAction::Up && !is_wheel { 'm' } else { 'M' };
            Some(format!("\x1b[<{code};{};{}{fin}", ev.col, ev.row).into_bytes())
        }
        MouseEncoding::SgrPixels => {
            let fin = if ev.action == MouseReportAction::Up && !is_wheel { 'm' } else { 'M' };
            Some(format!("\x1b[<{code};{};{}{fin}", ev.x, ev.y).into_bytes())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: KeyMods = KeyMods { ctrl: false, alt: false, shift: false };
    const CTRL: KeyMods = KeyMods { ctrl: true, alt: false, shift: false };
    const ALT: KeyMods = KeyMods { ctrl: false, alt: true, shift: false };
    const SHIFT: KeyMods = KeyMods { ctrl: false, alt: false, shift: true };
    const ALT_SHIFT: KeyMods = KeyMods { ctrl: false, alt: true, shift: true };

    #[test]
    fn encodes_like_xterm() {
        type Case = (&'static str, KeyMods, bool, Option<&'static [u8]>, &'static str);
        let cases: &[Case] = &[
            ("up", NONE, false, Some(b"\x1b[A"), "up"),
            ("down", NONE, false, Some(b"\x1b[B"), "down"),
            ("right", NONE, false, Some(b"\x1b[C"), "right"),
            ("left", NONE, false, Some(b"\x1b[D"), "left"),
            ("up", NONE, true, Some(b"\x1bOA"), "up (app_cursor)"),
            ("down", NONE, true, Some(b"\x1bOB"), "down (app_cursor)"),
            ("right", NONE, true, Some(b"\x1bOC"), "right (app_cursor)"),
            ("left", NONE, true, Some(b"\x1bOD"), "left (app_cursor)"),
            ("up", CTRL, false, Some(b"\x1b[1;5A"), "ctrl+up"),
            ("up", CTRL, true, Some(b"\x1b[1;5A"), "ctrl+up (app_cursor)"),
            ("home", NONE, false, Some(b"\x1b[H"), "home"),
            ("end", NONE, false, Some(b"\x1b[F"), "end"),
            ("home", NONE, true, Some(b"\x1bOH"), "home (app_cursor)"),
            ("end", NONE, true, Some(b"\x1bOF"), "end (app_cursor)"),
            ("home", CTRL, true, Some(b"\x1b[1;5H"), "ctrl+home (app_cursor)"),
            ("end", CTRL, true, Some(b"\x1b[1;5F"), "ctrl+end (app_cursor)"),
            ("insert", NONE, false, Some(b"\x1b[2~"), "insert"),
            ("delete", NONE, false, Some(b"\x1b[3~"), "delete"),
            ("pageup", NONE, false, Some(b"\x1b[5~"), "pageup"),
            ("pagedown", NONE, false, Some(b"\x1b[6~"), "pagedown"),
            ("delete", SHIFT, false, Some(b"\x1b[3;2~"), "shift+delete"),
            ("f1", NONE, false, Some(b"\x1bOP"), "f1"),
            ("f2", NONE, false, Some(b"\x1bOQ"), "f2"),
            ("f3", NONE, false, Some(b"\x1bOR"), "f3"),
            ("f4", NONE, false, Some(b"\x1bOS"), "f4"),
            ("f1", CTRL, false, Some(b"\x1b[1;5P"), "ctrl+f1"),
            ("f5", NONE, false, Some(b"\x1b[15~"), "f5"),
            ("f6", NONE, false, Some(b"\x1b[17~"), "f6"),
            ("f7", NONE, false, Some(b"\x1b[18~"), "f7"),
            ("f8", NONE, false, Some(b"\x1b[19~"), "f8"),
            ("f9", NONE, false, Some(b"\x1b[20~"), "f9"),
            ("f10", NONE, false, Some(b"\x1b[21~"), "f10"),
            ("f11", NONE, false, Some(b"\x1b[23~"), "f11"),
            ("f12", NONE, false, Some(b"\x1b[24~"), "f12"),
            ("f5", SHIFT, false, Some(b"\x1b[15;2~"), "shift+f5"),
            ("enter", NONE, false, Some(b"\r"), "enter"),
            ("enter", ALT, false, Some(b"\x1b\r"), "alt+enter"),
            ("backspace", NONE, false, Some(b"\x7f"), "backspace"),
            ("backspace", CTRL, false, Some(b"\x08"), "ctrl+backspace"),
            ("backspace", ALT, false, Some(b"\x1b\x7f"), "alt+backspace"),
            ("tab", NONE, false, Some(b"\t"), "tab"),
            ("tab", SHIFT, false, Some(b"\x1b[Z"), "shift+tab"),
            ("escape", NONE, false, Some(b"\x1b"), "escape"),
            ("space", CTRL, false, Some(b"\x00"), "ctrl+space"),
            ("2", CTRL, false, Some(b"\x00"), "ctrl+2"),
            ("[", CTRL, false, Some(b"\x1b"), "ctrl+["),
            ("\\", CTRL, false, Some(b"\x1c"), "ctrl+\\"),
            ("]", CTRL, false, Some(b"\x1d"), "ctrl+]"),
            ("6", CTRL, false, Some(b"\x1e"), "ctrl+6"),
            ("-", CTRL, false, Some(b"\x1f"), "ctrl+-"),
            ("/", CTRL, false, Some(b"\x1f"), "ctrl+/"),
            ("x", ALT, false, Some(b"\x1bx"), "alt+x"),
            ("x", ALT_SHIFT, false, Some(b"\x1bX"), "alt+shift+x"),
            ("a", NONE, false, None, "a"),
            ("a", SHIFT, false, None, "shift+a"),
            ("space", NONE, false, None, "space"),
        ];

        for &(key, mods, app_cursor, expected, label) in cases {
            assert_eq!(
                encode_key(key, mods, app_cursor).as_deref(),
                expected,
                "key {label}"
            );
        }

        for b in b'a'..=b'z' {
            let bytes = [b];
            let key = std::str::from_utf8(&bytes).unwrap();
            let expected = [b - b'a' + 1];
            assert_eq!(
                encode_key(key, CTRL, false).as_deref(),
                Some(expected.as_slice()),
                "key ctrl+{key}"
            );
        }
    }

    #[test]
    fn paste_converts_line_ends() {
        assert_eq!(encode_paste("a\r\nb\nc", false), b"a\rb\rc");
    }

    #[test]
    fn paste_bracketed() {
        assert_eq!(encode_paste("x", true), b"\x1b[200~x\x1b[201~");
    }

    #[test]
    fn paste_strips_bracket_end() {
        assert_eq!(
            encode_paste("a\x1b[201~b\x1b[200~c", true),
            b"\x1b[200~abc\x1b[201~"
        );
    }

    #[test]
    fn mouse_encoding_protocols_and_formats() {
        let ev = |button, action, col, row, mods| MouseReport {
            button,
            action,
            col,
            row,
            x: col * 8,
            y: row * 16,
            mods,
        };
        // X10: down only, strips modifiers.
        assert_eq!(
            encode_mouse(
                MouseProtocol::X10,
                MouseEncoding::Default,
                ev(MouseReportButton::Left, MouseReportAction::Down, 1, 1, KeyMods { shift: true, ctrl: true, alt: false }),
            ),
            Some(vec![0x1b, b'[', b'M', 32, 33, 33])
        );
        assert_eq!(
            encode_mouse(
                MouseProtocol::X10,
                MouseEncoding::Default,
                ev(MouseReportButton::Left, MouseReportAction::Up, 1, 1, KeyMods::default()),
            ),
            None
        );
        // Default drops coords > 223 (224 + 32 = 256 > 255).
        assert_eq!(
            encode_mouse(
                MouseProtocol::Vt200,
                MouseEncoding::Default,
                ev(MouseReportButton::Left, MouseReportAction::Down, 224, 1, KeyMods::default()),
            ),
            None
        );
        // Default release uses button code 3.
        assert_eq!(
            encode_mouse(
                MouseProtocol::Vt200,
                MouseEncoding::Default,
                ev(MouseReportButton::Right, MouseReportAction::Up, 5, 3, KeyMods::default()),
            ),
            Some(vec![0x1b, b'[', b'M', 35, 37, 35])
        );
        // SGR down/up/wheel.
        assert_eq!(
            encode_mouse(
                MouseProtocol::Vt200,
                MouseEncoding::Sgr,
                ev(MouseReportButton::Right, MouseReportAction::Down, 10, 5, KeyMods { shift: false, alt: false, ctrl: true }),
            ),
            Some(b"\x1b[<18;10;5M".to_vec())
        );
        assert_eq!(
            encode_mouse(
                MouseProtocol::Vt200,
                MouseEncoding::Sgr,
                ev(MouseReportButton::Right, MouseReportAction::Up, 10, 5, KeyMods::default()),
            ),
            Some(b"\x1b[<2;10;5m".to_vec())
        );
        assert_eq!(
            encode_mouse(
                MouseProtocol::Vt200,
                MouseEncoding::Sgr,
                ev(MouseReportButton::WheelUp, MouseReportAction::Up, 4, 2, KeyMods::default()),
            ),
            Some(b"\x1b[<64;4;2M".to_vec())
        );
        // Drag vs Any motion.
        assert_eq!(
            encode_mouse(
                MouseProtocol::Drag,
                MouseEncoding::Sgr,
                ev(MouseReportButton::None, MouseReportAction::Move, 4, 2, KeyMods::default()),
            ),
            None
        );
        assert_eq!(
            encode_mouse(
                MouseProtocol::Any,
                MouseEncoding::Sgr,
                ev(MouseReportButton::None, MouseReportAction::Move, 4, 2, KeyMods::default()),
            ),
            Some(b"\x1b[<35;4;2M".to_vec())
        );
        // SGR-pixels uses x,y.
        assert_eq!(
            encode_mouse(
                MouseProtocol::Drag,
                MouseEncoding::SgrPixels,
                ev(MouseReportButton::Left, MouseReportAction::Move, 4, 2, KeyMods::default()),
            ),
            Some(b"\x1b[<32;32;32M".to_vec())
        );
    }
}
