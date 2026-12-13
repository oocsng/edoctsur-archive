//! User settings in VS Code's `settings.json` format. They live in the user's own config folder
//! (`%APPDATA%\edoctsur\User\settings.json`, mirroring VS Code's `%APPDATA%\Code\User`), never in the repo,
//! so a fresh install starts from VS Code's defaults.

use serde_json::Value;
use std::path::PathBuf;

/// Settings keys edoctsur honours and exposes in the Settings editor.
pub const SUPPORTED_SETTINGS: &[&str] = &[
    "editor.fontFamily",
    "editor.fontSize",
    "editor.lineHeight",
    "editor.fontLigatures",
    "editor.wordSeparators",
    "editor.quickSuggestions",
    "editor.quickSuggestionsDelay",
    "editor.acceptSuggestionOnEnter",
    "editor.hover.delay",
    "editor.hover.above",
    "editor.occurrencesHighlight",
    "editor.occurrencesHighlightDelay",
    "problems.sortOrder",
    "editor.find.loop",
    "editor.find.seedSearchStringFromSelection",
    "editor.semanticHighlighting.enabled",
    "editor.formatOnSave",
    "files.participants.timeout",
    "files.exclude",
    "extensions.allowed",
    "extensions.autoUpdate",
    "extensions.autoUpdateDelay",
    "extensions.autoCheckUpdates",
    "extensions.allowOpenInModalEditor",
    "workbench.colorTheme",
    "workbench.iconTheme",
    "workbench.commandPalette.history",
    "search.exclude",
    "search.useIgnoreFiles",
    "search.smartCase",
    "search.searchOnType",
    "search.searchOnTypeDebouncePeriod",
    "search.maxResults",
    "terminal.integrated.fontFamily",
    "terminal.integrated.fontSize",
    "terminal.integrated.lineHeight",
    "terminal.integrated.cursorStyle",
    "terminal.integrated.cursorBlinking",
    "terminal.integrated.scrollback",
    "terminal.integrated.copyOnSelection",
    "terminal.integrated.rightClickBehavior",
    "terminal.integrated.wordSeparators",
    "terminal.integrated.defaultProfile.windows",
    "terminal.integrated.profiles.windows",
    "terminal.integrated.useWslProfiles",
    "terminal.integrated.cwd",
    "terminal.integrated.commandsToSkipShell",
];

/// The editor font keys of `settings.json`. `Default` is VS Code's Windows default.
#[derive(Clone, Debug, PartialEq)]
pub struct EditorFontSettings {
    /// `editor.fontFamily`, split into families, first choice first.
    pub families: Vec<String>,
    pub size: f32,
    /// In px, after VS Code's rules (see `line_height`).
    pub line_height: f32,
    pub ligatures: bool,
}

impl Default for EditorFontSettings {
    fn default() -> Self {
        // source: DEFAULT_WINDOWS_FONT_FAMILY and EDITOR_FONT_DEFAULTS in Code-OSS fontInfo.ts
        EditorFontSettings { families: split_families("Consolas, 'Courier New', monospace"), size: 14.0, line_height: line_height(0.0, 14.0), ligatures: false }
    }
}

/// Where the user's settings live: VS Code's layout under edoctsur's own name.
/// The workbench keys of `settings.json`. `Default` is VS Code's default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkbenchSettings {
    pub color_theme: String,
    /// `workbench.iconTheme`; `None` (JSON null) means no file icons.
    pub icon_theme: Option<String>,
    /// `workbench.commandPalette.history` (default: 50).
    pub command_palette_history: usize,
}

impl Default for WorkbenchSettings {
    fn default() -> Self {
        WorkbenchSettings {
            color_theme: "Dark 2026".to_string(),
            icon_theme: Some("vs-seti".to_string()),
            command_palette_history: 50,
        }
    }
}

/// Save and formatting keys of `settings.json`. `Default` is VS Code's default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatSettings {
    /// `editor.formatOnSave` (default: false).
    pub format_on_save: bool,
    /// `files.participants.timeout` in milliseconds (default: 60000).
    pub participants_timeout_ms: u64,
}

impl gpui::Global for FormatSettings {}

impl Default for FormatSettings {
    fn default() -> Self {
        Self {
            format_on_save: false,
            participants_timeout_ms: 60_000,
        }
    }
}

/// Reads formatting/save keys from an already-parsed settings JSON value.
pub fn format_settings_from_json(json: &Value) -> FormatSettings {
    let mut s = FormatSettings::default();
    if let Some(b) = json.get("editor.formatOnSave").and_then(Value::as_bool) {
        s.format_on_save = b;
    }
    if let Some(ms) = json.get("files.participants.timeout").and_then(Value::as_u64) {
        s.participants_timeout_ms = ms;
    }
    s
}

/// Hover keys of `settings.json`. `Default` is VS Code's default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoverSettings {
    /// `editor.hover.delay` in milliseconds (default: 300).
    pub delay_ms: u64,
    /// `editor.hover.above`: show above the line when it fits (default: true).
    pub above: bool,
}

impl gpui::Global for HoverSettings {}

impl Default for HoverSettings {
    fn default() -> Self {
        Self { delay_ms: 300, above: true }
    }
}

/// Reads hover keys from an already-parsed settings JSON value.
pub fn hover_settings_from_json(json: &Value) -> HoverSettings {
    let mut s = HoverSettings::default();
    if let Some(ms) = json.get("editor.hover.delay").and_then(Value::as_u64) {
        s.delay_ms = ms;
    }
    if let Some(b) = json.get("editor.hover.above").and_then(Value::as_bool) {
        s.above = b;
    }
    s
}

/// `editor.occurrencesHighlight*`. `Default` is VS Code's default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HighlightSettings {
    /// False for `"off"`. There is one editor group, so "multiFile" has no second editor to reach.
    pub enabled: bool,
    pub delay_ms: u64,
}

impl gpui::Global for HighlightSettings {}

impl Default for HighlightSettings {
    fn default() -> Self {
        Self { enabled: true, delay_ms: 0 }
    }
}

pub fn highlight_settings_from_json(json: &Value) -> HighlightSettings {
    let mut s = HighlightSettings::default();
    if let Some(v) = json.get("editor.occurrencesHighlight") {
        // `false` is the old boolean form of "off".
        s.enabled = v.as_str() != Some("off") && v.as_bool() != Some(false);
    }
    if let Some(ms) = json.get("editor.occurrencesHighlightDelay").and_then(Value::as_u64) {
        s.delay_ms = ms.min(2000);
    }
    s
}

/// `problems.sortOrder`: `"severity"` (default) or `"position"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProblemsSettings {
    pub sort_by_position: bool,
}

impl gpui::Global for ProblemsSettings {}

pub fn problems_settings_from_json(json: &Value) -> ProblemsSettings {
    ProblemsSettings { sort_by_position: json.get("problems.sortOrder").and_then(Value::as_str) == Some("position") }
}

