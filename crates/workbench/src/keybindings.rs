//! User `keybindings.json` parser and reloader (VS Code JSONC format).

use crate::commands::COMMANDS;
use crate::keymap::{KEYMAP, Keymap};
use crate::settings::user_keybindings_path;
use crate::when::Expr;
use serde_json::Value;

/// Initial content written when creating a new `keybindings.json`.
pub const INITIAL_KEYBINDINGS_JSON: &str = "// Place your key bindings in this file to override the defaults\n[\n]";

/// Initial content written when creating a new `settings.json`.
pub const INITIAL_SETTINGS_JSON: &str = "{\n}";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserBinding {
    /// `keystroke_name` form, chords space-separated (e.g. `"ctrl-k ctrl-s"`).
    /// Empty only on a removal entry that omits `"key"` (removes every default for `command`).
    pub keys: String,
    pub command: String,
    pub remove: bool,
    pub when: Option<Expr>,
    pub when_text: Option<String>,
    /// The extension that contributed the binding.
    pub ext_id: Option<String>,
}

fn is_known_command(id: &str, extra: &[&str]) -> bool {
    COMMANDS.iter().any(|c| c.id == id)
        || KEYMAP.iter().any(|(_, c)| *c == id)
        || extra.contains(&id)
}

fn normalize_key(raw: &str) -> Result<String, String> {
    let key = match raw {
        "esc" => "escape",
        "del" => "delete",
        "bs" => "backspace",
        "pgup" => "pageup",
        "pgdn" => "pagedown",
        "ins" => "insert",
        "oem_period" => ".",
        "oem_comma" => ",",
        "oem_minus" => "-",
        "oem_plus" => "=",
        "oem_1" => ";",
        "oem_2" => "/",
        "oem_3" => "`",
        "oem_4" => "[",
        "oem_5" => "\\",
        "oem_6" => "]",
        "oem_7" => "'",
        other => other,
    };
    let known = match key {
        "enter" | "tab" | "escape" | "backspace" | "delete" | "insert" | "space" | "left" | "right" | "up" | "down" | "home"
        | "end" | "pageup" | "pagedown" => true,
        _ if key.len() == 1 && key.as_bytes()[0].is_ascii_graphic() => true,
        _ if key.starts_with('f') && key[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) => true,
        _ => false,
    };
    if known {
        Ok(key.to_string())
    } else {
        Err(format!("unknown key {raw:?}"))
    }
}

fn parse_single_key(part: &str) -> Result<String, String> {
    let lower = part.to_ascii_lowercase();
    if lower == "+" {
        return Ok("+".to_string());
    }
    let (prefix, trailing_plus) = match lower.strip_suffix("++") {
        Some(p) => (p, true),
        None => (lower.as_str(), false),
    };
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut win = false;
    let mut key: Option<String> = trailing_plus.then(|| "+".to_string());

    for tok in prefix.split('+') {
        if tok.is_empty() {
            return Err(format!("invalid key {part:?}"));
        }
        match tok {
            "ctrl" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            "win" | "meta" | "cmd" => win = true,
            other => {
                if key.is_some() {
                    return Err(format!("multiple keys in {part:?}"));
                }
                key = Some(normalize_key(other)?);
            }
        }
    }
    let key = match key {
        Some(k) => k,
        // modifiers alone ("ctrl+shift"), as VS Code saves them: the last in Code-OSS order is the key, matching the define widget's "ctrl-shift"
        None => {
            let (on, name) = [(&mut alt, "alt"), (&mut shift, "shift"), (&mut ctrl, "ctrl")]
                .into_iter()
                .find(|(on, _)| **on)
                .ok_or_else(|| format!("missing key in {part:?}"))?;
            *on = false;
            name.to_string()
        }
    };
    let mut out = String::new();
    for (on, name) in [(ctrl, "ctrl-"), (alt, "alt-"), (shift, "shift-"), (win, "win-")] {
        if on {
            out += name;
        }
    }
    out += &key;
    Ok(out)
}

fn parse_keys(raw: &str) -> Result<String, String> {
    let parts: Vec<&str> = raw.split_ascii_whitespace().collect();
    if parts.is_empty() {
        return Err("empty key".into());
    }
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        out.push(parse_single_key(part)?);
    }
    Ok(out.join(" "))
}

