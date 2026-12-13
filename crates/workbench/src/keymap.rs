//! Key bindings: (keystroke, VS Code command id). Windows defaults. Keystrokes are written the way
//! `keystroke_name` in app.rs formats them: modifiers in the order ctrl, alt, shift, then the key.
//! A chord is two keystrokes separated by a space, as in "ctrl-k ctrl-o".
//! VS Code has no command id for Enter (it is typed text), so `enter` maps to our own "type.enter".
use crate::keybindings::UserBinding;
use crate::when::{ContextKeys, Expr};
use edoctsur_editor::Command;

#[derive(Clone, Debug, Default)]
pub struct Keymap {
    user: Vec<UserBinding>,
    ext: Vec<UserBinding>,
}

impl gpui::Global for Keymap {}

impl Keymap {
    pub fn new(user: Vec<UserBinding>) -> Self {
        Self { user, ext: Vec::new() }
    }

    pub fn with_extensions(user: Vec<UserBinding>, ext: Vec<UserBinding>) -> Self {
        Self { user, ext }
    }

    pub fn user_bindings(&self) -> &[UserBinding] {
        &self.user
    }

    pub fn ext_bindings(&self) -> &[UserBinding] {
        &self.ext
    }

    /// Returns the last matching user binding (excluding removals) for `keystroke` under `ctx`.
    pub fn user_command_for(&self, keystroke: &str, ctx: &ContextKeys) -> Option<&str> {
        self.user
            .iter()
            .rev()
            .find(|b| !b.remove && b.keys == keystroke && b.when.as_ref().is_none_or(|e| e.eval(ctx)))
            .map(|b| b.command.as_str())
    }

    /// Returns the last matching extension binding (not suppressed by user `-command`) for `keystroke` under `ctx`.
    pub fn ext_command_for(&self, keystroke: &str, ctx: &ContextKeys) -> Option<&str> {
        self.ext
            .iter()
            .rev()
            .find(|b| {
                !b.remove
                    && b.keys == keystroke
                    && b.when.as_ref().is_none_or(|e| e.eval(ctx))
                    && !self.is_removed(keystroke, &b.command, ctx)
            })
            .map(|b| b.command.as_str())
    }

    fn is_removed(&self, keystroke: &str, command: &str, ctx: &ContextKeys) -> bool {
        self.user.iter().any(|b| {
            b.remove
                && b.command == command
                && (b.keys.is_empty() || b.keys == keystroke)
                && b.when.as_ref().is_none_or(|e| e.eval(ctx))
        })
    }

    /// True when `keystroke` has default bindings under `ctx` and user `-command` entries suppress all of them.
    pub fn is_default_removed(&self, keystroke: &str, ctx: &ContextKeys) -> bool {
        let mut defaults = defaults_for(keystroke, ctx).peekable();
        defaults.peek().is_some() && defaults.all(|cmd| self.is_removed(keystroke, cmd, ctx))
    }

    pub fn command_for(&self, keystroke: &str, ctx: &ContextKeys) -> Option<&str> {
        if let Some(cmd) = self.user_command_for(keystroke, ctx) {
            return Some(cmd);
        }
        if let Some(cmd) = self.ext_command_for(keystroke, ctx) {
            return Some(cmd);
        }
        defaults_for(keystroke, ctx).find(|cmd| !self.is_removed(keystroke, cmd, ctx))
    }

    pub fn is_chord_prefix(&self, keystroke: &str) -> bool {
        let is_prefix = |keys: &str| keys.strip_prefix(keystroke).is_some_and(|rest| rest.starts_with(' '));
        if self.user.iter().any(|b| !b.remove && is_prefix(&b.keys)) {
            return true;
        }
        if self.ext.iter().any(|b| {
            !b.remove
                && is_prefix(&b.keys)
                && !self.user.iter().any(|u| {
                    u.remove && u.command == b.command && (u.keys.is_empty() || u.keys == b.keys) && u.when.is_none()
                })
        }) {
            return true;
        }
        KEYMAP.iter().any(|(k, cmd)| {
            is_prefix(k)
                && !self.user.iter().any(|b| {
                    b.remove && b.command == *cmd && (b.keys.is_empty() || b.keys == *k) && b.when.is_none()
                })
        })
    }
}

