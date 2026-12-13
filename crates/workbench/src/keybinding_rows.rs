//! Effective keybinding rows for the Keyboard Shortcuts editor, command palette, and menus.

use crate::commands::{COMMANDS, palette_label};
use crate::keymap::{Keymap, default_bindings};
use edoctsur_extensions::CommandContribution;
use icu_collator::options::CollatorOptions;
use icu_collator::{CollatorBorrowed, CollatorPreferences};
use std::cmp::Ordering;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    System,
    Extension,
    User,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::System => "System",
            Source::Extension => "Extension",
            Source::User => "User",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeybindingRow {
    pub command: String,
    pub label: Option<String>,
    pub keys: Option<String>,
    pub when: Option<String>,
    pub source: Source,
    /// `(id, display name)` of the extension behind an extension row.
    pub extension: Option<(String, String)>,
}

impl KeybindingRow {
    /// What the Source column shows: an extension row names its extension.
    pub fn source_text(&self) -> &str {
        self.extension.as_ref().map_or_else(|| self.source.label(), |(_, name)| name)
    }
}

fn command_label(id: &str) -> Option<String> {
    COMMANDS.iter().find(|c| c.id == id).map(palette_label)
}

fn is_default_removed(keymap: &Keymap, keys: &str, command: &str) -> bool {
    keymap.user_bindings().iter().any(|b| {
        b.remove && b.command == command && (b.keys.is_empty() || b.keys == keys) && b.when.is_none()
    })
}

pub(crate) fn locale_compare(a: &str, b: &str) -> Ordering {
    thread_local! {
        static COLLATOR: CollatorBorrowed<'static> =
            icu_collator::Collator::try_new(CollatorPreferences::default(), CollatorOptions::default())
                .expect("root collation data is compiled in");
    }
    COLLATOR.with(|c| c.compare(a, b))
}

/// Effective keybinding rows ordered by precedence (highest first):
/// user entries in reverse file order, surviving defaults in reverse `default_bindings` order,
/// then unbound `COMMANDS` entries.
pub fn rows_by_precedence(keymap: &Keymap) -> Vec<KeybindingRow> {
    let mut rows = Vec::new();
    let mut bound_commands = HashSet::new();

    for b in keymap.user_bindings().iter().rev() {
        if b.remove {
            continue;
        }
        let keys = (!b.keys.is_empty()).then(|| b.keys.clone());
        if keys.is_some() {
            bound_commands.insert(b.command.clone());
        }
        rows.push(KeybindingRow {
            label: command_label(&b.command),
            command: b.command.clone(),
            keys,
            when: b.when_text.clone(),
            source: Source::User,
            extension: None,
        });
    }

    for b in keymap.ext_bindings().iter().rev() {
        if b.remove || is_default_removed(keymap, &b.keys, &b.command) {
            continue;
        }
        bound_commands.insert(b.command.clone());
        rows.push(KeybindingRow {
            label: command_label(&b.command),
            command: b.command.clone(),
            keys: Some(b.keys.clone()),
            when: b.when_text.clone(),
            source: Source::Extension,
            extension: b.ext_id.as_ref().map(|id| (id.clone(), id.clone())),
        });
    }

    for (keys, command, when) in default_bindings().rev() {
        if is_default_removed(keymap, keys, command) {
            continue;
        }
        bound_commands.insert(command.to_string());
        rows.push(KeybindingRow {
            command: command.to_string(),
            label: command_label(command),
            keys: Some(keys.to_string()),
            when: when.map(str::to_string),
            source: Source::System,
            extension: None,
        });
    }

    for cmd in COMMANDS {
        if !bound_commands.contains(cmd.id) {
            // Code-OSS: an unbound command that has a default keybinding (now removed) counts as User
            let has_default = default_bindings().any(|(_, c, _)| c == cmd.id);
            rows.push(KeybindingRow {
                command: cmd.id.to_string(),
                label: Some(palette_label(cmd)),
                keys: None,
                when: None,
                source: if has_default { Source::User } else { Source::System },
                extension: None,
            });
        }
    }

    rows
}

