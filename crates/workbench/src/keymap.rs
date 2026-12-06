//! Key bindings: (keystroke, VS Code command id). Windows defaults. Keystrokes are written the way
//! `keystroke_name` in app.rs formats them: modifiers in the order ctrl, alt, shift, then the key.
//! VS Code has no command id for Enter (it is typed text), so `enter` maps to our own "type.enter".
pub const KEYMAP: &[(&str, &str)] = &[
    ("ctrl-b", "workbench.action.toggleSidebarVisibility"),
    ("ctrl-j", "workbench.action.togglePanel"),
    ("ctrl-shift-e", "workbench.view.explorer"),
    ("ctrl-n", "workbench.action.files.newUntitledFile"),
    ("ctrl-o", "workbench.action.files.openFile"),
    ("ctrl-s", "workbench.action.files.save"),
    ("ctrl-shift-s", "workbench.action.files.saveAs"),
    ("ctrl-f4", "workbench.action.closeActiveEditor"),
    ("ctrl-w", "workbench.action.closeActiveEditor"),
    ("left", "cursorLeft"),
    ("shift-left", "cursorLeftSelect"),
    ("right", "cursorRight"),
    ("shift-right", "cursorRightSelect"),
    ("up", "cursorUp"),
    ("shift-up", "cursorUpSelect"),
    ("down", "cursorDown"),
    ("shift-down", "cursorDownSelect"),
    ("ctrl-left", "cursorWordStartLeft"),
    ("ctrl-shift-left", "cursorWordStartLeftSelect"),
    ("ctrl-right", "cursorWordEndRight"),
    ("ctrl-shift-right", "cursorWordEndRightSelect"),
    ("home", "cursorHome"),
    ("shift-home", "cursorHomeSelect"),
    ("end", "cursorEnd"),
    ("shift-end", "cursorEndSelect"),
    ("ctrl-home", "cursorTop"),
    ("ctrl-shift-home", "cursorTopSelect"),
    ("ctrl-end", "cursorBottom"),
    ("ctrl-shift-end", "cursorBottomSelect"),
    ("pageup", "cursorPageUp"),
    ("shift-pageup", "cursorPageUpSelect"),
    ("pagedown", "cursorPageDown"),
    ("shift-pagedown", "cursorPageDownSelect"),
    ("ctrl-a", "editor.action.selectAll"),
    ("backspace", "deleteLeft"),
    ("delete", "deleteRight"),
    ("ctrl-backspace", "deleteWordLeft"),
    ("ctrl-delete", "deleteWordRight"),
    ("enter", "type.enter"),
    ("tab", "tab"),
    ("shift-tab", "outdent"),
    ("ctrl-alt-up", "editor.action.insertCursorAbove"),
    ("ctrl-alt-down", "editor.action.insertCursorBelow"),
    ("ctrl-d", "editor.action.addSelectionToNextFindMatch"),
    ("escape", "removeSecondaryCursors"),
    ("ctrl-z", "undo"),
    ("ctrl-y", "redo"),
    ("ctrl-shift-z", "redo"),
    ("ctrl-c", "editor.action.clipboardCopyAction"),
    ("ctrl-x", "editor.action.clipboardCutAction"),
    ("ctrl-v", "editor.action.clipboardPasteAction"),
];

pub fn command_for(keystroke: &str) -> Option<&'static str> {
    KEYMAP.iter().find(|(k, _)| *k == keystroke).map(|(_, c)| *c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn keymap_has_no_duplicate_keystrokes() {
        let mut seen = HashSet::new();
        for (k, _) in KEYMAP {
            assert!(seen.insert(*k), "{k}");
        }
    }

    #[test]
    fn looks_up_by_keystroke() {
        assert_eq!(command_for("ctrl-b"), Some("workbench.action.toggleSidebarVisibility"));
        assert_eq!(command_for("ctrl-f13"), None);
    }
}