pub const KEYMAP: &[(&str, &str)] = &[
    ("ctrl-b", "workbench.action.toggleSidebarVisibility"),
    ("ctrl-j", "workbench.action.togglePanel"),
    ("ctrl-shift-m", "workbench.actions.view.problems"),
    ("ctrl-shift-u", "workbench.action.output.toggleOutput"),
    ("ctrl-shift-e", "workbench.view.explorer"),
    ("ctrl-shift-x", "workbench.view.extensions"),
    ("ctrl-shift-f", "workbench.action.findInFiles"),
    ("ctrl-shift-h", "workbench.action.replaceInFiles"),
    ("ctrl-n", "workbench.action.files.newUntitledFile"),
    ("ctrl-o", "workbench.action.files.openFile"),
    ("ctrl-k ctrl-o", "workbench.action.files.openFolder"),
    ("ctrl-s", "workbench.action.files.save"),
    ("ctrl-shift-s", "workbench.action.files.saveAs"),
    ("ctrl-f4", "workbench.action.closeActiveEditor"),
    ("ctrl-w", "workbench.action.closeActiveEditor"),
    ("ctrl-shift-p", "workbench.action.showCommands"),
    ("f1", "workbench.action.showCommands"),
    ("ctrl-p", "workbench.action.quickOpen"),
    ("ctrl-g", "workbench.action.gotoLine"),
    ("ctrl-,", "workbench.action.openSettings"),
    ("ctrl-`", "workbench.action.terminal.toggleTerminal"),
    ("ctrl-shift-`", "workbench.action.terminal.new"),
    // Code-OSS `src/vs/workbench/contrib/tasks/browser/task.contribution.ts:389-396`.
    ("ctrl-shift-b", "workbench.action.tasks.build"),
    // Code-OSS `terminalActions.ts:356-364`: Ctrl+Shift+Alt+`.
    ("ctrl-alt-shift-`", "workbench.action.terminal.newInNewWindow"),
    ("ctrl-k ctrl-s", "workbench.action.openGlobalKeybindings"),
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
    ("ctrl-space", "editor.action.triggerSuggest"),
    ("ctrl-shift-space", "editor.action.triggerParameterHints"),
    ("alt-shift-f", "editor.action.formatDocument"),
    ("ctrl-.", "editor.action.quickFix"),
    ("f2", "editor.action.rename"),
    ("alt-f8", "editor.action.marker.next"),
    ("alt-shift-f8", "editor.action.marker.prev"),
    ("f8", "editor.action.marker.nextInFiles"),
    ("shift-f8", "editor.action.marker.prevInFiles"),
    ("f12", "editor.action.revealDefinition"),
    ("ctrl-f12", "editor.action.goToImplementation"),
    ("shift-f12", "editor.action.goToReferences"),
    ("alt-shift-f12", "references-view.findReferences"),
    ("ctrl-f", "actions.find"),
    ("ctrl-h", "editor.action.startFindReplaceAction"),
    ("f3", "editor.action.nextMatchFindAction"),
    ("shift-f3", "editor.action.previousMatchFindAction"),
    ("alt-c", "toggleFindCaseSensitive"),
    ("alt-w", "toggleFindWholeWord"),
    ("alt-r", "toggleFindRegex"),
    ("alt-l", "toggleFindInSelection"),
    ("ctrl-shift-1", "editor.action.replaceOne"),
    ("ctrl-alt-enter", "editor.action.replaceAll"),
    ("alt-enter", "editor.action.selectAllMatches"),
];

