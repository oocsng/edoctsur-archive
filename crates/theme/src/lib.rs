mod color;
mod load;

pub use color::{Rgba, ThemeKind};
pub use load::Theme;

/// Every colour key the shell paints. `tools/golden/theme-colors.mjs` reads this list.
pub const SHELL_COLOR_KEYS: &[&str] = &[
    "foreground",     "focusBorder",     "widget.border",     "sash.hoverBorder",
    "titleBar.activeBackground",     "titleBar.activeForeground",     "titleBar.inactiveBackground",     "titleBar.border",
    "commandCenter.background",     "commandCenter.foreground",     "commandCenter.border",
    "menu.background",     "menu.foreground",     "menu.selectionBackground",     "menu.selectionForeground",     "menu.border",     "menubar.selectionBackground",
    "activityBar.background",     "activityBar.foreground",     "activityBar.inactiveForeground",     "activityBar.activeBorder",     "activityBar.border",
    "sideBar.background",     "sideBar.foreground",     "sideBar.border",     "sideBarTitle.foreground",     "sideBarSectionHeader.background",     "sideBarSectionHeader.foreground",     "sideBarSectionHeader.border",
    "list.hoverBackground",     "list.activeSelectionBackground",     "list.activeSelectionForeground",     "list.inactiveSelectionBackground",     "list.focusOutline",     "tree.indentGuidesStroke",
    "button.background",     "button.foreground",     "button.hoverBackground",
    "editorGroupHeader.tabsBackground",     "editorGroupHeader.tabsBorder",
    "tab.activeBackground",     "tab.activeForeground",     "tab.inactiveBackground",     "tab.inactiveForeground",     "tab.border",     "tab.activeBorderTop",     "tab.unfocusedActiveBorderTop",     "tab.hoverBackground",
    "editor.background",     "editor.foreground",     "editorLineNumber.foreground",     "editorLineNumber.activeForeground",     "editorCursor.foreground",     "editor.selectionBackground",     "editor.inactiveSelectionBackground",     "editor.lineHighlightBackground",     "editor.lineHighlightBorder",
    "scrollbarSlider.background",     "scrollbarSlider.hoverBackground",     "scrollbarSlider.activeBackground",     "scrollbar.shadow",
    "panel.background",     "panel.border",     "panelTitle.activeForeground",     "panelTitle.inactiveForeground",     "panelTitle.activeBorder",
    "statusBar.background",     "statusBar.foreground",     "statusBar.border",     "statusBar.noFolderBackground",     "statusBarItem.hoverBackground",     "statusBarItem.remoteBackground",     "statusBarItem.remoteForeground",
];