fn parse_checked(text: &str, extra_commands: &[&str]) -> Result<(Vec<UserBinding>, Vec<String>), String> {
    let json: Value = jsonc_parser::parse_to_serde_value(text, &Default::default()).map_err(|e| format!("keybindings.json: {e}"))?;
    let Some(entries) = json.as_array() else {
        return Err("keybindings.json: expected a JSON array".into());
    };
    let mut bindings = Vec::new();
    let mut warnings = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        let Some(obj) = entry.as_object() else {
            warnings.push(format!("keybindings.json[{idx}]: expected an object"));
            continue;
        };
        let Some(command_raw) = obj.get("command").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            warnings.push(format!("keybindings.json[{idx}]: missing or invalid \"command\""));
            continue;
        };
        let (remove, cmd_id) = match command_raw.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, command_raw),
        };
        if cmd_id.is_empty() || !is_known_command(cmd_id, extra_commands) {
            warnings.push(format!("keybindings.json[{idx}]: unknown command {cmd_id:?}"));
            continue;
        }
        let keys = match obj.get("key") {
            None | Some(Value::Null) if remove => String::new(),
            Some(Value::String(s)) if remove && s.trim().is_empty() => String::new(),
            Some(Value::String(s)) => match parse_keys(s) {
                Ok(k) => k,
                Err(e) => {
                    warnings.push(format!("keybindings.json[{idx}]: {e}"));
                    continue;
                }
            },
            _ => {
                warnings.push(format!("keybindings.json[{idx}]: missing or invalid \"key\""));
                continue;
            }
        };
        let (when, when_text) = match obj.get("when") {
            None | Some(Value::Null) => (None, None),
            Some(Value::String(s)) if s.trim().is_empty() => (None, None),
            Some(Value::String(s)) => match Expr::parse(s) {
                Ok(expr) => (Some(expr), Some(s.clone())),
                Err(e) => {
                    warnings.push(format!("keybindings.json[{idx}]: invalid \"when\" {s:?}: {e}"));
                    continue;
                }
            },
            _ => {
                warnings.push(format!("keybindings.json[{idx}]: invalid \"when\" (expected string)"));
                continue;
            }
        };
        if obj.get("args").is_some_and(|v| !v.is_null()) {
            warnings.push(format!("keybindings.json[{idx}]: ignoring unsupported \"args\" for {cmd_id:?}"));
        }
        bindings.push(UserBinding { keys, command: cmd_id.to_string(), remove, when, when_text, ext_id: None });
    }
    Ok((bindings, warnings))
}

pub fn parse(text: &str) -> (Vec<UserBinding>, Vec<String>) {
    match parse_checked(text, &[]) {
        Ok(res) => res,
        Err(e) => (Vec::new(), vec![e]),
    }
}

/// Converts extension `contributes.keybindings` entries into `UserBinding`s.
pub fn from_contributions(contribs: &[edoctsur_extensions::KeybindingContribution]) -> Vec<UserBinding> {
    let mut out = Vec::new();
    for c in contribs {
        let Ok(keys) = parse_keys(&c.key) else {
            continue;
        };
        let (when, when_text) = match c.when.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            None => (None, None),
            Some(w) => match Expr::parse(w) {
                Ok(expr) => (Some(expr), Some(w.to_owned())),
                Err(_) => continue,
            },
        };
        out.push(UserBinding {
            keys,
            command: c.command.clone(),
            remove: false,
            when,
            when_text,
            ext_id: Some(c.ext_id.clone()),
        });
    }
    out
}

/// Re-reads `keybindings.json` (`None`: missing file, so defaults) against `current`.
/// Invalid JSON keeps `current` with one warning.
pub fn reload(text: Option<&str>, current: &Keymap) -> (Keymap, Vec<String>) {
    reload_with_commands(text, current, &[])
}

pub fn reload_with_commands(text: Option<&str>, current: &Keymap, extra_commands: &[&str]) -> (Keymap, Vec<String>) {
    let ext = current.ext_bindings().to_vec();
    let mut allowed: Vec<&str> = extra_commands.to_vec();
    for b in &ext {
        allowed.push(b.command.as_str());
    }
    match text {
        None => (Keymap::with_extensions(Vec::new(), ext), Vec::new()),
        Some(t) => match parse_checked(t, &allowed) {
            Ok((bindings, warnings)) => (Keymap::with_extensions(bindings, ext), warnings),
            Err(e) => (current.clone(), vec![e]),
        },
    }
}