/// Defaults with a `when` clause, as (keystroke, command id, when). A matching one beats `KEYMAP`.
pub const WHEN_KEYMAP: &[(&str, &str, &str)] = &[
    ("ctrl-c", "workbench.action.terminal.copyAndClearSelection", "terminalTextSelected && terminalFocus"),
    ("ctrl-shift-c", "workbench.action.terminal.copySelection", "terminalTextSelected && terminalFocus"),
    ("ctrl-v", "workbench.action.terminal.paste", "terminalFocus"),
    ("ctrl-shift-v", "workbench.action.terminal.paste", "terminalFocus"),
    ("ctrl-pagedown", "workbench.action.terminal.focusNext", "terminalFocus"),
    ("ctrl-pageup", "workbench.action.terminal.focusPrevious", "terminalFocus"),
    // Code-OSS `terminalActions.ts:409-436,1058-1064`.
    ("ctrl-shift-5", "workbench.action.terminal.split", "terminalFocus"),
    ("alt-right", "workbench.action.terminal.focusNextPane", "terminalFocus && terminalSplitPaneActive"),
    ("alt-down", "workbench.action.terminal.focusNextPane", "terminalFocus && terminalSplitPaneActive"),
    ("alt-left", "workbench.action.terminal.focusPreviousPane", "terminalFocus && terminalSplitPaneActive"),
    ("alt-up", "workbench.action.terminal.focusPreviousPane", "terminalFocus && terminalSplitPaneActive"),
    ("ctrl-alt-pageup", "workbench.action.terminal.scrollUp", "terminalFocus && !terminalAltBufferActive"),
    ("ctrl-alt-pagedown", "workbench.action.terminal.scrollDown", "terminalFocus && !terminalAltBufferActive"),
    ("shift-pageup", "workbench.action.terminal.scrollUpPage", "terminalFocus && !terminalAltBufferActive"),
    ("shift-pagedown", "workbench.action.terminal.scrollDownPage", "terminalFocus && !terminalAltBufferActive"),
    ("ctrl-home", "workbench.action.terminal.scrollToTop", "terminalFocus && !terminalAltBufferActive"),
    ("ctrl-end", "workbench.action.terminal.scrollToBottom", "terminalFocus && !terminalAltBufferActive"),
    // Code-OSS `terminalActions.ts:871-905`, `terminal.history.contribution.ts:116-174`.
    ("ctrl-up", "workbench.action.terminal.scrollToPreviousCommand", "terminalFocus"),
    ("ctrl-down", "workbench.action.terminal.scrollToNextCommand", "terminalFocus"),
    ("ctrl-g", "workbench.action.terminal.goToRecentDirectory", "terminalFocus"),
    ("ctrl-alt-r", "workbench.action.terminal.runRecentCommand", "terminalFocus"),
    // Code-OSS `terminal.find.contribution.ts:104-238`.
    ("ctrl-f", "workbench.action.terminal.focusFind", "terminalFindFocused || terminalFocusInAny"),
    ("escape", "workbench.action.terminal.hideFind", "terminalFocusInAny && terminalFindVisible"),
    ("shift-escape", "workbench.action.terminal.hideFind", "terminalFocusInAny && terminalFindVisible"),
    ("alt-r", "workbench.action.terminal.toggleFindRegex", "terminalFindVisible"),
    ("alt-w", "workbench.action.terminal.toggleFindWholeWord", "terminalFindVisible"),
    ("alt-c", "workbench.action.terminal.toggleFindCaseSensitive", "terminalFindVisible"),
    ("f3", "workbench.action.terminal.findNext", "terminalFocusInAny || terminalFindFocused"),
    ("shift-enter", "workbench.action.terminal.findNext", "terminalFindInputFocused"),
    ("shift-f3", "workbench.action.terminal.findPrevious", "terminalFocusInAny || terminalFindFocused"),
    ("enter", "workbench.action.terminal.findPrevious", "terminalFindInputFocused"),
    // Code-OSS `terminal.suggest.contribution.ts:440-616` (ordered lowest precedence first).
    (
        "ctrl-space",
        "workbench.action.terminal.triggerSuggest",
        "terminalFocus && !terminalSuggestWidgetVisible && config.terminal.integrated.suggest.enabled == true",
    ),
    (
        "ctrl-space",
        "workbench.action.terminal.suggestToggleDetails",
        "terminalFocus && terminalIsOpen && terminalSuggestWidgetVisible && simpleSuggestWidgetHasFocusedSuggestion",
    ),
    (
        "ctrl-i",
        "workbench.action.terminal.suggestToggleDetails",
        "terminalFocus && terminalIsOpen && terminalSuggestWidgetVisible && simpleSuggestWidgetHasFocusedSuggestion",
    ),
    (
        "ctrl-alt-space",
        "workbench.action.terminal.suggestToggleDetailsFocus",
        "terminalFocus && terminalIsOpen && terminalSuggestWidgetVisible",
    ),
    (
        "tab",
        "workbench.action.terminal.acceptSelectedSuggestion",
        "terminalFocus && terminalIsOpen && terminalSuggestWidgetVisible && simpleSuggestWidgetHasFocusedSuggestion",
    ),
    (
        "enter",
        "workbench.action.terminal.acceptSelectedSuggestion",
        "terminalFocus && terminalIsOpen && terminalSuggestWidgetVisible && simpleSuggestWidgetHasFocusedSuggestion && (simpleSuggestWidgetExplicitlyInvoked || config.terminal.integrated.suggest.selectionMode != 'partial' || !simpleSuggestWidgetFirstSuggestionFocused || simpleSuggestWidgetHasNavigated)",
    ),
    (
        "enter",
        "workbench.action.terminal.acceptSelectedSuggestionEnter",
        "terminalFocus && terminalIsOpen && terminalSuggestWidgetVisible && simpleSuggestWidgetHasFocusedSuggestion && config.terminal.integrated.suggest.runOnEnter != 'never' && (simpleSuggestWidgetExplicitlyInvoked || config.terminal.integrated.suggest.selectionMode != 'partial' || !simpleSuggestWidgetFirstSuggestionFocused || simpleSuggestWidgetHasNavigated)",
    ),
    (
        "down",
        "workbench.action.terminal.selectNextSuggestion",
        "terminalFocus && terminalIsOpen && terminalSuggestWidgetVisible",
    ),
    (
        "up",
        "workbench.action.terminal.selectPrevSuggestion",
        "terminalFocus && terminalIsOpen && terminalSuggestWidgetVisible && (simpleSuggestWidgetHasNavigated || config.terminal.integrated.suggest.upArrowNavigatesHistory == false)",
    ),
    (
        "up",
        "workbench.action.terminal.hideSuggestWidgetAndNavigateHistory",
        "terminalFocus && terminalIsOpen && terminalSuggestWidgetVisible && !simpleSuggestWidgetHasNavigated && config.terminal.integrated.suggest.upArrowNavigatesHistory == true",
    ),
    (
        "pageup",
        "workbench.action.terminal.selectPrevPageSuggestion",
        "terminalFocus && terminalIsOpen && terminalSuggestWidgetVisible",
    ),
    (
        "pagedown",
        "workbench.action.terminal.selectNextPageSuggestion",
        "terminalFocus && terminalIsOpen && terminalSuggestWidgetVisible",
    ),
    (
        "escape",
        "workbench.action.terminal.hideSuggestWidget",
        "terminalFocus && terminalIsOpen && terminalSuggestWidgetVisible",
    ),
    // Code-OSS `terminalVoice.ts:413,431`, `terminal.ts:558`, `editorDictation.ts:68-74`.
    ("escape", "workbench.action.terminal.stopVoice", "terminalFocus && terminalDictationInProgress"),
    ("ctrl-alt-v", "workbench.action.editorDictation.start", "editorTextFocus && !editorReadonly"),
    ("alt-`", "workbench.action.editorDictation.start", "editorTextFocus && !editorReadonly"),
    ("escape", "workbench.action.editorDictation.stop", "editorTextFocus && editorDictation.inProgress"),
    ("escape", "notifications.hideToasts", "notificationToastsVisible"),
    ("escape", "notifications.hideList", "notificationCenterVisible"),
    // Code-OSS `wordHighlighter.ts`.
    ("f7", "editor.action.wordHighlight.next", "editorTextFocus && hasWordHighlights"),
    ("shift-f7", "editor.action.wordHighlight.prev", "editorTextFocus && hasWordHighlights"),
    // Code-OSS `formatActions.ts`.
    ("ctrl-k ctrl-f", "editor.action.formatSelection", "editorTextFocus && !editorReadonly"),
];