/// Effective keybinding rows sorted like Code-OSS `compareKeybindingData`.
pub fn rows_sorted(keymap: &Keymap) -> Vec<KeybindingRow> {
    let mut rows = rows_by_precedence(keymap);
    sort_rows(&mut rows);
    rows
}

/// Adds what the keymap alone doesn't know of the extensions: command labels, their unbound
/// commands and display names.
pub fn add_contributed(rows: &mut Vec<KeybindingRow>, commands: &[CommandContribution], name_of: impl Fn(&str) -> Option<String>) {
    let mut listed: HashSet<String> = rows.iter().map(|r| r.command.clone()).collect();
    for c in commands {
        if listed.insert(c.command.clone()) {
            rows.push(KeybindingRow {
                command: c.command.clone(),
                label: None,
                keys: None,
                when: None,
                source: Source::Extension,
                extension: Some((c.ext_id.clone(), c.ext_id.clone())),
            });
        }
    }
    for row in rows {
        if row.label.is_none() {
            row.label = commands.iter().find(|c| c.command == row.command).map(|c| match &c.category {
                Some(category) => format!("{category}: {}", c.title),
                None => c.title.clone(),
            });
        }
        if let Some((id, name)) = &mut row.extension
            && let Some(found) = name_of(id)
        {
            *name = found;
        }
    }
}

/// Code-OSS `compareKeybindingData`.
pub fn sort_rows(rows: &mut [KeybindingRow]) {
    rows.sort_by(|a, b| {
        b.keys
            .is_some()
            .cmp(&a.keys.is_some())
            .then_with(|| b.label.is_some().cmp(&a.label.is_some()))
            .then_with(|| match (&a.label, &b.label) {
                (Some(la), Some(lb)) => locale_compare(la, lb),
                _ => Ordering::Equal,
            })
            .then_with(|| a.command.cmp(&b.command))
            .then_with(|| {
                let rank = |s: Source| match s {
                    Source::User => 0u8,
                    Source::System | Source::Extension => 1u8,
                };
                rank(a.source).cmp(&rank(b.source))
            })
    });
}

/// Highest-precedence bound keystroke for `command`, if any.
pub fn effective_keys(keymap: &Keymap, command: &str) -> Option<String> {
    if let Some(b) = keymap.user_bindings().iter().rev().find(|b| !b.remove && b.command == command) {
        return (!b.keys.is_empty()).then(|| b.keys.clone());
    }
    if let Some(b) = keymap
        .ext_bindings()
        .iter()
        .rev()
        .find(|b| !b.remove && b.command == command && !is_default_removed(keymap, &b.keys, command))
    {
        return (!b.keys.is_empty()).then(|| b.keys.clone());
    }
    // The first default is the primary key VS Code shows (Ctrl+Shift+P before F1, Ctrl+F4 before Ctrl+W).
    default_bindings()
        .find(|(k, c, _)| *c == command && !is_default_removed(keymap, k, c))
        .map(|(k, _, _)| k.to_string())
}