/// Loads the user's `keybindings.json` at startup, logging any warnings to stderr.
pub fn load_user_keymap() -> Keymap {
    load_user_keymap_with_extensions(Vec::new(), &[])
}

pub fn load_user_keymap_with_extensions(ext_bindings: Vec<UserBinding>, extra_commands: &[&str]) -> Keymap {
    let base = Keymap::with_extensions(Vec::new(), ext_bindings);
    let Some(path) = user_keybindings_path() else { return base };
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let (km, warnings) = reload_with_commands(Some(&text), &base, extra_commands);
            for w in warnings {
                eprintln!("edoctsur: {}: {w}", path.display());
            }
            km
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => base,
        Err(e) => {
            eprintln!("edoctsur: can't read {}: {e}", path.display());
            base
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::when::ContextKeys;

    #[test]
    fn parses_vs_code_key_syntax() {
        let json = r#"[
            { "key": "ctrl+shift+p", "command": "workbench.action.showCommands" },
            { "key": "shift+alt+f", "command": "editor.action.formatDocument" },
            { "key": "ctrl+k ctrl+s", "command": "workbench.action.files.save" },
            { "key": "win+x", "command": "workbench.action.togglePanel" }
        ]"#;
        let (bindings, warnings) = parse(json);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(bindings.len(), 4);
        assert_eq!(bindings[0].keys, "ctrl-shift-p");
        assert_eq!(bindings[1].keys, "alt-shift-f");
        assert_eq!(bindings[2].keys, "ctrl-k ctrl-s");
        assert_eq!(bindings[3].keys, "win-x");
    }

    #[test]
    fn win_keys_dispatch() {
        // VS Code on Windows reads win, meta and cmd as the Windows key
        let (bindings, warnings) = parse(r#"[
            { "key": "shift+win+j", "command": "workbench.action.togglePanel" },
            { "key": "meta+k", "command": "workbench.action.showCommands" }
        ]"#);
        assert!(warnings.is_empty(), "{warnings:?}");
        let km = Keymap::new(bindings);
        let ctx = ContextKeys::new();
        let name = crate::app::keystroke_name(&gpui::Keystroke::parse("shift-win-j").unwrap());
        assert_eq!(km.command_for(&name, &ctx), Some("workbench.action.togglePanel"));
        assert_eq!(km.command_for("win-k", &ctx), Some("workbench.action.showCommands"));
    }

    #[test]
    fn parses_modifier_only_keys() {
        // VS Code saves modifiers alone ("ctrl+shift") from its define widget
        let (bindings, warnings) = parse(r#"[
            { "key": "ctrl+shift", "command": "workbench.action.togglePanel" },
            { "key": "alt", "command": "workbench.action.showCommands" },
            { "key": "ctrl+shift+alt", "command": "workbench.action.files.save" }
        ]"#);
        assert!(warnings.is_empty(), "{warnings:?}");
        let keys: Vec<_> = bindings.iter().map(|b| b.keys.as_str()).collect();
        assert_eq!(keys, ["ctrl-shift", "alt", "ctrl-shift-alt"]);
    }

    #[test]
    fn removal_drops_a_default() {
        let ctx = ContextKeys::new();

        // Removing with a specific key drops that default binding.
        let (bindings, warnings) = parse(r#"[
            { "key": "ctrl+b", "command": "-workbench.action.toggleSidebarVisibility" }
        ]"#);
        assert!(warnings.is_empty());
        let km = Keymap::new(bindings);
        assert_eq!(km.command_for("ctrl-b", &ctx), None);

        // Removing without "key" drops every default for that command (ctrl-w and ctrl-f4).
        let (bindings, warnings) = parse(r#"[
            { "command": "-workbench.action.closeActiveEditor" }
        ]"#);
        assert!(warnings.is_empty());
        let km = Keymap::new(bindings);
        assert_eq!(km.command_for("ctrl-w", &ctx), None);
        assert_eq!(km.command_for("ctrl-f4", &ctx), None);
    }

    #[test]
    fn user_binding_overrides_and_last_wins() {
        let ctx = ContextKeys::new();
        let (bindings, warnings) = parse(r#"[
            { "key": "ctrl+b", "command": "workbench.action.togglePanel" },
            { "key": "ctrl+b", "command": "workbench.action.quickOpen" }
        ]"#);
        assert!(warnings.is_empty());
        let km = Keymap::new(bindings);
        assert_eq!(km.command_for("ctrl-b", &ctx), Some("workbench.action.quickOpen"));
    }

    #[test]
    fn when_expressions() {
        let (bindings, warnings) = parse(r#"[
            { "key": "ctrl+b", "command": "workbench.action.togglePanel", "when": "editorTextFocus && !findWidgetVisible" },
            { "key": "ctrl+j", "command": "workbench.action.quickOpen", "when": "editorLangId == 'rust' || resourceExtname == '.toml'" },
            { "key": "ctrl+n", "command": "workbench.action.gotoLine", "when": "editorLangId =~ /rust/" },
            { "key": "ctrl+p", "command": "workbench.action.gotoLine", "when": "resourceExtname in exts" },
            { "key": "ctrl+g", "command": "workbench.action.gotoLine", "when": "count > 1" }
        ]"#);
        assert_eq!(bindings.len(), 2);
        assert_eq!(warnings.len(), 3);

        let km = Keymap::new(bindings);
        let mut ctx = ContextKeys::new();
        ctx.set_bool("editorTextFocus", true);
        ctx.set_bool("findWidgetVisible", false);
        assert_eq!(km.command_for("ctrl-b", &ctx), Some("workbench.action.togglePanel"));

        ctx.set_bool("findWidgetVisible", true);
        // User binding doesn't match, falls back to default ctrl-b.
        assert_eq!(km.command_for("ctrl-b", &ctx), Some("workbench.action.toggleSidebarVisibility"));

        ctx.set_str("editorLangId", "rust");
        assert_eq!(km.command_for("ctrl-j", &ctx), Some("workbench.action.quickOpen"));
    }

    #[test]
    fn broken_file_keeps_current_bindings() {
        let (initial, _) = parse(r#"[{ "key": "ctrl+b", "command": "workbench.action.togglePanel" }]"#);
        let current = Keymap::new(initial);
        let (next, warnings) = reload(Some("[ { broken"), &current);
        assert_eq!(warnings.len(), 1);
        assert_eq!(next.command_for("ctrl-b", &ContextKeys::new()), Some("workbench.action.togglePanel"));
    }

    #[test]
    fn unknown_command_is_skipped() {
        let (bindings, warnings) = parse(r#"[
            { "key": "ctrl+b", "command": "no.such.command" },
            { "key": "ctrl+j", "command": "workbench.action.togglePanel" }
        ]"#);
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].command, "workbench.action.togglePanel");
        assert_eq!(warnings.len(), 1);
    }

    #[gpui::test]
    fn user_binding_dispatches_via_workbench_capture_with_context_keys(cx: &mut gpui::TestAppContext) {
        use crate::app::Workbench;
        use crate::colors::ThemeGlobal;
        use edoctsur_theme::Theme;
        use gpui::Focusable;

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "fn main() {}\n").unwrap();
        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        let (bindings, warnings) = parse(r#"[
            { "key": "ctrl+b", "command": "workbench.action.togglePanel", "when": "editorTextFocus && resourceExtname == '.rs'" },
            { "key": "ctrl+j", "command": "-workbench.action.togglePanel" }
        ]"#);
        assert!(warnings.is_empty());
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(theme));
            cx.set_global(Keymap::new(bindings));
        });
        let win = cx.add_window(|window, cx| Workbench::new(None, window, cx));
        win.update(cx, |wb, window, cx| {
            wb.open_path(dir.path().join("main.rs"), false, window, cx);
            let view = wb.area.active_view().unwrap().clone();
            window.focus(&view.focus_handle(cx), cx);
        })
        .unwrap();

        let (sidebar_before, panel_before) = win.read_with(cx, |wb, _| (wb.layout.sidebar_visible, wb.layout.panel_visible)).unwrap();
        cx.simulate_keystrokes(win.into(), "ctrl-b");
        let (sidebar_after, panel_after) = win.read_with(cx, |wb, _| (wb.layout.sidebar_visible, wb.layout.panel_visible)).unwrap();
        assert_eq!(sidebar_after, sidebar_before, "ctrl-b user binding overrides default sidebar toggle");
        assert_ne!(panel_after, panel_before, "ctrl-b user binding toggled panel");

        cx.simulate_keystrokes(win.into(), "ctrl-j");
        let panel_after_removed = win.read_with(cx, |wb, _| wb.layout.panel_visible).unwrap();
        assert_eq!(panel_after_removed, panel_after, "ctrl-j default was removed");
    }
}
