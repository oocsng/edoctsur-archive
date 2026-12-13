//! Command metadata (id, title, category) for the command palette.
//! Titles and categories are data read from Code-OSS 1.143.1 (listed in `assets/NOTICE.md`).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandInfo {
    pub id: &'static str,
    pub title: &'static str,
    pub category: Option<&'static str>,
}

pub const COMMANDS: &[CommandInfo] = &[
    CommandInfo { id: "workbench.action.toggleSidebarVisibility", title: "Toggle Primary Side Bar Visibility", category: Some("View") },
    CommandInfo { id: "workbench.action.togglePanel", title: "Toggle Panel Visibility", category: Some("View") },
    CommandInfo { id: "workbench.action.toggleMaximizedPanel", title: "Toggle Maximized Panel", category: Some("View") },
    CommandInfo { id: "workbench.actions.view.problems", title: "Show Problems", category: Some("View") },
    CommandInfo { id: "workbench.action.output.toggleOutput", title: "Toggle Output", category: Some("View") },
    CommandInfo { id: "workbench.output.action.clearOutput", title: "Clear Output", category: Some("View") },
    CommandInfo { id: "workbench.action.output.addCompoundLog", title: "Add Compound Log...", category: Some("Output") },
    CommandInfo { id: "workbench.action.exportLogs", title: "Export Logs...", category: Some("Developer") },
    CommandInfo { id: "workbench.action.importLog", title: "Import Log...", category: Some("Developer") },
    CommandInfo { id: "workbench.view.explorer", title: "Show Explorer", category: Some("View") },
    CommandInfo { id: "workbench.view.extensions", title: "Show Extensions", category: Some("View") },
    CommandInfo { id: "workbench.extensions.action.installVSIX", title: "Install from VSIX...", category: Some("Extensions") },
    CommandInfo { id: "edoctsur.installExtensionById", title: "Install Extension by ID...", category: Some("Extensions") },
    CommandInfo { id: "workbench.extensions.action.installedExtensions", title: "Show Installed Extensions", category: Some("Extensions") },
    CommandInfo { id: "workbench.extensions.action.showRecommendedExtensions", title: "Show Recommended Extensions", category: Some("Extensions") },
    CommandInfo { id: "workbench.extensions.action.checkForUpdates", title: "Check for Extension Updates", category: Some("Extensions") },
    CommandInfo { id: "workbench.extensions.action.updateAllExtensions", title: "Update All Extensions", category: Some("Extensions") },
    CommandInfo { id: "workbench.action.findInFiles", title: "Find in Files", category: Some("Search") },
    CommandInfo { id: "workbench.action.replaceInFiles", title: "Replace in Files", category: Some("Search") },
    CommandInfo { id: "workbench.action.files.newUntitledFile", title: "New Untitled Text File", category: Some("File") },
    CommandInfo { id: "workbench.action.files.openFile", title: "Open File...", category: Some("File") },
    CommandInfo { id: "workbench.action.files.openFolder", title: "Open Folder...", category: Some("File") },
    CommandInfo { id: "workbench.action.files.save", title: "Save", category: Some("File") },
    CommandInfo { id: "workbench.action.files.saveAs", title: "Save As...", category: Some("File") },
    CommandInfo { id: "workbench.action.closeActiveEditor", title: "Close Editor", category: Some("View") },
    CommandInfo { id: "workbench.action.quit", title: "Quit", category: None },
    CommandInfo { id: "workbench.action.restartExtensionHost", title: "Restart Extension Host", category: Some("Developer") },
    CommandInfo { id: "workbench.action.showRuntimeExtensions", title: "Show Running Extensions", category: Some("Developer") },
    CommandInfo { id: "workbench.extensions.action.extensionHostProfile", title: "Start Extension Host Profile", category: None },
    CommandInfo { id: "workbench.extensions.action.stopExtensionHostProfile", title: "Stop Extension Host Profile", category: None },
    CommandInfo { id: "workbench.extensions.action.saveExtensionHostProfile", title: "Save Extension Host Profile", category: None },
    CommandInfo { id: "workbench.extensions.action.debugExtensionHost", title: "Debug Extension Host In New Window", category: Some("Developer") },
    CommandInfo { id: "extension.bisect.start", title: "Start Extension Bisect", category: Some("Help") },
    CommandInfo { id: "extension.bisect.next", title: "Continue Extension Bisect", category: Some("Help") },
    CommandInfo { id: "extension.bisect.stop", title: "Stop Extension Bisect", category: Some("Help") },
    CommandInfo { id: "workbench.action.showCommands", title: "Show All Commands", category: None },
    CommandInfo { id: "workbench.action.quickOpen", title: "Go to File...", category: None },
    CommandInfo { id: "workbench.action.gotoLine", title: "Go to Line/Column...", category: None },
    CommandInfo { id: "editor.action.selectAll", title: "Select All", category: None },
    CommandInfo { id: "editor.action.insertCursorAbove", title: "Add Cursor Above", category: None },
    CommandInfo { id: "editor.action.insertCursorBelow", title: "Add Cursor Below", category: None },
    CommandInfo { id: "editor.action.addSelectionToNextFindMatch", title: "Add Selection to Next Find Match", category: None },
    CommandInfo { id: "undo", title: "Undo", category: None },
    CommandInfo { id: "redo", title: "Redo", category: None },
    CommandInfo { id: "editor.action.clipboardCopyAction", title: "Copy", category: None },
    CommandInfo { id: "editor.action.clipboardCutAction", title: "Cut", category: None },
    CommandInfo { id: "editor.action.clipboardPasteAction", title: "Paste", category: None },
    CommandInfo { id: "editor.action.triggerSuggest", title: "Trigger Suggest", category: None },
    CommandInfo { id: "editor.action.triggerParameterHints", title: "Trigger Parameter Hints", category: None },
    CommandInfo { id: "editor.action.wordHighlight.next", title: "Go to Next Symbol Highlight", category: None },
    CommandInfo { id: "editor.action.wordHighlight.prev", title: "Go to Previous Symbol Highlight", category: None },
    CommandInfo { id: "editor.action.wordHighlight.trigger", title: "Trigger Symbol Highlight", category: None },
    CommandInfo { id: "editor.action.marker.next", title: "Go to Next Problem (Error, Warning, Info)", category: None },
    CommandInfo { id: "editor.action.marker.prev", title: "Go to Previous Problem (Error, Warning, Info)", category: None },
    CommandInfo { id: "editor.action.marker.nextInFiles", title: "Go to Next Problem in Files (Error, Warning, Info)", category: None },
    CommandInfo { id: "editor.action.marker.prevInFiles", title: "Go to Previous Problem in Files (Error, Warning, Info)", category: None },
    CommandInfo { id: "editor.action.formatDocument", title: "Format Document", category: None },
    CommandInfo { id: "editor.action.formatSelection", title: "Format Selection", category: None },
    CommandInfo { id: "editor.action.quickFix", title: "Quick Fix...", category: None },
    CommandInfo { id: "editor.action.rename", title: "Rename Symbol", category: None },
    CommandInfo { id: "editor.action.revealDefinition", title: "Go to Definition", category: None },
    CommandInfo { id: "editor.action.goToImplementation", title: "Go to Implementations", category: None },
    CommandInfo { id: "editor.action.goToReferences", title: "Go to References", category: None },
    CommandInfo { id: "references-view.findReferences", title: "Find All References", category: Some("References") },
    CommandInfo { id: "actions.find", title: "Find", category: None },
    CommandInfo { id: "editor.action.startFindReplaceAction", title: "Replace", category: None },
    CommandInfo { id: "editor.action.nextMatchFindAction", title: "Find Next", category: None },
    CommandInfo { id: "editor.action.previousMatchFindAction", title: "Find Previous", category: None },
    CommandInfo { id: "toggleFindCaseSensitive", title: "Toggle Find Case Sensitive", category: None },
    CommandInfo { id: "toggleFindWholeWord", title: "Toggle Find Whole Word", category: None },
    CommandInfo { id: "toggleFindRegex", title: "Toggle Find Regex", category: None },
    CommandInfo { id: "toggleFindInSelection", title: "Toggle Find in Selection", category: None },
    CommandInfo { id: "editor.action.replaceOne", title: "Replace", category: None },
    CommandInfo { id: "editor.action.replaceAll", title: "Replace All", category: None },
    CommandInfo { id: "editor.action.selectAllMatches", title: "Select All Occurrences of Find Match", category: None },
    CommandInfo { id: "closeFindWidget", title: "Close Find Widget", category: None },
    CommandInfo { id: "workbench.action.openGlobalKeybindings", title: "Open Keyboard Shortcuts", category: Some("Preferences") },
    CommandInfo { id: "workbench.action.openGlobalKeybindingsFile", title: "Open Keyboard Shortcuts (JSON)", category: Some("Preferences") },
    CommandInfo { id: "workbench.action.openSettingsJson", title: "Open User Settings (JSON)", category: Some("Preferences") },
    CommandInfo { id: "workbench.action.openSettings", title: "Settings", category: None },
    CommandInfo { id: "workbench.action.openSettings2", title: "Open Settings (UI)", category: Some("Preferences") },
    CommandInfo { id: "edoctsur.importSettings", title: "Import Settings from Another Editor...", category: Some("Preferences") },
    CommandInfo { id: "edoctsur.importSettings.vscode", title: "Import Settings from VS Code", category: Some("Preferences") },
    CommandInfo { id: "edoctsur.importSettings.vscodium", title: "Import Settings from VSCodium", category: Some("Preferences") },
    CommandInfo { id: "edoctsur.importSettings.cursor", title: "Import Settings from Cursor", category: Some("Preferences") },
    CommandInfo { id: "edoctsur.importSettings.windsurf", title: "Import Settings from Windsurf", category: Some("Preferences") },
    CommandInfo { id: "edoctsur.importSettings.codeOss", title: "Import Settings from Code - OSS", category: Some("Preferences") },
    CommandInfo { id: "edoctsur.importSettings.zed", title: "Import Settings from Zed", category: Some("Preferences") },
    CommandInfo { id: "workbench.action.terminal.toggleTerminal", title: "Toggle Terminal", category: Some("View") },
    CommandInfo { id: "workbench.action.terminal.new", title: "Create New Terminal", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.createTerminalEditor", title: "Create New Terminal in Editor Area", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.createTerminalEditorSide", title: "Create New Terminal in Editor Area to the Side", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.newInNewWindow", title: "New Terminal Window", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.moveToEditor", title: "Move Terminal into Editor Area", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.moveToTerminalPanel", title: "Move Terminal into Panel", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.split", title: "Split Terminal", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.kill", title: "Kill the Active Terminal Instance", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.focus", title: "Focus Terminal", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.focusNext", title: "Focus Next Terminal Group", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.focusPrevious", title: "Focus Previous Terminal Group", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.focusNextPane", title: "Focus Next Terminal in Terminal Group", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.focusPreviousPane", title: "Focus Previous Terminal in Terminal Group", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.resizePaneLeft", title: "Resize Terminal Left", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.resizePaneRight", title: "Resize Terminal Right", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.selectDefaultShell", title: "Select Default Profile", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.copySelection", title: "Copy Selection", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.copyAndClearSelection", title: "Copy and Clear Selection", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.paste", title: "Paste into Active Terminal", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.selectAll", title: "Select All", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.clear", title: "Clear", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.scrollUp", title: "Scroll Up (Line)", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.scrollDown", title: "Scroll Down (Line)", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.scrollUpPage", title: "Scroll Up (Page)", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.scrollDownPage", title: "Scroll Down (Page)", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.scrollToTop", title: "Scroll to Top", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.scrollToBottom", title: "Scroll to Bottom", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.scrollToPreviousCommand", title: "Scroll to Previous Command", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.scrollToNextCommand", title: "Scroll to Next Command", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.goToRecentDirectory", title: "Go to Recent Directory...", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.runRecentCommand", title: "Run Recent Command...", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.runActiveFile", title: "Run Active File In Active Terminal", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.runSelectedText", title: "Run Selected Text In Active Terminal", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.focusFind", title: "Focus Find", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.hideFind", title: "Hide Find", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.findNext", title: "Find Next", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.findPrevious", title: "Find Previous", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.toggleFindCaseSensitive", title: "Toggle Find Using Case Sensitive", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.toggleFindWholeWord", title: "Toggle Find Using Whole Word", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.toggleFindRegex", title: "Toggle Find Using Regex", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.launchHelp", title: "Open Help", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.triggerSuggest", title: "Trigger Suggest", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.acceptSelectedSuggestion", title: "Accept Selected Suggestion", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.acceptSelectedSuggestionEnter", title: "Accept Selected Suggestion (Enter)", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.selectNextSuggestion", title: "Select Next Suggestion", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.selectPrevSuggestion", title: "Select Previous Suggestion", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.hideSuggestWidgetAndNavigateHistory", title: "Hide Suggest Widget and Navigate History", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.selectPrevPageSuggestion", title: "Select Previous Page Suggestion", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.selectNextPageSuggestion", title: "Select Next Page Suggestion", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.hideSuggestWidget", title: "Hide Suggest Widget", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.suggestToggleDetails", title: "Toggle Suggestion Details", category: Some("Terminal") },
    CommandInfo { id: "workbench.action.terminal.suggestToggleDetailsFocus", title: "Toggle Suggestion Details Focus", category: Some("Terminal") },
    // Code-OSS `src/vs/workbench/contrib/tasks/browser/task.contribution.ts:168-340`.
    CommandInfo { id: "workbench.action.tasks.runTask", title: "Run Task", category: Some("Tasks") },
    CommandInfo { id: "workbench.action.tasks.reRunTask", title: "Rerun Last Task", category: Some("Tasks") },
    CommandInfo { id: "workbench.action.tasks.configureTaskRunner", title: "Configure Task", category: Some("Tasks") },
    CommandInfo { id: "workbench.action.tasks.configureDefaultBuildTask", title: "Configure Default Build Task", category: Some("Tasks") },
    CommandInfo { id: "workbench.action.tasks.configureDefaultTestTask", title: "Configure Default Test Task", category: Some("Tasks") },
    CommandInfo { id: "workbench.action.tasks.build", title: "Run Build Task", category: Some("Tasks") },
    CommandInfo { id: "workbench.action.tasks.test", title: "Run Test Task", category: Some("Tasks") },
    CommandInfo { id: "workbench.action.tasks.terminate", title: "Terminate Task", category: Some("Tasks") },
    CommandInfo { id: "workbench.action.tasks.restartTask", title: "Restart Running Task", category: Some("Tasks") },
    CommandInfo { id: "workbench.action.tasks.showTasks", title: "Show Running Tasks", category: Some("Tasks") },
    // Code-OSS `terminalVoiceActions.ts:26-28,84-86`, `editorDictation.ts:56-58,130-132`.
    CommandInfo { id: "workbench.action.terminal.startVoice", title: "Start Dictation in Terminal", category: Some("Voice") },
    CommandInfo { id: "workbench.action.terminal.stopVoice", title: "Stop Dictation in Terminal", category: Some("Voice") },
    CommandInfo { id: "workbench.action.editorDictation.start", title: "Start Dictation in Editor", category: Some("Voice") },
    CommandInfo { id: "workbench.action.editorDictation.stop", title: "Stop Dictation in Editor", category: Some("Voice") },
    CommandInfo { id: "notifications.hideList", title: "Hide Notifications", category: Some("Notifications") },
    CommandInfo { id: "notifications.hideToasts", title: "Hide Notification Toasts", category: Some("Notifications") },
    CommandInfo { id: "notifications.toggleList", title: "Toggle Notifications", category: Some("Notifications") },
    CommandInfo { id: "notifications.clearAll", title: "Clear All Notifications", category: Some("Notifications") },
];

/// Formats a command as shown in the command palette: `"Category: Title"` or `"Title"`.
pub fn palette_label(c: &CommandInfo) -> String {
    match c.category {
        Some(cat) => format!("{cat}: {}", c.title),
        None => c.title.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::default_bindings;
    use crate::title_bar::menu_command_ids;
    use std::collections::HashSet;

    fn is_editor_internal(id: &str) -> bool {
        id.starts_with("cursor")
            || id.starts_with("delete")
            || matches!(id, "type.enter" | "tab" | "outdent" | "removeSecondaryCursors")
    }

    #[test]
    fn every_bound_or_menu_command_has_a_title() {
        let mut seen = HashSet::new();
        for c in COMMANDS {
            assert!(seen.insert(c.id), "duplicate command id in COMMANDS: {}", c.id);
            assert!(!c.title.is_empty(), "empty title for {}", c.id);
        }
        for (_, id, _) in default_bindings() {
            if !is_editor_internal(id) {
                assert!(seen.contains(id), "KEYMAP command missing from COMMANDS: {id}");
            }
        }
        for id in menu_command_ids() {
            assert!(seen.contains(id), "title-bar menu command missing from COMMANDS: {id}");
        }
    }
}