/// Suggest keys of `settings.json`. `Default` is VS Code's default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SuggestSettings {
    /// `editor.quickSuggestions`: whether typing a word character opens the list in code, in comments and in strings.
    pub quick_other: bool,
    pub quick_comments: bool,
    pub quick_strings: bool,
    /// `editor.quickSuggestionsDelay` in milliseconds (default: 10).
    pub quick_delay_ms: u64,
    /// `editor.acceptSuggestionOnEnter`: false only for "off" ("smart" counts as on).
    pub accept_on_enter: bool,
}

impl gpui::Global for SuggestSettings {}

impl Default for SuggestSettings {
    fn default() -> Self {
        Self { quick_other: true, quick_comments: false, quick_strings: false, quick_delay_ms: 10, accept_on_enter: true }
    }
}

/// Reads suggest keys from an already-parsed settings JSON value. A key with the wrong type keeps its default.
pub fn suggest_settings_from_json(json: &Value) -> SuggestSettings {
    let mut s = SuggestSettings::default();
    // "on", "inline" and true turn it on; "off" and false turn it off
    let on = |v: &Value| match v {
        Value::Bool(b) => Some(*b),
        Value::String(t) => Some(t != "off"),
        _ => None,
    };
    match json.get("editor.quickSuggestions") {
        Some(Value::Object(o)) => {
            for (key, slot) in [("other", &mut s.quick_other), ("comments", &mut s.quick_comments), ("strings", &mut s.quick_strings)] {
                if let Some(b) = o.get(key).and_then(on) {
                    *slot = b;
                }
            }
        }
        Some(v) => {
            if let Some(b) = on(v) {
                (s.quick_other, s.quick_comments, s.quick_strings) = (b, b, b);
            }
        }
        None => {}
    }
    if let Some(ms) = json.get("editor.quickSuggestionsDelay").and_then(Value::as_u64) {
        s.quick_delay_ms = ms;
    }
    if let Some(v) = json.get("editor.acceptSuggestionOnEnter").and_then(Value::as_str) {
        s.accept_on_enter = v != "off";
    }
    s
}

/// `editor.semanticHighlighting.enabled` (default: `"configuredByTheme"`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SemanticHighlightingMode {
    True,
    False,
    #[default]
    ConfiguredByTheme,
}

/// Semantic highlighting keys of `settings.json`. `Default` is VS Code's default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SemanticHighlightingSettings {
    pub enabled: SemanticHighlightingMode,
}

impl gpui::Global for SemanticHighlightingSettings {}

impl SemanticHighlightingSettings {
    pub fn is_enabled(self, theme: &edoctsur_theme::Theme) -> bool {
        match self.enabled {
            SemanticHighlightingMode::True => true,
            SemanticHighlightingMode::False => false,
            SemanticHighlightingMode::ConfiguredByTheme => theme.semantic_highlighting(),
        }
    }
}

/// Reads `editor.semanticHighlighting.enabled` from an already-parsed settings JSON value.
pub fn semantic_highlighting_settings_from_json(json: &Value) -> SemanticHighlightingSettings {
    let enabled = match json.get("editor.semanticHighlighting.enabled") {
        Some(Value::Bool(true)) => SemanticHighlightingMode::True,
        Some(Value::Bool(false)) => SemanticHighlightingMode::False,
        Some(Value::String(s)) if s == "configuredByTheme" => SemanticHighlightingMode::ConfiguredByTheme,
        _ => SemanticHighlightingMode::ConfiguredByTheme,
    };
    SemanticHighlightingSettings { enabled }
}

/// `editor.find.seedSearchStringFromSelection` (default: `"always"`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeedSearchStringFromSelection {
    #[default]
    Always,
    Selection,
    Never,
}

/// `USUAL_WORD_SEPARATORS` from Code-OSS `wordHelper.ts` (31 chars).
pub const DEFAULT_WORD_SEPARATORS: &str = "`~!@#$%^&*()-=+[{]}\\|;:'\",.<>/?";

/// Find and word-separator keys of `settings.json`. `Default` is VS Code's default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindSettings {
    pub seed_from_selection: SeedSearchStringFromSelection,
    pub loop_search: bool,
    pub word_separators: String,
}

impl gpui::Global for FindSettings {}

impl Default for FindSettings {
    fn default() -> Self {
        Self {
            seed_from_selection: SeedSearchStringFromSelection::Always,
            loop_search: true,
            word_separators: DEFAULT_WORD_SEPARATORS.to_string(),
        }
    }
}

/// Reads find keys and `editor.wordSeparators` from an already-parsed settings JSON value.
pub fn find_settings_from_json(json: &Value) -> FindSettings {
    let mut s = FindSettings::default();
    if let Some(v) = json.get("editor.find.seedSearchStringFromSelection").and_then(Value::as_str) {
        match v {
            "always" => s.seed_from_selection = SeedSearchStringFromSelection::Always,
            "selection" => s.seed_from_selection = SeedSearchStringFromSelection::Selection,
            "never" => s.seed_from_selection = SeedSearchStringFromSelection::Never,
            _ => {}
        }
    }
    if let Some(b) = json.get("editor.find.loop").and_then(Value::as_bool) {
        s.loop_search = b;
    }
    if let Some(sep) = json.get("editor.wordSeparators").and_then(Value::as_str) {
        s.word_separators = sep.to_string();
    }
    s
}

/// Default `files.exclude` globs (VS Code defaults).
pub const DEFAULT_FILES_EXCLUDE: &[&str] = &["**/.git", "**/.svn", "**/.hg", "**/.jj", "**/.DS_Store", "**/Thumbs.db"];

/// Default `search.exclude` globs (VS Code defaults).
pub const DEFAULT_SEARCH_EXCLUDE: &[&str] = &["**/node_modules", "**/bower_components", "**/*.code-search"];

/// Search & file-exclusion keys of `settings.json`. `Default` is VS Code's default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchSettings {
    pub default_excludes: Vec<String>,
    pub use_ignore_files: bool,
    pub max_results: usize,
    pub search_on_type: bool,
    pub search_on_type_debounce: u64,
    pub smart_case: bool,
}

impl gpui::Global for SearchSettings {}

impl Default for SearchSettings {
    fn default() -> Self {
        Self {
            default_excludes: DEFAULT_FILES_EXCLUDE
                .iter()
                .chain(DEFAULT_SEARCH_EXCLUDE.iter())
                .map(|s| (*s).to_string())
                .collect(),
            use_ignore_files: true,
            max_results: 20_000,
            search_on_type: true,
            search_on_type_debounce: 300,
            smart_case: false,
        }
    }
}

impl SearchSettings {
    pub fn search_options(&self) -> edoctsur_search::SearchOptions {
        edoctsur_search::SearchOptions {
            includes: Vec::new(),
            excludes: Vec::new(),
            default_excludes: self.default_excludes.clone(),
            use_ignore_files: self.use_ignore_files,
            max_results: self.max_results,
        }
    }
}