/// Every default binding as (keystroke, command id, when), lowest precedence first.
pub fn default_bindings() -> impl DoubleEndedIterator<Item = (&'static str, &'static str, Option<&'static str>)> {
    let plain = KEYMAP.iter().map(|&(k, c)| (k, c, None));
    plain.chain(WHEN_KEYMAP.iter().map(|&(k, c, w)| (k, c, Some(w))))
}

/// Default commands for `keystroke` that apply under `ctx`, highest precedence first.
fn defaults_for<'a>(keystroke: &'a str, ctx: &'a ContextKeys) -> impl Iterator<Item = &'static str> + 'a {
    default_bindings()
        .rev()
        .filter(move |(k, _, when)| *k == keystroke && when.is_none_or(|w| Expr::parse(w).is_ok_and(|e| e.eval(ctx))))
        .map(|(_, c, _)| c)
}

/// The editor command behind a command id; `page` is the number of lines a page key moves. Paste is not here: it needs the clipboard.
pub fn editor_command(id: &str, page: u32) -> Option<Command> {
    let (base, select) = id.strip_suffix("Select").map_or((id, false), |b| (b, true));
    let cmd = match base {
        "cursorLeft" => Command::CursorLeft { select },
        "cursorRight" => Command::CursorRight { select },
        "cursorUp" => Command::CursorUp { select },
        "cursorDown" => Command::CursorDown { select },
        "cursorWordStartLeft" => Command::CursorWordStartLeft { select },
        "cursorWordEndRight" => Command::CursorWordEndRight { select },
        "cursorHome" => Command::CursorHome { select },
        "cursorEnd" => Command::CursorEnd { select },
        "cursorTop" => Command::CursorTop { select },
        "cursorBottom" => Command::CursorBottom { select },
        "cursorPageUp" => Command::CursorPageUp { select, page },
        "cursorPageDown" => Command::CursorPageDown { select, page },
        _ if select => return None,
        "editor.action.selectAll" => Command::SelectAll,
        "deleteLeft" => Command::DeleteLeft,
        "deleteRight" => Command::DeleteRight,
        "deleteWordLeft" => Command::DeleteWordLeft,
        "deleteWordRight" => Command::DeleteWordRight,
        "type.enter" => Command::Enter,
        "tab" => Command::Tab,
        "outdent" => Command::Outdent,
        "editor.action.insertCursorAbove" => Command::InsertCursorAbove,
        "editor.action.insertCursorBelow" => Command::InsertCursorBelow,
        "editor.action.addSelectionToNextFindMatch" => Command::AddSelectionToNextFindMatch,
        "removeSecondaryCursors" => Command::RemoveSecondaryCursors,
        "undo" => Command::Undo,
        "redo" => Command::Redo,
        "editor.action.clipboardCopyAction" => Command::Copy,
        "editor.action.clipboardCutAction" => Command::Cut,
        _ => return None,
    };
    Some(cmd)
}