/// Formats edoctsur's keystroke form (`"ctrl-shift-p"`, `"ctrl-k ctrl-s"`) into VS Code's
/// `keybindings.json` form (`"ctrl+shift+p"`, `"ctrl+k ctrl+s"`).
pub fn user_settings_label(keys: &str) -> String {
    let part = |mut p: &str| {
        let mut tokens = Vec::new();
        loop {
            let found = ["ctrl", "alt", "shift", "win"].into_iter().find_map(|m| {
                p.strip_prefix(m).and_then(|r| r.strip_prefix('-')).filter(|r| !r.is_empty()).map(|r| (m, r))
            });
            let Some((m, rest)) = found else { break };
            tokens.push(m);
            p = rest;
        }
        tokens.sort_by_key(|m| crate::keymap::modifier_rank(m));
        tokens.push(p);
        tokens.join("+")
    };
    keys.split(' ').map(part).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keybindings::parse;

    #[test]
    fn user_settings_label_spells_win() {
        assert_eq!(user_settings_label("win-j"), "win+j");
        assert_eq!(user_settings_label("ctrl-shift-win-j ctrl-k"), "ctrl+shift+win+j ctrl+k");
    }

    #[test]
    fn labels_use_code_oss_modifier_order() {
        assert_eq!(user_settings_label("ctrl-alt-shift-x"), "ctrl+shift+alt+x");
        assert_eq!(user_settings_label("alt-shift-f"), "shift+alt+f");
        assert_eq!(crate::keymap::key_label("alt-shift-f"), "Shift+Alt+F");
        assert_eq!(user_settings_label("ctrl-shift"), "ctrl+shift");
    }

    #[test]
    fn rows_include_unbound_commands() {
        let km = Keymap::default();
        let rows = rows_by_precedence(&km);
        let row_cmds: HashSet<&str> = rows.iter().map(|r| r.command.as_str()).collect();
        for cmd in COMMANDS {
            assert!(row_cmds.contains(cmd.id), "missing command {}", cmd.id);
        }
        let quit = rows.iter().find(|r| r.command == "workbench.action.quit").expect("quit row");
        assert_eq!(quit.keys, None);
        assert_eq!(quit.label.as_deref(), Some("Quit"));
        assert_eq!(quit.source, Source::System);

        let open_kb_json = rows
            .iter()
            .find(|r| r.command == "workbench.action.openGlobalKeybindingsFile")
            .expect("openGlobalKeybindingsFile row");
        assert_eq!(open_kb_json.keys, None);
        assert_eq!(open_kb_json.label.as_deref(), Some("Preferences: Open Keyboard Shortcuts (JSON)"));
    }

    #[test]
    fn user_binding_first_and_removal_hides_default() {
        let (bindings, warnings) = parse(
            r#"[
                { "key": "ctrl+b", "command": "workbench.action.togglePanel", "when": "editorTextFocus" },
                { "key": "ctrl+j", "command": "-workbench.action.togglePanel" }
            ]"#,
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        let km = Keymap::new(bindings);

        assert_eq!(effective_keys(&km, "workbench.action.togglePanel").as_deref(), Some("ctrl-b"));

        let rows = rows_by_precedence(&km);
        let panel_rows: Vec<&KeybindingRow> = rows.iter().filter(|r| r.command == "workbench.action.togglePanel").collect();
        assert_eq!(panel_rows.len(), 1, "default ctrl-j row must be gone, got {panel_rows:?}");
        assert_eq!(panel_rows[0].keys.as_deref(), Some("ctrl-b"));
        assert_eq!(panel_rows[0].when.as_deref(), Some("editorTextFocus"));
        assert_eq!(panel_rows[0].source, Source::User);
        assert_eq!(panel_rows[0].source.label(), "User");
        assert_eq!(Source::System.label(), "System");
        assert_eq!(rows[0].command, "workbench.action.togglePanel", "user binding has highest precedence");
    }

    #[test]
    fn unbound_after_removing_default_is_user() {
        let (bindings, _) = parse(r#"[{ "key": "ctrl+j", "command": "-workbench.action.togglePanel" }]"#);
        let rows = rows_by_precedence(&Keymap::new(bindings));
        let panel = rows.iter().find(|r| r.command == "workbench.action.togglePanel").expect("panel row");
        assert_eq!((panel.keys.as_deref(), panel.source), (None, Source::User));
    }

    #[test]
    fn sorted_like_code_oss() {
        let (bindings, warnings) = parse(
            r#"[
                { "key": "ctrl+alt+p", "command": "workbench.action.togglePanel" }
            ]"#,
        );
        assert!(warnings.is_empty());
        let km = Keymap::new(bindings);
        let rows = rows_sorted(&km);

        // 1. Bound rows come strictly before unbound rows.
        let first_unbound = rows.iter().position(|r| r.keys.is_none()).expect("has unbound rows");
        assert!(rows[..first_unbound].iter().all(|r| r.keys.is_some()));
        assert!(rows[first_unbound..].iter().all(|r| r.keys.is_none()));

        // 2. Within bound rows, rows with a label come strictly before rows without a label.
        let bound = &rows[..first_unbound];
        let first_unlabelled = bound.iter().position(|r| r.label.is_none()).expect("has unlabelled bound rows");
        assert!(bound[..first_unlabelled].iter().all(|r| r.label.is_some()));
        assert!(bound[first_unlabelled..].iter().all(|r| r.label.is_none()));

        // 3. Within labelled bound rows, labels are in root localeCompare order.
        let labelled = &bound[..first_unlabelled];
        for pair in labelled.windows(2) {
            let ord = locale_compare(pair[0].label.as_deref().unwrap(), pair[1].label.as_deref().unwrap());
            assert!(ord != Ordering::Greater, "out of order: {:?} vs {:?}", pair[0].label, pair[1].label);
        }

        // 4. For the same command, User comes before System.
        let panel_rows: Vec<&KeybindingRow> = rows.iter().filter(|r| r.command == "workbench.action.togglePanel").collect();
        assert_eq!(panel_rows.len(), 2);
        assert_eq!(panel_rows[0].source, Source::User);
        assert_eq!(panel_rows[1].source, Source::System);

        // 5. Within unlabelled bound rows, command ids are sorted ascending.
        let unlabelled = &bound[first_unlabelled..];
        for pair in unlabelled.windows(2) {
            assert!(pair[0].command <= pair[1].command, "unlabelled out of order: {} vs {}", pair[0].command, pair[1].command);
        }
    }

    #[test]
    fn user_settings_label_formats_keys_and_chords() {
        assert_eq!(user_settings_label("ctrl-shift-p"), "ctrl+shift+p");
        assert_eq!(user_settings_label("ctrl-k ctrl-s"), "ctrl+k ctrl+s");
        assert_eq!(user_settings_label("ctrl--"), "ctrl+-");
        assert_eq!(user_settings_label("-"), "-");
        assert_eq!(user_settings_label("ctrl-+"), "ctrl++");
        assert_eq!(user_settings_label("f1"), "f1");
    }

    #[gpui::test]
    fn palette_chip_uses_user_key(cx: &mut gpui::TestAppContext) {
        use crate::app::Workbench;
        use crate::colors::ThemeGlobal;
        use crate::title_bar::shortcut_text;
        use edoctsur_theme::Theme;

        let theme = Theme::load(&crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"), "vs-dark").unwrap();
        let (bindings, warnings) = parse(
            r#"[
                { "key": "ctrl+b", "command": "workbench.action.togglePanel" },
                { "key": "ctrl+j", "command": "-workbench.action.togglePanel" }
            ]"#,
        );
        assert!(warnings.is_empty());
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(theme));
            cx.set_global(Keymap::new(bindings));
        });
        let win = cx.add_window(|window, cx| Workbench::new(None, window, cx));
        win.update(cx, |wb, window, cx| wb.open_quick(">", window, cx)).unwrap();

        let chip = win
            .read_with(cx, |wb, _| {
                wb.quick_items()
                    .iter()
                    .find(|item| item.label == "View: Toggle Panel Visibility")
                    .and_then(|item| item.keybinding.clone())
            })
            .unwrap();
        assert_eq!(chip.as_deref(), Some("Ctrl+B"));

        let menu_shortcut = cx.update(|cx| shortcut_text("workbench.action.togglePanel", cx));
        assert_eq!(menu_shortcut, "Ctrl+B");
    }
}