/// Reads `files.exclude`, `search.exclude`, `search.useIgnoreFiles`, `search.maxResults`,
/// `search.searchOnType`, `search.searchOnTypeDebouncePeriod`, and `search.smartCase` from settings JSON.
pub fn search_settings_from_json(json: &Value) -> SearchSettings {
    let mut map: std::collections::BTreeMap<String, bool> = DEFAULT_FILES_EXCLUDE
        .iter()
        .chain(DEFAULT_SEARCH_EXCLUDE.iter())
        .map(|s| ((*s).to_string(), true))
        .collect();
    for key in ["files.exclude", "search.exclude"] {
        if let Some(obj) = json.get(key).and_then(Value::as_object) {
            for (glob, val) in obj {
                if let Some(enabled) = val.as_bool() {
                    map.insert(glob.clone(), enabled);
                }
            }
        }
    }
    let default_excludes = map.into_iter().filter_map(|(g, on)| on.then_some(g)).collect();
    let use_ignore_files = json.get("search.useIgnoreFiles").and_then(Value::as_bool).unwrap_or(true);
    let max_results = json.get("search.maxResults").and_then(Value::as_u64).map_or(20_000, |n| n as usize);
    let search_on_type = json.get("search.searchOnType").and_then(Value::as_bool).unwrap_or(true);
    let search_on_type_debounce = json.get("search.searchOnTypeDebouncePeriod").and_then(Value::as_u64).unwrap_or(300);
    let smart_case = json.get("search.smartCase").and_then(Value::as_bool).unwrap_or(false);
    SearchSettings {
        default_excludes,
        use_ignore_files,
        max_results,
        search_on_type,
        search_on_type_debounce,
        smart_case,
    }
}

/// `terminal.integrated.defaultLocation` (default: `"view"`).
/// Source: Code-OSS `src/vs/workbench/contrib/terminal/common/terminalConfiguration.ts:116-127`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TerminalLocation {
    #[default]
    View,
    Editor,
}

/// `terminal.integrated.cursorStyle` (default: `"block"`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorStyle {
    #[default]
    Block,
    Line,
    Underline,
}

/// `terminal.integrated.rightClickBehavior` (default on Windows: `"copyPaste"`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RightClick {
    #[default]
    CopyPaste,
    Default,
    Paste,
    SelectWord,
    Nothing,
}

/// `terminal.integrated.shellIntegration.decorationsEnabled` (default: `"both"`).
/// Source: Code-OSS `terminalConfiguration.ts:629-641`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DecorationsEnabled {
    #[default]
    Both,
    Gutter,
    OverviewRuler,
    Never,
}

impl DecorationsEnabled {
    pub fn show_gutter(self) -> bool {
        matches!(self, Self::Both | Self::Gutter)
    }

    pub fn show_overview_ruler(self) -> bool {
        matches!(self, Self::Both | Self::OverviewRuler)
    }
}

/// `terminal.integrated.suggest.quickSuggestions` (`terminalSuggestConfiguration.ts:74-81,96-123`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalQuickSuggestions {
    pub commands: bool,
    pub arguments: bool,
    pub unknown: bool,
}

/// `terminal.integrated.suggest.runOnEnter` (`terminalSuggestConfiguration.ts:130-141`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TerminalRunOnEnter {
    #[default]
    Never,
    ExactMatch,
    ExactMatchIgnoreExtension,
    Always,
}

impl TerminalRunOnEnter {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::ExactMatch => "exactMatch",
            Self::ExactMatchIgnoreExtension => "exactMatchIgnoreExtension",
            Self::Always => "always",
        }
    }
}

/// `terminal.integrated.suggest.selectionMode` (`terminalSuggestConfiguration.ts:142-152`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TerminalSelectionMode {
    #[default]
    Partial,
    Always,
    Never,
}

impl TerminalSelectionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Partial => "partial",
            Self::Always => "always",
            Self::Never => "never",
        }
    }
}

/// `terminal.integrated.suggest.cdPath` (`terminalSuggestConfiguration.ts:167-178`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TerminalCdPath {
    Off,
    Relative,
    #[default]
    Absolute,
}

/// `terminal.integrated.suggest.inlineSuggestion` (`terminalSuggestConfiguration.ts:179-190`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TerminalInlineSuggestion {
    Off,
    AlwaysOnTopExceptExactMatch,
    #[default]
    AlwaysOnTop,
}

/// `terminal.integrated.suggest.*` settings (`terminalSuggestConfiguration.ts:12-265`).
// shortcut: parse-only (not in SUPPORTED_SETTINGS so schema.json golden stays untouched).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalSuggestSettings {
    pub enabled: bool,
    pub quick_suggestions: TerminalQuickSuggestions,
    pub suggest_on_trigger_characters: bool,
    pub run_on_enter: TerminalRunOnEnter,
    pub selection_mode: TerminalSelectionMode,
    pub show_status_bar: bool,
    pub cd_path: TerminalCdPath,
    pub inline_suggestion: TerminalInlineSuggestion,
    pub up_arrow_navigates_history: bool,
    pub insert_trailing_space: bool,
    pub windows_executable_extensions: std::collections::BTreeMap<String, bool>,
    pub providers: std::collections::BTreeMap<String, bool>,
}

impl Default for TerminalSuggestSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            quick_suggestions: TerminalQuickSuggestions::default(),
            suggest_on_trigger_characters: false,
            run_on_enter: TerminalRunOnEnter::Never,
            selection_mode: TerminalSelectionMode::Partial,
            show_status_bar: true,
            cd_path: TerminalCdPath::Absolute,
            inline_suggestion: TerminalInlineSuggestion::AlwaysOnTop,
            up_arrow_navigates_history: true,
            insert_trailing_space: false,
            windows_executable_extensions: std::collections::BTreeMap::new(),
            providers: std::collections::BTreeMap::new(),
        }
    }
}

/// Default `terminal.integrated.wordSeparators` from Code-OSS `terminalConfiguration.js`.
pub const DEFAULT_TERMINAL_WORD_SEPARATORS: &str = " ()[]{}',\"`─‘’“”|";

/// Terminal keys of `settings.json`. `Default` is VS Code's Windows default.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalSettings {
    pub font_family: Option<Vec<String>>,
    pub font_size: f32,
    pub line_height: f32,
    pub cursor_style: CursorStyle,
    pub cursor_blinking: bool,
    pub scrollback: usize,
    pub copy_on_selection: bool,
    pub right_click: RightClick,
    pub word_separators: String,
    pub default_profile: Option<String>,
    pub profiles: Option<serde_json::Value>,
    /// Code-OSS `terminalPlatformConfiguration.ts:390-394`.
    pub use_wsl_profiles: bool,
    pub cwd: Option<PathBuf>,
    pub commands_to_skip_shell: Vec<String>,
    // Parse-only settings (not in SUPPORTED_SETTINGS so schema.json golden stays untouched).
    pub shell_integration_enabled: bool,
    pub shell_integration_decorations_enabled: DecorationsEnabled,
    pub sticky_scroll_enabled: bool,
    pub sticky_scroll_max_line_count: usize,
    /// `terminal.integrated.initialHint` (`terminalInitialHintConfiguration.ts:11-22`, default `true`).
    pub initial_hint: bool,
    /// `terminal.integrated.sendKeybindingsToShell` (`terminalConfiguration.ts`, default `false`).
    pub send_keybindings_to_shell: bool,
    /// `terminal.integrated.defaultLocation` (`terminalConfiguration.ts:116-127`, default `"view"`).
    pub default_location: TerminalLocation,
    pub suggest: TerminalSuggestSettings,
}