/// The context-free default, for text inputs: bindings with a `when` clause never apply there.
pub fn default_command_for(keystroke: &str) -> Option<&'static str> {
    KEYMAP.iter().find(|(k, _)| *k == keystroke).map(|(_, c)| *c)
}

pub fn command_for<'a>(cx: &'a gpui::App, keystroke: &str, ctx: &ContextKeys) -> Option<&'a str> {
    match cx.try_global::<Keymap>() {
        Some(km) => km.command_for(keystroke, ctx),
        None => defaults_for(keystroke, ctx).next(),
    }
}

/// Whether `keystroke` starts a chord, so the next keystroke completes it instead of running on its own.
pub fn is_chord_prefix(cx: &gpui::App, keystroke: &str) -> bool {
    match cx.try_global::<Keymap>() {
        Some(km) => km.is_chord_prefix(keystroke),
        None => KEYMAP.iter().any(|(k, _)| k.strip_prefix(keystroke).is_some_and(|rest| rest.starts_with(' '))),
    }
}

/// "ctrl-shift-e" -> "Ctrl+Shift+E", "ctrl-k ctrl-o" -> "Ctrl+K Ctrl+O": how VS Code shows keys on Windows.
/// Code-OSS's label order: ctrl, shift, alt, win, then the key.
pub(crate) fn modifier_rank(m: &str) -> u8 {
    match m {
        "ctrl" => 0,
        "shift" => 1,
        "alt" => 2,
        "win" => 3,
        _ => 4,
    }
}