impl gpui::Global for TerminalSettings {}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font_family: None,
            font_size: 14.0,
            line_height: 1.0,
            cursor_style: CursorStyle::Block,
            cursor_blinking: false,
            scrollback: 1000,
            copy_on_selection: false,
            right_click: RightClick::CopyPaste,
            word_separators: DEFAULT_TERMINAL_WORD_SEPARATORS.to_string(),
            default_profile: None,
            use_wsl_profiles: true,
            profiles: None,
            cwd: None,
            commands_to_skip_shell: Vec::new(),
            shell_integration_enabled: true,
            shell_integration_decorations_enabled: DecorationsEnabled::Both,
            sticky_scroll_enabled: true,
            sticky_scroll_max_line_count: 5,
            initial_hint: true,
            send_keybindings_to_shell: false,
            default_location: TerminalLocation::View,
            suggest: TerminalSuggestSettings::default(),
        }
    }
}

/// Reads `terminal.integrated.*` keys from an already-parsed settings JSON value.
pub fn terminal_settings_from_json(json: &Value) -> TerminalSettings {
    let mut s = TerminalSettings::default();
    if let Some(f) = json.get("terminal.integrated.fontFamily").and_then(Value::as_str) {
        let families = split_families(f);
        if !families.is_empty() {
            s.font_family = Some(families);
        }
    }
    if let Some(n) = json.get("terminal.integrated.fontSize").and_then(Value::as_f64) {
        s.font_size = (n as f32).clamp(6.0, 100.0);
    }
    if let Some(n) = json.get("terminal.integrated.lineHeight").and_then(Value::as_f64)
        && n > 0.0
    {
        s.line_height = n as f32;
    }
    if let Some(v) = json.get("terminal.integrated.cursorStyle").and_then(Value::as_str) {
        match v {
            "block" => s.cursor_style = CursorStyle::Block,
            "line" => s.cursor_style = CursorStyle::Line,
            "underline" => s.cursor_style = CursorStyle::Underline,
            _ => {}
        }
    }
    if let Some(b) = json.get("terminal.integrated.cursorBlinking").and_then(Value::as_bool) {
        s.cursor_blinking = b;
    }
    if let Some(n) = json.get("terminal.integrated.scrollback").and_then(Value::as_u64) {
        s.scrollback = n as usize;
    }
    if let Some(b) = json.get("terminal.integrated.copyOnSelection").and_then(Value::as_bool) {
        s.copy_on_selection = b;
    }
    if let Some(v) = json.get("terminal.integrated.rightClickBehavior").and_then(Value::as_str) {
        match v {
            "copyPaste" => s.right_click = RightClick::CopyPaste,
            "default" => s.right_click = RightClick::Default,
            "paste" => s.right_click = RightClick::Paste,
            "selectWord" => s.right_click = RightClick::SelectWord,
            "nothing" => s.right_click = RightClick::Nothing,
            _ => {}
        }
    }
    if let Some(sep) = json.get("terminal.integrated.wordSeparators").and_then(Value::as_str) {
        s.word_separators = sep.to_string();
    }
    if let Some(p) = json.get("terminal.integrated.defaultProfile.windows").and_then(Value::as_str)
        && !p.is_empty()
    {
        s.default_profile = Some(p.to_string());
    }
    if let Some(v) = json.get("terminal.integrated.profiles.windows")
        && v.is_object()
    {
        s.profiles = Some(v.clone());
    }
    if let Some(b) = json.get("terminal.integrated.useWslProfiles").and_then(Value::as_bool) {
        s.use_wsl_profiles = b;
    }
    if let Some(cwd) = json.get("terminal.integrated.cwd").and_then(Value::as_str)
        && !cwd.is_empty()
    {
        s.cwd = Some(PathBuf::from(cwd));
    }
    if let Some(arr) = json.get("terminal.integrated.commandsToSkipShell").and_then(Value::as_array) {
        s.commands_to_skip_shell = arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
    }
    if let Some(b) = json.get("terminal.integrated.shellIntegration.enabled").and_then(Value::as_bool) {
        s.shell_integration_enabled = b;
    }
    if let Some(v) = json.get("terminal.integrated.shellIntegration.decorationsEnabled").and_then(Value::as_str) {
        match v {
            "both" => s.shell_integration_decorations_enabled = DecorationsEnabled::Both,
            "gutter" => s.shell_integration_decorations_enabled = DecorationsEnabled::Gutter,
            "overviewRuler" => s.shell_integration_decorations_enabled = DecorationsEnabled::OverviewRuler,
            "never" => s.shell_integration_decorations_enabled = DecorationsEnabled::Never,
            _ => {}
        }
    }
    if let Some(b) = json.get("terminal.integrated.stickyScroll.enabled").and_then(Value::as_bool) {
        s.sticky_scroll_enabled = b;
    }
    if let Some(n) = json.get("terminal.integrated.stickyScroll.maxLineCount").and_then(Value::as_u64) {
        s.sticky_scroll_max_line_count = (n as usize).clamp(1, 10);
    }
    if let Some(b) = json.get("terminal.integrated.initialHint").and_then(Value::as_bool) {
        s.initial_hint = b;
    }
    if let Some(b) = json.get("terminal.integrated.sendKeybindingsToShell").and_then(Value::as_bool) {
        s.send_keybindings_to_shell = b;
    }
    if let Some(v) = json.get("terminal.integrated.defaultLocation").and_then(Value::as_str) {
        match v {
            "view" => s.default_location = TerminalLocation::View,
            "editor" => s.default_location = TerminalLocation::Editor,
            _ => {}
        }
    }
    if let Some(b) = json.get("terminal.integrated.suggest.enabled").and_then(Value::as_bool) {
        s.suggest.enabled = b;
    }
    // Code-OSS `normalizeQuickSuggestionsConfig` (`terminalSuggestConfiguration.ts:74-81`).
    match json.get("terminal.integrated.suggest.quickSuggestions") {
        Some(Value::Bool(true)) => {
            s.suggest.quick_suggestions = TerminalQuickSuggestions { commands: true, arguments: true, unknown: false };
        }
        Some(Value::Bool(false)) => {
            s.suggest.quick_suggestions = TerminalQuickSuggestions { commands: false, arguments: false, unknown: false };
        }
        Some(Value::Object(o)) => {
            let on = |v: &Value| match v {
                Value::String(t) if t == "on" => Some(true),
                Value::String(t) if t == "off" => Some(false),
                _ => None,
            };
            if let Some(b) = o.get("commands").and_then(on) {
                s.suggest.quick_suggestions.commands = b;
            }
            if let Some(b) = o.get("arguments").and_then(on) {
                s.suggest.quick_suggestions.arguments = b;
            }
            if let Some(b) = o.get("unknown").and_then(on) {
                s.suggest.quick_suggestions.unknown = b;
            }
        }
        _ => {}
    }
    if let Some(b) = json.get("terminal.integrated.suggest.suggestOnTriggerCharacters").and_then(Value::as_bool) {
        s.suggest.suggest_on_trigger_characters = b;
    }
    if let Some(v) = json.get("terminal.integrated.suggest.runOnEnter").and_then(Value::as_str) {
        match v {
            "never" => s.suggest.run_on_enter = TerminalRunOnEnter::Never,
            "exactMatch" => s.suggest.run_on_enter = TerminalRunOnEnter::ExactMatch,
            "exactMatchIgnoreExtension" => s.suggest.run_on_enter = TerminalRunOnEnter::ExactMatchIgnoreExtension,
            "always" => s.suggest.run_on_enter = TerminalRunOnEnter::Always,
            _ => {}
        }
    }
    if let Some(v) = json.get("terminal.integrated.suggest.selectionMode").and_then(Value::as_str) {
        match v {
            "partial" => s.suggest.selection_mode = TerminalSelectionMode::Partial,
            "always" => s.suggest.selection_mode = TerminalSelectionMode::Always,
            "never" => s.suggest.selection_mode = TerminalSelectionMode::Never,
            _ => {}
        }
    }
    if let Some(b) = json.get("terminal.integrated.suggest.showStatusBar").and_then(Value::as_bool) {
        s.suggest.show_status_bar = b;
    }
    if let Some(v) = json.get("terminal.integrated.suggest.cdPath").and_then(Value::as_str) {
        match v {
            "off" => s.suggest.cd_path = TerminalCdPath::Off,
            "relative" => s.suggest.cd_path = TerminalCdPath::Relative,
            "absolute" => s.suggest.cd_path = TerminalCdPath::Absolute,
            _ => {}
        }
    }
    if let Some(v) = json.get("terminal.integrated.suggest.inlineSuggestion").and_then(Value::as_str) {
        match v {
            "off" => s.suggest.inline_suggestion = TerminalInlineSuggestion::Off,
            "alwaysOnTopExceptExactMatch" => {
                s.suggest.inline_suggestion = TerminalInlineSuggestion::AlwaysOnTopExceptExactMatch;
            }
            "alwaysOnTop" => s.suggest.inline_suggestion = TerminalInlineSuggestion::AlwaysOnTop,
            _ => {}
        }
    }
    if let Some(b) = json.get("terminal.integrated.suggest.upArrowNavigatesHistory").and_then(Value::as_bool) {
        s.suggest.up_arrow_navigates_history = b;
    }
    if let Some(b) = json.get("terminal.integrated.suggest.insertTrailingSpace").and_then(Value::as_bool) {
        s.suggest.insert_trailing_space = b;
    }
    if let Some(obj) = json.get("terminal.integrated.suggest.windowsExecutableExtensions").and_then(Value::as_object) {
        for (k, v) in obj {
            if let Some(b) = v.as_bool() {
                s.suggest.windows_executable_extensions.insert(k.clone(), b);
            }
        }
    }
    if let Some(obj) = json.get("terminal.integrated.suggest.providers").and_then(Value::as_object) {
        for (k, v) in obj {
            if let Some(b) = v.as_bool() {
                s.suggest.providers.insert(k.clone(), b);
            }
        }
    }
    s
}

/// Reads terminal keys from JSONC settings text. A key with the wrong type keeps its default.
pub fn parse_terminal_settings(text: &str) -> Result<TerminalSettings, String> {
    let json: Value = jsonc_parser::parse_to_serde_value(text, &Default::default()).map_err(|e| e.to_string())?;
    Ok(terminal_settings_from_json(&json))
}

/// Accessibility voice settings (`accessibilityConfiguration.ts:1018-1086`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceSettings {
    /// `accessibility.voice.speechLanguage`: `"auto"` or a BCP-47 tag from `SPEECH_LANGUAGES`.
    pub speech_language: String,
    /// `accessibility.voice.speechTimeout`: silence timeout in ms (`0` = disabled).
    pub speech_timeout_ms: u64,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            speech_language: "auto".to_string(),
            speech_timeout_ms: 0,
        }
    }
}

pub fn voice_settings_from_json(json: &Value) -> VoiceSettings {
    let mut s = VoiceSettings::default();
    if let Some(lang) = json.get("accessibility.voice.speechLanguage").and_then(Value::as_str) {
        s.speech_language = lang.to_string();
    }
    if let Some(ms) = json.get("accessibility.voice.speechTimeout").and_then(Value::as_u64) {
        s.speech_timeout_ms = ms;
    }
    s
}

/// Reads voice keys from JSONC settings text. A key with the wrong type keeps its default.
pub fn parse_voice_settings(text: &str) -> Result<VoiceSettings, String> {
    let json: Value = jsonc_parser::parse_to_serde_value(text, &Default::default()).map_err(|e| e.to_string())?;
    Ok(voice_settings_from_json(&json))
}

/// Reads formatting/save keys from JSONC settings text. A key with the wrong type keeps its default.
pub fn parse_format_settings(text: &str) -> Result<FormatSettings, String> {
    let json: Value = jsonc_parser::parse_to_serde_value(text, &Default::default()).map_err(|e| e.to_string())?;
    Ok(format_settings_from_json(&json))
}

/// The user's workbench settings; defaults when there is no settings file, or it can't be read or parsed.
pub fn load_workbench_settings() -> WorkbenchSettings {
    load_settings(parse_workbench_settings)
}

/// Reads the workbench keys from JSONC settings text. A key with the wrong type keeps its default.
pub fn parse_workbench_settings(text: &str) -> Result<WorkbenchSettings, String> {
    let json: Value = jsonc_parser::parse_to_serde_value(text, &Default::default()).map_err(|e| e.to_string())?;
    let mut s = WorkbenchSettings::default();
    if let Some(theme) = json.get("workbench.colorTheme").and_then(Value::as_str).filter(|t| !t.is_empty()) {
        s.color_theme = theme.to_string();
    }
    match json.get("workbench.iconTheme") {
        Some(Value::String(t)) if !t.is_empty() => s.icon_theme = Some(t.clone()),
        Some(Value::Null) => s.icon_theme = None,
        _ => {}
    }
    if let Some(n) = json.get("workbench.commandPalette.history").and_then(Value::as_u64) {
        s.command_palette_history = n as usize;
    }
    Ok(s)
}

/// Every setting that can change while the editor runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub workbench: WorkbenchSettings,
    pub font: EditorFontSettings,
}

/// The outcome of re-reading settings: the settings now in force and what must be rebuilt.
#[derive(Debug)]
pub struct Reloaded {
    pub settings: Settings,
    /// The colour theme changed: theme, token colours and (they follow the theme's light/dark kind) icons.
    pub theme: bool,
    /// The icon theme or the colour theme changed.
    pub icons: bool,
    pub font: bool,
    /// Why the text was ignored; `settings` is then the current ones, unlike at startup where defaults apply.
    pub warning: Option<String>,
}