/// Returns the formatted display label for the first active keybinding of `command_id`, if any.
pub fn resolved_keybinding_label(cx: &gpui::App, command_id: &str) -> Option<String> {
    if let Some(km) = cx.try_global::<Keymap>() {
        if let Some(b) = km.user.iter().rev().find(|b| !b.remove && b.command == command_id) {
            return Some(key_label(&b.keys));
        }
        if let Some(b) = km.ext.iter().rev().find(|b| {
            !b.remove
                && b.command == command_id
                && !km
                    .user
                    .iter()
                    .any(|u| u.remove && u.command == command_id && (u.keys.is_empty() || u.keys == b.keys))
        }) {
            return Some(key_label(&b.keys));
        }
        for (keys, cmd, _) in default_bindings().rev() {
            if cmd == command_id {
                let removed = km
                    .user
                    .iter()
                    .any(|b| b.remove && b.command == command_id && (b.keys.is_empty() || b.keys == keys));
                if !removed {
                    return Some(key_label(keys));
                }
            }
        }
        return None;
    }
    default_bindings()
        .rev()
        .find(|(_, cmd, _)| *cmd == command_id)
        .map(|(keys, _, _)| key_label(keys))
}

pub fn key_label(keys: &str) -> String {
    let part = |p: &str| {
        let mut words: Vec<&str> = p.split('-').collect();
        words.sort_by_key(|w| modifier_rank(w));
        words
            .into_iter()
            .map(|w| match w {
                // Code-OSS `keyCodes.ts` UI names.
                "up" => "UpArrow".to_string(),
                "down" => "DownArrow".to_string(),
                "left" => "LeftArrow".to_string(),
                "right" => "RightArrow".to_string(),
                "pageup" => "PageUp".to_string(),
                "pagedown" => "PageDown".to_string(),
                _ => {
                    let mut c = w.chars();
                    c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
                }
            })
            .collect::<Vec<_>>()
            .join("+")
    };
    keys.split(' ').map(part).collect::<Vec<_>>().join(" ")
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
    fn when_clauses_parse_and_never_repeat() {
        let mut seen = HashSet::new();
        for (k, _, when) in WHEN_KEYMAP {
            assert!(Expr::parse(when).is_ok(), "{when}");
            assert!(seen.insert((*k, *when)), "{k} {when}");
        }
    }

    #[test]
    fn every_editor_key_maps_to_a_command() {
        for (k, id) in KEYMAP {
            let handled_elsewhere = id.starts_with("workbench.")
                || *id == "editor.action.clipboardPasteAction"
                || *id == "editor.action.formatDocument"
                || *id == "editor.action.triggerSuggest"
                || *id == "editor.action.triggerParameterHints"
                || *id == "editor.action.quickFix"
                || *id == "editor.action.rename"
                || id.starts_with("editor.action.marker.")
                || crate::references::GotoKind::from_command(id).is_some()
                || crate::find_widget::is_find_command(id);
            assert!(handled_elsewhere || editor_command(id, 10).is_some(), "{k} -> {id}");
        }
        assert_eq!(editor_command("cursorDownSelect", 10), Some(Command::CursorDown { select: true }));
        assert_eq!(editor_command("cursorPageDown", 7), Some(Command::CursorPageDown { select: false, page: 7 }));
        assert_eq!(editor_command("deleteLeftSelect", 10), None);
    }

    #[test]
    fn looks_up_by_keystroke() {
        let km = Keymap::default();
        let ctx = ContextKeys::new();
        assert_eq!(km.command_for("ctrl-b", &ctx), Some("workbench.action.toggleSidebarVisibility"));
        assert_eq!(km.command_for("ctrl-f13", &ctx), None);
    }

    #[test]
    fn chords() {
        let km = Keymap::default();
        let ctx = ContextKeys::new();
        assert_eq!(km.command_for("ctrl-k ctrl-o", &ctx), Some("workbench.action.files.openFolder"));
        assert!(km.is_chord_prefix("ctrl-k"));
        assert!(!km.is_chord_prefix("ctrl-o"));
        assert!(!km.is_chord_prefix("ctrl"));
        assert_eq!(key_label("ctrl-k ctrl-o"), "Ctrl+K Ctrl+O");
        assert_eq!(key_label("ctrl-shift-e"), "Ctrl+Shift+E");
        assert_eq!(key_label("ctrl-up"), "Ctrl+UpArrow");
    }

    #[test]
    fn format_selection_chord_needs_a_writable_focused_editor() {
        let km = Keymap::default();
        let mut ctx = ContextKeys::new();
        assert_eq!(km.command_for("ctrl-k ctrl-f", &ctx), None);
        // As formatActions.ts: an empty selection formats its line, so no editorHasSelection.
        ctx.set_bool("editorTextFocus", true);
        assert_eq!(km.command_for("ctrl-k ctrl-f", &ctx), Some("editor.action.formatSelection"));
        ctx.set_bool("editorReadonly", true);
        assert_eq!(km.command_for("ctrl-k ctrl-f", &ctx), None);
        assert_eq!(key_label("ctrl-k ctrl-f"), "Ctrl+K Ctrl+F");
        assert!(crate::commands::COMMANDS
            .iter()
            .any(|c| c.id == "editor.action.formatSelection" && c.title == "Format Selection"));
    }

    #[test]
    fn extension_keybinding_under_user() {
        let ctx = ContextKeys::new();
        let ext = vec![UserBinding {
            keys: "ctrl-alt-x".into(),
            command: "acme.run".into(),
            remove: false,
            when: None,
            when_text: None,
            ext_id: None,
        }];

        // Extension binding works on its own.
        let km = Keymap::with_extensions(Vec::new(), ext.clone());
        assert_eq!(km.command_for("ctrl-alt-x", &ctx), Some("acme.run"));

        // User binding for the same key wins over extension binding.
        let user_override = vec![UserBinding {
            keys: "ctrl-alt-x".into(),
            command: "workbench.action.togglePanel".into(),
            remove: false,
            when: None,
            when_text: None,
            ext_id: None,
        }];
        let km = Keymap::with_extensions(user_override, ext.clone());
        assert_eq!(km.command_for("ctrl-alt-x", &ctx), Some("workbench.action.togglePanel"));

        // User `-command` removes the extension binding.
        let user_remove = vec![UserBinding {
            keys: "ctrl-alt-x".into(),
            command: "acme.run".into(),
            remove: true,
            when: None,
            when_text: None,
            ext_id: None,
        }];
        let km = Keymap::with_extensions(user_remove, ext);
        assert_eq!(km.command_for("ctrl-alt-x", &ctx), None);
    }
}