/// Re-reads settings from the text of the settings file (`None`: no file, so defaults) against the `current` ones.
pub fn reload(text: Option<&str>, current: &Settings) -> Reloaded {
    let parsed = match text {
        None => Ok(Settings::default()),
        Some(t) => parse_workbench_settings(t).and_then(|workbench| Ok(Settings { workbench, font: parse_editor_font(t)? })),
    };
    match parsed {
        Ok(new) => {
            let theme = new.workbench.color_theme != current.workbench.color_theme;
            Reloaded {
                theme,
                icons: theme || new.workbench.icon_theme != current.workbench.icon_theme,
                font: new.font != current.font,
                settings: new,
                warning: None,
            }
        }
        Err(e) => Reloaded { settings: current.clone(), theme: false, icons: false, font: false, warning: Some(e) },
    }
}

pub fn user_settings_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("edoctsur").join("User").join("settings.json"))
}

pub fn user_keybindings_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("edoctsur").join("User").join("keybindings.json"))
}

/// Parses JSONC settings text into a raw JSON value, or `Value::Null` when broken.
pub fn parse_settings_json(text: &str) -> Value {
    jsonc_parser::parse_to_serde_value(text, &Default::default()).unwrap_or(Value::Null)
}

/// Reads the user's `settings.json` as raw JSON, or `Value::Null` when the file is missing or broken.
pub fn load_user_settings_json() -> Value {
    let Some(path) = user_settings_path() else { return Value::Null };
    match std::fs::read_to_string(&path) {
        Ok(text) => parse_settings_json(&text),
        Err(_) => Value::Null,
    }
}

/// The user's editor font settings; defaults when there is no settings file, or it can't be read or parsed.
pub fn load_editor_font() -> EditorFontSettings {
    load_settings(parse_editor_font)
}

fn load_settings<T: Default>(parse: impl FnOnce(&str) -> Result<T, String>) -> T {
    let Some(path) = user_settings_path() else { return T::default() };
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text).unwrap_or_else(|e| {
            eprintln!("edoctsur: ignoring {}: {e}", path.display());
            T::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => T::default(),
        Err(e) => {
            eprintln!("edoctsur: can't read {}: {e}", path.display());
            T::default()
        }
    }
}

/// Reads the editor font keys from JSONC settings text. A key with the wrong type keeps its default.
pub fn parse_editor_font(text: &str) -> Result<EditorFontSettings, String> {
    let json: Value = jsonc_parser::parse_to_serde_value(text, &Default::default()).map_err(|e| e.to_string())?;
    let mut s = EditorFontSettings::default();
    if let Some(f) = json.get("editor.fontFamily").and_then(Value::as_str) {
        let families = split_families(f);
        if !families.is_empty() {
            s.families = families;
        }
    }
    if let Some(n) = json.get("editor.fontSize").and_then(Value::as_f64) {
        s.size = (n as f32).clamp(6.0, 100.0);
    }
    let raw_lh = json.get("editor.lineHeight").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    s.line_height = line_height(raw_lh, s.size);
    // shortcut: a feature string ("'ss01', 'calt'") only turns ligatures on; per-feature control comes with the full settings work.
    s.ligatures = match json.get("editor.fontLigatures") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(f)) => !f.trim().is_empty() && f.trim() != "false",
        _ => false,
    };
    Ok(s)
}

/// VS Code's rule (BareFontInfo._create): 0 → 1.35 × size; below 8 → a multiple of the size; rounded; at least 8.
fn line_height(raw: f32, size: f32) -> f32 {
    let lh = if raw == 0.0 { 1.35 * size } else if raw < 8.0 { raw * size } else { raw };
    lh.round().max(8.0)
}

fn split_families(s: &str) -> Vec<String> {
    s.split(',').map(|f| f.trim().trim_matches(|c| c == '\'' || c == '"').trim().to_string()).filter(|f| !f.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_settings_give_vs_code_defaults() {
        let s = parse_editor_font("{}").unwrap();
        assert_eq!(s, EditorFontSettings::default());
        assert_eq!((s.families[0].as_str(), s.size, s.line_height, s.ligatures), ("Consolas", 14.0, 19.0, false));
    }

    #[test]
    fn reads_font_keys_with_comments_and_quotes() {
        let s = parse_editor_font(
            r#"{
                // Editor
                "editor.fontFamily": "'JetBrainsMono Nerd Font', monospace",
                "editor.fontSize": 13,
                "editor.lineHeight": 22,
                "editor.fontLigatures": true,
            }"#,
        )
        .unwrap();
        assert_eq!(s.families, vec!["JetBrainsMono Nerd Font".to_string(), "monospace".to_string()]);
        assert_eq!((s.size, s.line_height, s.ligatures), (13.0, 22.0, true));
    }

    #[test]
    fn line_height_follows_vs_code_rules() {
        // 0 → 1.35 × size, below 8 → a multiple of the size, then rounded, never below 8.
        let lh = |v: &str| parse_editor_font(&format!(r#"{{"editor.fontSize": 14, "editor.lineHeight": {v}}}"#)).unwrap().line_height;
        assert_eq!(lh("0"), 19.0);
        assert_eq!(lh("1.5"), 21.0);
        assert_eq!(lh("22"), 22.0);
        assert_eq!(lh("8.4"), 8.0);
    }

    #[test]
    fn font_size_is_clamped_like_vs_code() {
        assert_eq!(parse_editor_font(r#"{"editor.fontSize": 2}"#).unwrap().size, 6.0);
        assert_eq!(parse_editor_font(r#"{"editor.fontSize": 500}"#).unwrap().size, 100.0);
    }

    #[test]
    fn ligature_feature_string_counts_as_on() {
        assert!(parse_editor_font(r#"{"editor.fontLigatures": "'ss01'"}"#).unwrap().ligatures);
    }

    #[test]
    fn wrong_types_fall_back_per_key() {
        let s = parse_editor_font(r#"{"editor.fontSize": "big", "editor.fontFamily": 3, "editor.fontLigatures": true}"#).unwrap();
        assert_eq!((s.size, s.families[0].as_str(), s.ligatures), (14.0, "Consolas", true));
    }

    #[test]
    fn broken_json_is_an_error() {
        assert!(parse_editor_font("{ \"editor.fontSize\": ").is_err());
    }

    #[test]
    fn empty_workbench_settings_default_to_dark_2026() {
        let s = parse_workbench_settings("{}").unwrap();
        assert_eq!(s, WorkbenchSettings::default());
        assert_eq!(s.color_theme, "Dark 2026");
    }

    #[test]
    fn reads_color_theme_with_comments() {
        let s = parse_workbench_settings(
            r#"{
                // Theme
                "workbench.colorTheme": "Monokai",
            }"#,
        )
        .unwrap();
        assert_eq!(s.color_theme, "Monokai");
    }

    #[test]
    fn wrong_type_color_theme_falls_back_to_default() {
        let s = parse_workbench_settings(r#"{"workbench.colorTheme": 42}"#).unwrap();
        assert_eq!(s.color_theme, "Dark 2026");
    }

    #[test]
    fn icon_theme_defaults_to_vs_seti() {
        assert_eq!(parse_workbench_settings("{}").unwrap().icon_theme.as_deref(), Some("vs-seti"));
    }

    #[test]
    fn reads_icon_theme_and_null_means_none() {
        let s = parse_workbench_settings(r#"{"workbench.iconTheme": "material-icon-theme"}"#).unwrap();
        assert_eq!(s.icon_theme.as_deref(), Some("material-icon-theme"));
        assert_eq!(parse_workbench_settings(r#"{"workbench.iconTheme": null}"#).unwrap().icon_theme, None);
    }

    #[test]
    fn wrong_type_icon_theme_falls_back_to_default() {
        let s = parse_workbench_settings(r#"{"workbench.iconTheme": 42}"#).unwrap();
        assert_eq!(s.icon_theme.as_deref(), Some("vs-seti"));
    }

    fn current() -> Settings {
        Settings { workbench: parse_workbench_settings(r#"{"workbench.colorTheme": "Monokai"}"#).unwrap(), font: parse_editor_font(r#"{"editor.fontSize": 13}"#).unwrap() }
    }

    #[test]
    fn reload_with_only_font_keys_changed_reports_font_not_theme() {
        let r = reload(Some(r#"{"workbench.colorTheme": "Monokai", "editor.fontSize": 20}"#), &current());
        assert_eq!((r.font, r.theme, r.icons, r.warning), (true, false, false, None));
        assert_eq!(r.settings.font.size, 20.0);
    }

    #[test]
    fn reload_with_a_new_colour_theme_reports_theme_and_icons() {
        let r = reload(Some(r#"{"workbench.colorTheme": "Light 2026", "editor.fontSize": 13}"#), &current());
        assert_eq!((r.theme, r.icons, r.font), (true, true, false));
        assert_eq!(r.settings.workbench.color_theme, "Light 2026");
    }

    #[test]
    fn reload_with_only_a_new_icon_theme_reports_icons_not_theme() {
        let r = reload(Some(r#"{"workbench.colorTheme": "Monokai", "workbench.iconTheme": null, "editor.fontSize": 13}"#), &current());
        assert_eq!((r.theme, r.icons, r.font), (false, true, false));
    }

    #[test]
    fn reload_of_broken_json_keeps_the_current_settings() {
        let r = reload(Some("{ \"editor.fontSize\": "), &current());
        assert_eq!(r.settings, current());
        assert_eq!((r.theme, r.icons, r.font), (false, false, false));
        assert!(r.warning.is_some());
    }

    #[test]
    fn reload_of_a_missing_file_gives_defaults() {
        let r = reload(None, &current());
        assert_eq!(r.settings, Settings::default());
        assert_eq!((r.theme, r.icons, r.font, r.warning), (true, true, true, None));
    }

    #[test]
    fn broken_json_for_workbench_settings_is_an_error() {
        assert!(parse_workbench_settings("{ \"workbench.colorTheme\": ").is_err());
    }

    #[test]
    fn parse_settings_json_reads_jsonc_and_returns_null_when_broken() {
        let v = parse_settings_json(r#"{ // comment
 "rust-analyzer.server.path": "ra.exe", }"#);
        assert_eq!(v["rust-analyzer.server.path"], "ra.exe");
        assert_eq!(parse_settings_json("{ broken"), Value::Null);
    }

    #[test]
    fn suggest_settings_default_and_parse() {
        let def = SuggestSettings::default();
        assert_eq!(suggest_settings_from_json(&serde_json::json!({})), def);
        assert_eq!((def.quick_other, def.quick_comments, def.quick_strings, def.quick_delay_ms, def.accept_on_enter), (true, false, false, 10, true));

        let custom = suggest_settings_from_json(&serde_json::json!({
            "editor.quickSuggestions": {"strings": "inline", "other": "off"},
            "editor.quickSuggestionsDelay": 0,
            "editor.acceptSuggestionOnEnter": "off",
        }));
        assert_eq!(custom, SuggestSettings { quick_other: false, quick_comments: false, quick_strings: true, quick_delay_ms: 0, accept_on_enter: false });
        assert!(!suggest_settings_from_json(&serde_json::json!({"editor.quickSuggestions": false})).quick_other);
        assert_eq!(suggest_settings_from_json(&serde_json::json!({"editor.quickSuggestionsDelay": "slow"})), def);
    }

    #[test]
    fn format_settings_default_and_parse() {
        let def = parse_format_settings("{}").unwrap();
        assert_eq!(def, FormatSettings { format_on_save: false, participants_timeout_ms: 60_000 });

        let custom = parse_format_settings(
            r#"{ "editor.formatOnSave": true, "files.participants.timeout": 200 }"#,
        )
        .unwrap();
        assert_eq!(custom, FormatSettings { format_on_save: true, participants_timeout_ms: 200 });

        let wrong = parse_format_settings(
            r#"{ "editor.formatOnSave": "yes", "files.participants.timeout": -5 }"#,
        )
        .unwrap();
        assert_eq!(wrong, FormatSettings::default());
    }

    #[test]
    fn semantic_highlighting_settings_default_and_parse() {
        let def = SemanticHighlightingSettings::default();
        assert_eq!(def.enabled, SemanticHighlightingMode::ConfiguredByTheme);
        assert_eq!(semantic_highlighting_settings_from_json(&serde_json::json!({})), def);
        assert_eq!(
            semantic_highlighting_settings_from_json(&serde_json::json!({"editor.semanticHighlighting.enabled": true})).enabled,
            SemanticHighlightingMode::True
        );
        assert_eq!(
            semantic_highlighting_settings_from_json(&serde_json::json!({"editor.semanticHighlighting.enabled": false})).enabled,
            SemanticHighlightingMode::False
        );
        assert_eq!(
            semantic_highlighting_settings_from_json(&serde_json::json!({"editor.semanticHighlighting.enabled": "configuredByTheme"})).enabled,
            SemanticHighlightingMode::ConfiguredByTheme
        );
        assert_eq!(
            semantic_highlighting_settings_from_json(&serde_json::json!({"editor.semanticHighlighting.enabled": 42})),
            def
        );
    }

    #[test]
    fn find_settings_default_and_parse() {
        let def = FindSettings::default();
        assert_eq!(def.word_separators.chars().count(), 31);
        assert!(def.word_separators.starts_with('`'));
        assert_eq!(find_settings_from_json(&serde_json::json!({})), def);

        let custom = find_settings_from_json(&serde_json::json!({
            "editor.find.seedSearchStringFromSelection": "never",
            "editor.find.loop": false,
            "editor.wordSeparators": ".,",
        }));
        assert_eq!(
            custom,
            FindSettings {
                seed_from_selection: SeedSearchStringFromSelection::Never,
                loop_search: false,
                word_separators: ".,".into(),
            }
        );
        assert_eq!(
            find_settings_from_json(&serde_json::json!({
                "editor.find.seedSearchStringFromSelection": "selection",
            }))
            .seed_from_selection,
            SeedSearchStringFromSelection::Selection
        );
        assert_eq!(
            find_settings_from_json(&serde_json::json!({
                "editor.find.seedSearchStringFromSelection": 123,
                "editor.find.loop": "yes",
                "editor.wordSeparators": false,
            })),
            def
        );
    }

    #[test]
    fn search_settings_default_and_parse() {
        let def = SearchSettings::default();
        assert_eq!((def.use_ignore_files, def.max_results, def.search_on_type, def.search_on_type_debounce, def.smart_case), (true, 20_000, true, 300, false));
        let empty = search_settings_from_json(&serde_json::json!({}));
        assert_eq!((empty.use_ignore_files, empty.max_results, empty.search_on_type, empty.search_on_type_debounce, empty.smart_case), (true, 20_000, true, 300, false));
        assert_eq!(empty.default_excludes.len(), def.default_excludes.len());

        let custom = search_settings_from_json(&serde_json::json!({
            "search.useIgnoreFiles": false,
            "search.maxResults": 500,
            "search.searchOnType": false,
            "search.searchOnTypeDebouncePeriod": 150,
            "search.smartCase": true,
        }));
        assert_eq!((custom.use_ignore_files, custom.max_results, custom.search_on_type, custom.search_on_type_debounce, custom.smart_case), (false, 500, false, 150, true));
    }

    #[test]
    fn search_on_type_debounce_period_key() {
        let s = search_settings_from_json(&serde_json::json!({"search.searchOnTypeDebouncePeriod": 500}));
        assert_eq!(s.search_on_type_debounce, 500);
    }

    #[test]
    fn settings_defaults() {
        let def = parse_terminal_settings("{}").unwrap();
        assert_eq!(def, TerminalSettings::default());
        assert_eq!(def.font_family, None);
        assert_eq!(def.font_size, 14.0);
        assert_eq!(def.line_height, 1.0);
        assert_eq!(def.cursor_style, CursorStyle::Block);
        assert!(!def.cursor_blinking);
        assert_eq!(def.scrollback, 1000);
        assert!(!def.copy_on_selection);
        assert_eq!(def.right_click, RightClick::CopyPaste);
        assert_eq!(def.word_separators, DEFAULT_TERMINAL_WORD_SEPARATORS);
        assert_eq!(def.default_profile, None);
        assert_eq!(def.profiles, None);
        assert_eq!(def.cwd, None);
        assert!(def.commands_to_skip_shell.is_empty());

        let custom = parse_terminal_settings(r#"{"terminal.integrated.fontSize": 16}"#).unwrap();
        assert_eq!(custom.font_size, 16.0);
    }

    #[test]
    fn terminal_suggest_and_initial_hint_settings_default_and_parse() {
        let def = parse_terminal_settings("{}").unwrap();
        assert!(def.initial_hint);
        assert!(!def.send_keybindings_to_shell);
        assert!(def.suggest.enabled);
        assert_eq!(
            def.suggest.quick_suggestions,
            TerminalQuickSuggestions { commands: false, arguments: false, unknown: false }
        );
        assert!(!def.suggest.suggest_on_trigger_characters);
        assert_eq!(def.suggest.run_on_enter, TerminalRunOnEnter::Never);
        assert_eq!(def.suggest.selection_mode, TerminalSelectionMode::Partial);
        assert!(def.suggest.show_status_bar);
        assert_eq!(def.suggest.cd_path, TerminalCdPath::Absolute);
        assert_eq!(def.suggest.inline_suggestion, TerminalInlineSuggestion::AlwaysOnTop);
        assert!(def.suggest.up_arrow_navigates_history);
        assert!(!def.suggest.insert_trailing_space);
        assert!(def.suggest.windows_executable_extensions.is_empty());
        assert!(def.suggest.providers.is_empty());

        let custom = parse_terminal_settings(
            r#"{
                "terminal.integrated.initialHint": false,
                "terminal.integrated.sendKeybindingsToShell": true,
                "terminal.integrated.suggest.enabled": false,
                "terminal.integrated.suggest.quickSuggestions": { "commands": "on", "arguments": "on", "unknown": "on" },
                "terminal.integrated.suggest.suggestOnTriggerCharacters": true,
                "terminal.integrated.suggest.runOnEnter": "exactMatchIgnoreExtension",
                "terminal.integrated.suggest.selectionMode": "always",
                "terminal.integrated.suggest.showStatusBar": false,
                "terminal.integrated.suggest.cdPath": "relative",
                "terminal.integrated.suggest.inlineSuggestion": "off",
                "terminal.integrated.suggest.upArrowNavigatesHistory": false,
                "terminal.integrated.suggest.insertTrailingSpace": true,
                "terminal.integrated.suggest.windowsExecutableExtensions": { "exe": false, "custom": true },
                "terminal.integrated.suggest.providers": { "lsp": false, "vscode.terminal-suggest": true }
            }"#,
        )
        .unwrap();
        assert!(!custom.initial_hint);
        assert!(custom.send_keybindings_to_shell);
        assert!(!custom.suggest.enabled);
        assert_eq!(
            custom.suggest.quick_suggestions,
            TerminalQuickSuggestions { commands: true, arguments: true, unknown: true }
        );
        assert!(custom.suggest.suggest_on_trigger_characters);
        assert_eq!(custom.suggest.run_on_enter, TerminalRunOnEnter::ExactMatchIgnoreExtension);
        assert_eq!(custom.suggest.selection_mode, TerminalSelectionMode::Always);
        assert!(!custom.suggest.show_status_bar);
        assert_eq!(custom.suggest.cd_path, TerminalCdPath::Relative);
        assert_eq!(custom.suggest.inline_suggestion, TerminalInlineSuggestion::Off);
        assert!(!custom.suggest.up_arrow_navigates_history);
        assert!(custom.suggest.insert_trailing_space);
        assert_eq!(custom.suggest.windows_executable_extensions.get("exe"), Some(&false));
        assert_eq!(custom.suggest.windows_executable_extensions.get("custom"), Some(&true));
        assert_eq!(custom.suggest.providers.get("lsp"), Some(&false));

        // Legacy boolean normalization (`terminalSuggestConfiguration.ts:74-81`).
        let legacy_on = parse_terminal_settings(r#"{"terminal.integrated.suggest.quickSuggestions": true}"#).unwrap();
        assert_eq!(
            legacy_on.suggest.quick_suggestions,
            TerminalQuickSuggestions { commands: true, arguments: true, unknown: false }
        );
        let legacy_off = parse_terminal_settings(r#"{"terminal.integrated.suggest.quickSuggestions": false}"#).unwrap();
        assert_eq!(
            legacy_off.suggest.quick_suggestions,
            TerminalQuickSuggestions { commands: false, arguments: false, unknown: false }
        );
    }
}
