//! Terminal suggest completion model, PTY acceptance encoder, widget layout/rendering, and initial hint.
//! Behaviour and constants match Code-OSS 1.143.1 (`terminalCompletionModel.ts`, `terminalSuggestAddon.ts`,
//! `simpleSuggestWidget.ts`, `simpleSuggestWidgetDetails.ts`, `terminal.initialHint.contribution.ts`).

use super::element::SCROLLBAR_WIDTH;
use super::view::{TerminalEvent, TerminalView};
use crate::colors::{color, color_or};
use crate::editor_view::EditorFont;
use crate::file_icons;
use crate::find_widget::tooltip;
use crate::icons::icon;
use crate::keybindings_editor::render_keybinding_chips;
use crate::markdown;
use crate::scale::ui_scale;
use crate::settings::{TerminalRunOnEnter, TerminalSelectionMode};
use crate::suggest::highlight_spans;
use edoctsur_editor::fuzzy::fuzzy_score;
use edoctsur_terminal::completions::{Completion, CompletionKind};
use gpui::{
    AnyElement, App, Context, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, StatefulInteractiveElement, Styled, StyledText, TextRun, Window,
    div, prelude::*, px,
};
use std::cmp::Ordering;

/// Code-OSS `simpleSuggestWidget.ts:890-891`, `suggest.css:31`.
pub(crate) const WIDGET_WIDTH: f32 = 430.0;
pub(crate) const MAX_VISIBLE_ROWS: usize = 12;
/// Code-OSS `suggest.css:16,35,57`.
pub(crate) const WIDGET_BORDER: f32 = 1.0;
pub(crate) const WIDGET_RADIUS: f32 = 3.0;
pub(crate) const ROW_PAD_RIGHT: f32 = 10.0;
pub(crate) const ICON_SIZE: f32 = 16.0;
pub(crate) const ICON_GAP: f32 = 4.0;
pub(crate) const DETAIL_SCALE: f32 = 0.85;
pub(crate) const STATUS_BAR_SCALE: f32 = 0.80;
/// Code-OSS `simpleSuggestWidgetDetails.ts:53,402-459`.
pub(crate) const DETAILS_WIDTH: f32 = 330.0;
pub(crate) const DETAILS_FONT_SIZE: f32 = 13.0;
pub(crate) const VERTICAL_PADDING: f32 = 22.0;
/// Code-OSS `src/vs/editor/common/config/fontInfo.ts:14` (Windows `GOLDEN_LINE_HEIGHT_RATIO`).
pub(crate) const GOLDEN_LINE_HEIGHT_RATIO: f32 = 1.35;
/// Code-OSS `simpleSuggestWidget.ts:440-450` (delay before showing `"Loading..."`).
pub(crate) const LOADING_DELAY_MS: u64 = 250;
/// Code-OSS `terminalInitialHint.css:19-35`.
pub(crate) const INITIAL_HINT_COMPACT_MAX_WIDTH: f32 = 500.0;
pub(crate) const INITIAL_HINT_HIDDEN_MAX_WIDTH: f32 = 240.0;

/// Code-OSS `terminalSuggestAddon.ts:749-756`, `simpleSuggestWidget.ts`.
pub(crate) fn widget_row_height(font_size: f32, line_height: f32) -> f32 {
    let lh = (line_height * font_size).round().max(GOLDEN_LINE_HEIGHT_RATIO * font_size);
    lh.clamp(8.0, 1000.0)
}

/// Codicon name and theme color keys `(codicon, primary_key, fallback_key)` for `CompletionKind`.
/// Source: Code-OSS `terminalSuggestAddon.ts:111-131`, `terminalSymbolIcons.ts:13-57`.
pub(crate) fn kind_icon(kind: CompletionKind) -> (&'static str, &'static str, &'static str) {
    match kind {
        CompletionKind::File => ("symbol-file", "terminalSymbolIcon.fileForeground", "symbolIcon.fileForeground"),
        CompletionKind::Folder => ("symbol-folder", "terminalSymbolIcon.folderForeground", "symbolIcon.folderForeground"),
        CompletionKind::Method => ("symbol-method", "terminalSymbolIcon.methodForeground", "symbolIcon.methodForeground"),
        CompletionKind::Alias => ("symbol-method", "terminalSymbolIcon.aliasForeground", "symbolIcon.methodForeground"),
        CompletionKind::Argument => ("symbol-variable", "terminalSymbolIcon.argumentForeground", "symbolIcon.variableForeground"),
        CompletionKind::Option => ("symbol-enum", "terminalSymbolIcon.optionForeground", "symbolIcon.enumeratorForeground"),
        CompletionKind::OptionValue => ("symbol-enum-member", "terminalSymbolIcon.optionValueForeground", "symbolIcon.enumeratorMemberForeground"),
        CompletionKind::Flag => ("flag", "terminalSymbolIcon.flagForeground", "symbolIcon.enumeratorForeground"),
        CompletionKind::SymbolicLinkFile => ("file-symlink-file", "terminalSymbolIcon.symbolicLinkFileForeground", "symbolIcon.fileForeground"),
        CompletionKind::SymbolicLinkFolder => ("file-symlink-directory", "terminalSymbolIcon.symbolicLinkFolderForeground", "symbolIcon.folderForeground"),
        CompletionKind::Commit => ("git-commit", "terminalSymbolIcon.commitForeground", "symbolIcon.fileForeground"),
        CompletionKind::Branch => ("git-branch", "terminalSymbolIcon.branchForeground", "symbolIcon.fileForeground"),
        CompletionKind::Tag => ("tag", "terminalSymbolIcon.tagForeground", "symbolIcon.fileForeground"),
        CompletionKind::Stash => ("git-stash", "terminalSymbolIcon.stashForeground", "symbolIcon.fileForeground"),
        CompletionKind::Remote => ("remote", "terminalSymbolIcon.remoteForeground", "symbolIcon.fileForeground"),
        CompletionKind::PullRequest => ("git-pull-request", "terminalSymbolIcon.pullRequestForeground", "symbolIcon.fileForeground"),
        CompletionKind::PullRequestDone => ("git-pull-request-done", "terminalSymbolIcon.pullRequestDoneForeground", "symbolIcon.fileForeground"),
        CompletionKind::InlineSuggestion | CompletionKind::InlineSuggestionAlwaysOnTop => {
            ("star", "terminalSymbolIcon.inlineSuggestionForeground", "editorSuggestWidget.foreground")
        }
    }
}

/// Extracts the filename/folder name used to look up a file icon theme glyph.
/// Mirrors `simpleSuggestWidgetRenderer.ts:148-163` (checks `label` and falls back to `detail`
/// when `label` is bash-escaped or a relative alias like `.` / `..` / `~`).
fn completion_icon_name(completion: &Completion) -> &str {
    fn base(s: &str) -> &str {
        let trimmed = s.trim_end_matches(['/', '\\']);
        trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed)
    }

    let label_has_bash_escape = completion.label.contains('/') && completion.label.contains('\\');
    if completion.kind == CompletionKind::File
        && label_has_bash_escape
        && let Some(detail) = completion.detail.as_deref()
        && !detail.contains(" -> ")
    {
        let b = base(detail);
        if !b.is_empty() {
            return b;
        }
    }

    let b = base(&completion.label);
    if matches!(b, "" | "." | ".." | "~")
        && let Some(detail) = completion.detail.as_deref()
        && !detail.contains(" -> ")
    {
        let db = base(detail);
        if !db.is_empty() {
            return db;
        }
    }
    b
}

/// Renders the icon for a terminal completion item, using the active file icon theme for
/// `File` / `Folder` items (when the theme supplies them) and kind codicons otherwise.
/// Matches `simpleSuggestWidgetRenderer.ts:148-169` and `terminalSuggestAddon.ts:111-153,361-371`.
fn render_completion_icon(
    completion: &Completion,
    icon_color: Hsla,
    scale: f32,
    cx: &App,
) -> AnyElement {
    match completion.kind {
        CompletionKind::File => {
            if let Some(el) = file_icons::file_icon(cx, completion_icon_name(completion), icon_color)
            {
                return el;
            }
        }
        CompletionKind::Folder => {
            if let Some(el) =
                file_icons::folder_icon(cx, completion_icon_name(completion), false, icon_color)
            {
                return el;
            }
        }
        _ => {}
    }
    let (glyph, _, _) = kind_icon(completion.kind);
    icon(glyph, ICON_SIZE * scale, icon_color).into_any_element()
}

/// One completion item with its fuzzy score and highlight offsets.
#[derive(Clone, Debug)]
pub(crate) struct ScoredCompletion {
    pub completion: Completion,
    pub score: i32,
    pub matches: Vec<u32>,
    pub punctuation_penalty: u8,
}

/// Code-OSS `terminalCompletionItem.ts:154-172,213-219`.
/// For `File` items, strips from the last `.` (when index > 0) before testing punctuation, so
/// extensionless dotfiles like `./.849C...` or `./.bash_history` reduce to `./` and get penalized.
fn compute_punctuation_penalty(label: &str, kind: CompletionKind) -> u8 {
    let label_low = label.to_ascii_lowercase();
    let label_exclude_ext = if kind == CompletionKind::File {
        match label_low.rfind('.') {
            Some(ext_idx) if ext_idx > 0 => &label_low[..ext_idx],
            _ => label_low.as_str(),
        }
    } else {
        label_low.as_str()
    };
    let trimmed = label_exclude_ext.trim_end_matches(['/', '\\']);
    let basename = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let all_punct = !label_exclude_ext.is_empty()
        && label_exclude_ext.chars().all(|c| {
            matches!(
                c,
                '[' | ']'
                    | '{'
                    | '}'
                    | '('
                    | ')'
                    | '.'
                    | ','
                    | ';'
                    | ':'
                    | '!'
                    | '?'
                    | '/'
                    | '\\'
                    | '-'
                    | '_'
                    | '@'
                    | '#'
                    | '~'
                    | '*'
                    | '%'
                    | '^'
                    | '='
                    | '$'
            )
        });
    if basename.starts_with('_') || all_punct { 1 } else { 0 }
}

/// Code-OSS `terminalCompletionModel.ts:110-145`: Windows executable extension priority.
fn exe_extension_priority(ext: &str) -> i32 {
    match ext.to_ascii_lowercase().as_str() {
        "ps1" => 9,
        "exe" => 8,
        "bat" | "cmd" => 7,
        "msi" | "com" => 6,
        "sh" | "bash" => -5,
        _ => 0,
    }
}

fn split_basename_ext(label: &str) -> (&str, &str) {
    let trimmed = label.trim_end_matches(['/', '\\']);
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    match base.rfind('.') {
        Some(dot) if dot > 0 => (&base[..dot], &base[dot + 1..]),
        _ => (base, ""),
    }
}

fn folder_depth(label: &str) -> usize {
    let trimmed = label.trim_end_matches(['/', '\\']);
    trimmed.chars().filter(|&c| c == '/' || c == '\\').count()
}

fn kind_precedence(kind: CompletionKind) -> u8 {
    match kind {
        CompletionKind::Method | CompletionKind::Alias => 0,
        CompletionKind::Argument => 1,
        CompletionKind::File
        | CompletionKind::Folder
        | CompletionKind::SymbolicLinkFile
        | CompletionKind::SymbolicLinkFolder => 3,
        _ => 2,
    }
}

fn cmp_ignore_punctuation(a: &str, b: &str) -> Ordering {
    let mut ia = a.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase);
    let mut ib = b.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase);
    loop {
        match (ia.next(), ib.next()) {
            (Some(ca), Some(cb)) => {
                let ord = ca.cmp(&cb);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (None, None) => return a.cmp(b),
        }
    }
}

/// Code-OSS `compareCompletionsFn` (`terminalCompletionModel.ts:21-201`).
fn compare_completions(a: &ScoredCompletion, b: &ScoredCompletion, leading: &str) -> Ordering {
    // 1. InlineSuggestionAlwaysOnTop first.
    let a_top = a.completion.kind == CompletionKind::InlineSuggestionAlwaysOnTop;
    let b_top = b.completion.kind == CompletionKind::InlineSuggestionAlwaysOnTop;
    if a_top != b_top {
        return b_top.cmp(&a_top);
    }

    // 2. Higher fuzzy score first.
    let score_ord = b.score.cmp(&a.score);
    if score_ord != Ordering::Equal {
        return score_ord;
    }

    // 3. InlineSuggestion next.
    let a_inline = a.completion.kind == CompletionKind::InlineSuggestion;
    let b_inline = b.completion.kind == CompletionKind::InlineSuggestion;
    if a_inline != b_inline {
        return b_inline.cmp(&a_inline);
    }

    // 4. Punctuation penalty (0 before 1).
    let punct_ord = a.punctuation_penalty.cmp(&b.punctuation_penalty);
    if punct_ord != Ordering::Equal {
        return punct_ord;
    }

    // 5. Command-position files/executables: basename -> shorter basename -> exe ext priority -> shorter ext.
    let is_cmd_pos = !leading.trim_start().contains(' ');
    if is_cmd_pos {
        let is_file_like = |k: CompletionKind| matches!(k, CompletionKind::File | CompletionKind::Method);
        if is_file_like(a.completion.kind) && is_file_like(b.completion.kind) {
            let (a_base, a_ext) = split_basename_ext(&a.completion.label);
            let (b_base, b_ext) = split_basename_ext(&b.completion.label);
            if !a_ext.is_empty() && !b_ext.is_empty() && a_base.eq_ignore_ascii_case(b_base) {
                let len_ord = a_base.len().cmp(&b_base.len());
                if len_ord != Ordering::Equal {
                    return len_ord;
                }
                let ext_ord = exe_extension_priority(b_ext).cmp(&exe_extension_priority(a_ext));
                if ext_ord != Ordering::Equal {
                    return ext_ord;
                }
                let ext_len_ord = a_ext.len().cmp(&b_ext.len());
                if ext_len_ord != Ordering::Equal {
                    return ext_len_ord;
                }
            }
        }
    }

    // 6. `git` Argument items: `main` and `master` boosted first.
    if leading.trim_start().starts_with("git ")
        && a.completion.kind == CompletionKind::Argument
        && b.completion.kind == CompletionKind::Argument
    {
        let rank = |l: &str| match l {
            "main" => 0u8,
            "master" => 1u8,
            _ => 2u8,
        };
        let git_ord = rank(&a.completion.label).cmp(&rank(&b.completion.label));
        if git_ord != Ordering::Equal {
            return git_ord;
        }
    }

    // 7. Method items: documentation (+2) / detail (+1) boosted.
    if a.completion.kind == CompletionKind::Method && b.completion.kind == CompletionKind::Method {
        let bonus = |c: &Completion| {
            let doc = if c.documentation.as_deref().is_some_and(|d| !d.is_empty()) { 2u8 } else { 0 };
            let det = if c.detail.as_deref().is_some_and(|d| !d.is_empty()) { 1u8 } else { 0 };
            doc + det
        };
        let bonus_ord = bonus(&b.completion).cmp(&bonus(&a.completion));
        if bonus_ord != Ordering::Equal {
            return bonus_ord;
        }
    }

    // 8. Folder items: shallower path depth first, shorter prefix first
    // (`terminalCompletionModel.ts:107-124`).
    let is_folder = |k: CompletionKind| matches!(k, CompletionKind::Folder | CompletionKind::SymbolicLinkFolder);
    if is_folder(a.completion.kind) && is_folder(b.completion.kind) {
        let a_norm = a.completion.label.trim_end_matches(['/', '\\']).replace('\\', "/").to_ascii_lowercase();
        let b_norm = b.completion.label.trim_end_matches(['/', '\\']).replace('\\', "/").to_ascii_lowercase();
        let depth_ord = folder_depth(&a_norm).cmp(&folder_depth(&b_norm));
        if depth_ord != Ordering::Equal {
            return depth_ord;
        }
        if b_norm.starts_with(&a_norm) && a_norm.len() < b_norm.len() {
            return Ordering::Less;
        }
        if a_norm.starts_with(&b_norm) && b_norm.len() < a_norm.len() {
            return Ordering::Greater;
        }
    }

    // 9. Kind precedence: Method/Alias > Argument > others > Resources last.
    let kind_ord = kind_precedence(a.completion.kind).cmp(&kind_precedence(b.completion.kind));
    if kind_ord != Ordering::Equal {
        return kind_ord;
    }

    // 10. Alphabetical ignoring punctuation.
    cmp_ignore_punctuation(&a.completion.label, &b.completion.label)
}

/// Filtered and ranked terminal completions with widget navigation state.
#[derive(Clone, Debug)]
pub(crate) struct TerminalCompletionModel {
    pub items: Vec<ScoredCompletion>,
    pub shown: Vec<usize>,
    pub focus: Option<usize>,
    pub scroll: usize,
    pub has_navigated: bool,
    pub partial_selection: bool,
    pub explicitly_invoked: bool,
    pub details: bool,
    pub details_focused: bool,
    pub is_filtering_directories: bool,
    /// Prompt prefix length (in chars) when the widget was opened.
    pub initial_prefix_len: usize,
    pub leading_line_content: String,
}

impl TerminalCompletionModel {
    pub(crate) fn new(
        completions: Vec<Completion>,
        prefix: &str,
        explicitly_invoked: bool,
        selection_mode: TerminalSelectionMode,
        details: bool,
    ) -> Self {
        let is_filtering_directories = completions
            .iter()
            .any(|c| matches!(c.kind, CompletionKind::Folder | CompletionKind::SymbolicLinkFolder));
        let items: Vec<ScoredCompletion> = completions
            .into_iter()
            .map(|c| {
                let punctuation_penalty = compute_punctuation_penalty(&c.label, c.kind);
                ScoredCompletion { completion: c, score: 0, matches: Vec::new(), punctuation_penalty }
            })
            .collect();
        let partial_selection = !explicitly_invoked && selection_mode == TerminalSelectionMode::Partial;
        let mut model = Self {
            items,
            shown: Vec::new(),
            focus: None,
            scroll: 0,
            has_navigated: false,
            partial_selection,
            explicitly_invoked,
            details,
            details_focused: false,
            is_filtering_directories,
            initial_prefix_len: prefix.chars().count(),
            leading_line_content: prefix.to_string(),
        };
        model.refilter(prefix, selection_mode);
        model
    }

    /// Filters items against `prefix` using `fuzzy_score(..., true)` and sorts via `compare_completions`.
    pub(crate) fn refilter(&mut self, prefix: &str, selection_mode: TerminalSelectionMode) {
        self.leading_line_content = prefix.to_string();
        let prefix_chars: Vec<char> = prefix.chars().collect();
        let cursor_chars = prefix_chars.len();
        let mut kept = Vec::new();
        for (i, item) in self.items.iter_mut().enumerate() {
            let start = item.completion.replacement_start;
            if cursor_chars < start {
                continue;
            }
            let mut typed: String = prefix_chars[start..cursor_chars].iter().collect();
            let mut target = item.completion.label.clone();
            if self.is_filtering_directories {
                typed = typed.replace('\\', "/");
                target = target.replace('\\', "/");
            }
            item.matches.clear();
            item.score = 0;
            if !typed.is_empty() {
                // Code-OSS `simpleCompletionModel.ts`: `firstMatchCanBeWeak: true`.
                let Some((score, matches)) = fuzzy_score(&typed, &target, true) else {
                    continue;
                };
                item.score = score;
                item.matches = matches;
            }
            kept.push(i);
        }
        let items = &self.items;
        let leading = &self.leading_line_content;
        kept.sort_by(|&a, &b| compare_completions(&items[a], &items[b], leading));
        self.shown = kept;
        self.scroll = 0;
        self.focus = if self.shown.is_empty()
            || (!self.explicitly_invoked && !self.has_navigated && selection_mode == TerminalSelectionMode::Never)
        {
            None
        } else {
            Some(0)
        };
    }

    pub(crate) fn focused(&self) -> Option<&ScoredCompletion> {
        self.focus.and_then(|f| self.shown.get(f)).map(|&i| &self.items[i])
    }

    pub(crate) fn is_first_focused(&self) -> bool {
        self.focus == Some(0)
    }

    pub(crate) fn move_focus(&mut self, to: usize) {
        if self.shown.is_empty() {
            self.focus = None;
            return;
        }
        let clamped = to.min(self.shown.len() - 1);
        self.focus = Some(clamped);
        self.partial_selection = false;
        self.has_navigated = true;
        if clamped < self.scroll {
            self.scroll = clamped;
        } else if clamped >= self.scroll + MAX_VISIBLE_ROWS {
            self.scroll = clamped + 1 - MAX_VISIBLE_ROWS;
        }
    }

    pub(crate) fn select_next(&mut self) {
        if self.shown.is_empty() {
            return;
        }
        let next = match self.focus {
            None => 0,
            Some(f) => (f + 1) % self.shown.len(),
        };
        self.move_focus(next);
    }

    pub(crate) fn select_prev(&mut self) {
        if self.shown.is_empty() {
            return;
        }
        let prev = match self.focus {
            None => self.shown.len() - 1,
            Some(f) => (f + self.shown.len() - 1) % self.shown.len(),
        };
        self.move_focus(prev);
    }

    pub(crate) fn select_next_page(&mut self) {
        if self.shown.is_empty() {
            return;
        }
        let cur = self.focus.unwrap_or(0);
        self.move_focus((cur + MAX_VISIBLE_ROWS - 1).min(self.shown.len() - 1));
    }

    pub(crate) fn select_prev_page(&mut self) {
        if self.shown.is_empty() {
            return;
        }
        let cur = self.focus.unwrap_or(0);
        self.move_focus(cur.saturating_sub(MAX_VISIBLE_ROWS - 1));
    }
}

/// Computes the exact PTY byte sequence to accept `completion` on `prompt_value` at char index `cursor_index`.
/// Source: Code-OSS `terminalSuggestAddon.ts:939-1043`.
pub(crate) fn acceptance_bytes(
    completion: &Completion,
    prompt_value: &str,
    cursor_index: usize,
    respect_run_on_enter: bool,
    run_on_enter_mode: TerminalRunOnEnter,
    insert_trailing_space: bool,
) -> Vec<u8> {
    let chars: Vec<char> = prompt_value.chars().collect();
    let cursor = cursor_index.min(chars.len());
    let start = completion.replacement_start.min(cursor);
    let replacement_text: String = chars[start..cursor].iter().collect();
    let prefix: String = chars[..cursor].iter().collect();
    let suffix: String = chars[cursor..].iter().collect();

    // Right side of replacement text in the same word (`terminalSuggestAddon.ts:961-972`).
    let right_side_len = if chars.len() > cursor + 1 && chars[cursor] != ' ' {
        chars[cursor..]
            .iter()
            .position(|&c| c == ' ')
            .unwrap_or(chars.len() - cursor)
    } else {
        0
    };

    // Escape spaces in folder paths (`terminalSuggestAddon.ts:980-983`).
    let completion_text = if matches!(completion.kind, CompletionKind::Folder | CompletionKind::SymbolicLinkFolder)
        && completion.label.contains(' ')
    {
        completion.label.replace(' ', "\\ ")
    } else {
        completion.label.clone()
    };

    let run_on_enter = if respect_run_on_enter {
        match run_on_enter_mode {
            TerminalRunOnEnter::Never => false,
            TerminalRunOnEnter::Always => true,
            TerminalRunOnEnter::ExactMatch => replacement_text.eq_ignore_ascii_case(&completion_text),
            TerminalRunOnEnter::ExactMatchIgnoreExtension => {
                if replacement_text.eq_ignore_ascii_case(&completion_text) {
                    true
                } else if matches!(completion.kind, CompletionKind::File | CompletionKind::Method) {
                    let stripped = match completion_text.rfind('.') {
                        Some(dot) if dot > 0 => &completion_text[..dot],
                        _ => &completion_text,
                    };
                    replacement_text.eq_ignore_ascii_case(stripped)
                } else {
                    false
                }
            }
        }
    } else {
        false
    };

    let repl_chars: Vec<char> = replacement_text.chars().collect();
    let comp_chars: Vec<char> = completion_text.chars().collect();
    let common_prefix_len = repl_chars
        .iter()
        .zip(comp_chars.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let common_prefix: String = comp_chars[..common_prefix_len].iter().collect();
    let completion_suffix: String = comp_chars[common_prefix_len..].iter().collect();

    let mut out = String::new();
    // Suffix-match fast path (`terminalSuggestAddon.ts:1009-1011`).
    if !suffix.is_empty() && prefix.ends_with(&common_prefix) && suffix.starts_with(&completion_suffix) {
        for _ in 0..(comp_chars.len() - common_prefix_len) {
            out.push_str("\x1bOC");
        }
    } else {
        // Backspace (DEL) for mismatched tail before cursor.
        for _ in 0..(repl_chars.len() - common_prefix_len) {
            out.push('\x7F');
        }
        // Delete key for remainder of word after cursor.
        for _ in 0..right_side_len {
            out.push_str("\x1b[3~");
        }
        out.push_str(&completion_suffix);
        if run_on_enter {
            out.push('\r');
        }
    }

    // Trailing space if enabled and not a folder (`terminalSuggestAddon.ts:1033-1037`).
    if insert_trailing_space
        && !matches!(completion.kind, CompletionKind::Folder | CompletionKind::SymbolicLinkFolder)
    {
        out.push(' ');
    }

    out.into_bytes()
}

/// Placement of the details pane relative to the suggest list (`simpleSuggestWidgetDetails.ts:450-459`).
/// Preference order for terminal: East -> South -> North (West is prevented by `terminalSuggestAddon.ts:818`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DetailsPlacement {
    East,
    South,
    North,
}

/// Computes widget `(left, top)` relative to the terminal container, flipping above/left when needed.
/// Source: Code-OSS `simpleSuggestWidget.ts:775-829`.
pub(crate) fn widget_position(
    cursor_left: f32,
    cursor_top: f32,
    cursor_h: f32,
    widget_w: f32,
    widget_h: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32) {
    let max_below = (viewport_h - (cursor_top + cursor_h) - VERTICAL_PADDING).max(0.0);
    let max_above = (cursor_top - VERTICAL_PADDING).max(0.0);
    let top = if widget_h > max_below && max_above > max_below {
        (cursor_top - widget_h).max(0.0)
    } else {
        cursor_top + cursor_h
    };
    let left = if cursor_left + widget_w > viewport_w {
        (cursor_left - widget_w).max(0.0)
    } else {
        cursor_left.max(0.0)
    };
    (left, top)
}

/// Chooses East, South, or North placement for the details pane (never West).
/// The detail text cut to fit `avail` px with a trailing "…", as CSS `text-overflow: ellipsis` on `.details-label`
/// (`suggest.css`); None when not even the ellipsis fits. The suggest font is monospace, so each char is `char_w` wide.
/// shortcut: counts chars, not display width, so wide CJK chars overflow; gpui's own truncation did not apply here
/// (its text measure sees no definite width inside the row), switch to it when that works.
pub(crate) fn fit_detail(detail: &str, avail: f32, char_w: f32) -> Option<String> {
    if char_w <= 0.0 {
        return Some(detail.to_string());
    }
    let max = (avail / char_w).floor().max(0.0) as usize;
    let n = detail.chars().count();
    if n <= max {
        Some(detail.to_string())
    } else if max >= 2 {
        Some(detail.chars().take(max - 1).chain(std::iter::once('…')).collect())
    } else {
        None
    }
}

/// Source: Code-OSS `terminalSuggestAddon.ts:818`, `simpleSuggestWidgetDetails.ts:450-459`.
pub(crate) fn details_placement(
    widget_pos: (f32, f32),
    widget_size: (f32, f32),
    details_size: (f32, f32),
    viewport: (f32, f32),
) -> DetailsPlacement {
    if widget_pos.0 + widget_size.0 + details_size.0 <= viewport.0 {
        DetailsPlacement::East
    } else if widget_pos.1 + widget_size.1 + details_size.1 <= viewport.1 {
        DetailsPlacement::South
    } else {
        DetailsPlacement::North
    }
}

/// Current visual state of the terminal suggest widget.
#[derive(Default)]
pub(crate) enum SuggestWidgetState {
    #[default]
    Hidden,
    Loading,
    Empty,
    Open(TerminalCompletionModel),
}

impl SuggestWidgetState {
    pub(crate) fn is_visible(&self) -> bool {
        !matches!(self, Self::Hidden)
    }

    pub(crate) fn model(&self) -> Option<&TerminalCompletionModel> {
        match self {
            Self::Open(m) => Some(m),
            _ => None,
        }
    }

    pub(crate) fn model_mut(&mut self) -> Option<&mut TerminalCompletionModel> {
        match self {
            Self::Open(m) => Some(m),
            _ => None,
        }
    }
}

impl TerminalView {
    /// Initial hint overlay anchored at `cursorX + 1` (`terminal.initialHint.contribution.ts:38-402`).
    pub(super) fn render_initial_hint(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = &self.settings;
        if !s.initial_hint || !s.suggest.enabled || s.send_keybindings_to_shell || !s.shell_integration_enabled {
            return None;
        }
        if self.initial_hint_dismissed || self.suggest.is_visible() {
            return None;
        }
        let screen = &self.instance.screen;
        if screen.modes().alt_screen {
            return None;
        }
        let cd = screen.command_detection();
        if !cd.seen_shell_integration
            || cd.prompt_input.state != edoctsur_terminal::PromptInputState::Input
            || !cd.commands.is_empty()
            || !cd.prompt_input.value.is_empty()
        {
            return None;
        }
        let (cursor_x, cursor_y) = screen.cursor();
        if cursor_x == 0 {
            return None;
        }
        // Code-OSS `terminal.initialHint.contribution.ts:150-178`: focus is needed only to create the
        // hint. It then stays in an unfocused pane until a key or input, or until the cursor moves.
        if !self.focus.is_focused(window) && self.initial_hint_at.get() != Some((cursor_x, cursor_y)) {
            return None;
        }
        self.initial_hint_at.set(Some((cursor_x, cursor_y)));
        let key_label = crate::keymap::resolved_keybinding_label(cx, "workbench.action.terminal.triggerSuggest")?;
        let scale = ui_scale(cx);
        let container_w = f32::from(self.bounds.size.width) / scale.max(0.01);
        // Very narrow (`max-width: 240px`): hide hint (`terminalInitialHint.css:31-35`).
        if container_w > 0.0 && container_w <= INITIAL_HINT_HIDDEN_MAX_WIDTH {
            return None;
        }
        let compact = container_w > 0.0 && container_w <= INITIAL_HINT_COMPACT_MAX_WIDTH;

        let (base_font, font_size, _) = self.resolved_font(cx);
        let hint_fg = color(cx, "terminal.initialHintForeground");
        let link_fg = color(cx, "textLink.foreground");
        let x = self.left_pad + (f32::from(cursor_x) + 1.0) * self.cell_w;
        let y = self.grid_top_offset + f32::from(cursor_y) * self.cell_h;
        let id = self.instance.id;

        let space_w = if self.cell_w > 0.0 { self.cell_w } else { font_size * 0.6 };
        let on_trigger = |this: &mut Self, _ev: &MouseDownEvent, _window: &mut Window, cx: &mut Context<Self>| {
            cx.stop_propagation();
            this.initial_hint_dismissed = true;
            this.request_completions(true, cx);
        };
        let on_dont_show = |this: &mut Self, _ev: &MouseDownEvent, _window: &mut Window, cx: &mut Context<Self>| {
            cx.stop_propagation();
            this.initial_hint_dismissed = true;
            cx.emit(TerminalEvent::WriteSetting {
                key: "terminal.integrated.initialHint",
                value: serde_json::Value::Bool(false),
            });
            cx.notify();
        };
        let prose_word = |word: &'static str, sel: &'static str| {
            div()
                .debug_selector(move || sel.into())
                .flex_none()
                .italic()
                .text_color(hint_fg)
                .child(word)
                .into_any_element()
        };

        // Code-OSS `terminal.initialHint.contribution.ts:239-248,300-355`, `terminalInitialHint.css:6-49`:
        // Inline DOM text wraps word-by-word; keycap chips stay intact and links remain clickable.
        // `gap_x(space_w)` spaces words on the same line without ever starting a wrapped line with a space.
        let trigger_words: Vec<AnyElement> = vec![
            div()
                .id("terminal-initial-hint-trigger")
                .debug_selector(|| "terminal-initial-hint-trigger".into())
                .flex_none()
                .cursor_pointer()
                .italic()
                .text_color(link_fg)
                .on_mouse_down(MouseButton::Left, cx.listener(on_trigger))
                .child("Show")
                .into_any_element(),
            div()
                .debug_selector(|| "hint-word:suggestions".into())
                .flex_none()
                .cursor_pointer()
                .italic()
                .text_color(link_fg)
                .on_mouse_down(MouseButton::Left, cx.listener(on_trigger))
                .child("suggestions")
                .into_any_element(),
            div()
                .debug_selector(|| "hint-word:keycaps".into())
                .flex()
                .items_center()
                .flex_none()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, cx.listener(on_trigger))
                .child(render_keybinding_chips(&key_label, scale, cx))
                .child(div().italic().text_color(hint_fg).child("."))
                .into_any_element(),
        ];

        let body = if compact {
            // Compact (`max-width: 500px`, `terminal.initialHint.contribution.ts:345-353`).
            let compact_words: Vec<AnyElement> = [
                ("Don't", "terminal-initial-hint-dont-show", true),
                ("show", "hint-word:show", false),
                ("this", "hint-word:this", false),
                ("again", "hint-word:again", false),
            ]
            .into_iter()
            .map(|(word, sel, is_first)| {
                let el = div()
                    .debug_selector(move || sel.into())
                    .flex_none()
                    .cursor_pointer()
                    .italic()
                    .text_color(link_fg)
                    .on_mouse_down(MouseButton::Left, cx.listener(on_dont_show))
                    .child(word);
                if is_first {
                    el.id("terminal-initial-hint-dont-show").into_any_element()
                } else {
                    el.into_any_element()
                }
            })
            .collect();
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(space_w))
                        .children(trigger_words),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(space_w))
                        .children(compact_words),
                )
                .into_any_element()
        } else {
            // Normal (`> 500px`, `terminal.initialHint.contribution.ts:301-342`):
            // wraps word-by-word onto the next line under x = cursorX + 1.
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_x(px(space_w))
                .children(trigger_words)
                .child(prose_word("Start", "terminal-initial-hint-prose"))
                .child(prose_word("typing", "hint-word:typing"))
                .child(prose_word("to", "hint-word:to"))
                .child(prose_word("dismiss", "hint-word:dismiss"))
                .child(prose_word("or", "hint-word:or"))
                .child(
                    div()
                        .id("terminal-initial-hint-dont-show")
                        .debug_selector(|| "terminal-initial-hint-dont-show".into())
                        .flex_none()
                        .cursor_pointer()
                        .italic()
                        .text_color(link_fg)
                        .on_mouse_down(MouseButton::Left, cx.listener(on_dont_show))
                        .child("don't"),
                )
                .child(
                    div()
                        .debug_selector(|| "hint-word:show".into())
                        .flex_none()
                        .cursor_pointer()
                        .italic()
                        .text_color(link_fg)
                        .on_mouse_down(MouseButton::Left, cx.listener(on_dont_show))
                        .child("show"),
                )
                .child(prose_word("this", "hint-word:this"))
                .child(prose_word("again.", "hint-word:again."))
                .into_any_element()
        };

        Some(
            div()
                .id("terminal-initial-hint")
                .debug_selector(|| "terminal-initial-hint".into())
                .absolute()
                .left(px(x))
                .top(px(y))
                .right(px(SCROLLBAR_WIDTH * scale))
                .pl(px(4.0 * scale))
                .min_h(px(self.cell_h))
                .font(base_font)
                .text_size(px(font_size))
                .flex()
                .items_start()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _ev: &MouseDownEvent, _window, cx| {
                        cx.stop_propagation();
                        this.initial_hint_dismissed = true;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |_this, ev: &MouseDownEvent, _window, cx| {
                        cx.stop_propagation();
                        cx.emit(TerminalEvent::ShowInitialHintMenu { id, position: ev.position });
                    }),
                )
                .child(body)
                .into_any_element(),
        )
    }

    /// Suggest widget overlay anchored to the terminal cursor (`simpleSuggestWidget.ts`, `simpleSuggestWidgetDetails.ts`).
    pub(super) fn render_suggest_widget(&self, window_h: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.suggest.is_visible() {
            return None;
        }
        let scale = ui_scale(cx);
        let (base_font, font_size, _) = self.resolved_font(cx);
        let item_h = widget_row_height(font_size, self.settings.line_height);
        let width = WIDGET_WIDTH * scale;
        let bg = color(cx, "editorSuggestWidget.background");
        let border = color(cx, "editorSuggestWidget.border");
        let fg = color(cx, "editorSuggestWidget.foreground");
        let focus_border = color(cx, "focusBorder");

        let (cursor_col, cursor_row) = self.instance.screen.cursor();
        let cursor_left = self.left_pad + f32::from(cursor_col) * self.cell_w;
        let cursor_top = self.grid_top_offset + f32::from(cursor_row) * self.cell_h;
        let viewport_w = f32::from(self.bounds.size.width).max(width);
        let viewport_h = f32::from(self.bounds.size.height).max(item_h * 4.0);
        // Code-OSS measures the space above/below the cursor against the window body, so the widget
        // flips above and overflows a short panel onto the editor (`simpleSuggestWidget.ts:776-800`).
        let origin_y = f32::from(self.bounds.origin.y);
        let place = |h: f32| {
            let (l, t) = widget_position(cursor_left, origin_y + cursor_top, self.cell_h, width, h, viewport_w, window_h.max(origin_y + viewport_h));
            (l, t - origin_y)
        };

        // Message states: Loading / Empty (status bar hidden, `simpleSuggestWidget.ts:553-578`).
        if matches!(self.suggest, SuggestWidgetState::Loading | SuggestWidgetState::Empty) {
            let msg = if matches!(self.suggest, SuggestWidgetState::Loading) {
                "Loading..."
            } else {
                "No suggestions."
            };
            let h = item_h + 2.0 * WIDGET_BORDER;
            let (left, top) = place(h);
            return Some(
                div()
                    .id("terminal-suggest-widget")
                    .debug_selector(|| "terminal-suggest-widget".into())
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(width))
                    .h(px(h))
                    .bg(bg)
                    .text_color(fg)
                    .border(px(WIDGET_BORDER))
                    .border_color(border)
                    .rounded(px(WIDGET_RADIUS * scale))
                    .shadow_md()
                    .occlude()
                    .font(base_font)
                    .text_size(px(font_size))
                    .pl(px(22.0 * scale))
                    .flex()
                    .items_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().debug_selector(|| "terminal-suggest-message".into()).child(msg))
                    .into_any_element(),
            );
        }

        let m = self.suggest.model()?;
        let rows = m.shown.len().min(MAX_VISIBLE_ROWS);
        // Advance of one char in the (monospace) suggest font, for fit_detail.
        let char_w = {
            let ts = cx.text_system();
            f32::from(ts.ch_advance(ts.resolve_font(&base_font), px(font_size)).unwrap_or(px(self.cell_w)))
        };
        let show_status = self.settings.suggest.show_status_bar;
        let status_h = if show_status { item_h } else { 0.0 };
        let list_h = rows as f32 * item_h + status_h + 2.0 * WIDGET_BORDER;
        let (left, top) = place(list_h);

        let sel_bg = color(cx, "editorSuggestWidget.selectedBackground");
        let sel_fg = color(cx, "editorSuggestWidget.selectedForeground");
        let sel_icon = color(cx, "editorSuggestWidget.selectedIconForeground");
        let hi = color(cx, "editorSuggestWidget.highlightForeground");
        let focus_hi = color(cx, "editorSuggestWidget.focusHighlightForeground");
        let status_fg = color(cx, "editorSuggestWidgetStatus.foreground");

        let list_rows: Vec<AnyElement> = (m.scroll..m.scroll + rows)
            .map(|row_idx| {
                let is_focused = m.focus == Some(row_idx);
                let is_full_selected = is_focused && !m.partial_selection;
                let is_partial_selected = is_focused && m.partial_selection;
                let entry = &m.items[m.shown[row_idx]];
                let (_, primary_key, fallback_key) = kind_icon(entry.completion.kind);
                let icon_color = if is_full_selected {
                    sel_icon
                } else {
                    color_or(cx, &[primary_key, fallback_key])
                };
                let icon_el = render_completion_icon(&entry.completion, icon_color, scale, cx);
                let (text_color, hi_color) = if is_full_selected { (sel_fg, focus_hi) } else { (fg, hi) };
                let runs: Vec<TextRun> = highlight_spans(&entry.completion.label, &entry.matches)
                    .into_iter()
                    .map(|(len, hit)| {
                        let mut f = base_font.clone();
                        if hit {
                            f.weight = FontWeight::BOLD;
                        }
                        TextRun {
                            len,
                            font: f,
                            color: if hit { hi_color } else { text_color },
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }
                    })
                    .collect();
                let detail = entry
                    .completion
                    .detail
                    .clone()
                    .filter(|d| is_focused && !m.details && !d.is_empty())
                    .and_then(|d| {
                        // Row content box: widget minus borders and row padding, minus the icon and the detail margin.
                        let main_w = width - 2.0 * WIDGET_BORDER - (2.0 + ROW_PAD_RIGHT) * scale;
                        let label_w = entry.completion.label.chars().count() as f32 * char_w;
                        let avail = (main_w - (2.0 + ICON_SIZE + ICON_GAP) * scale - label_w - font_size * 1.1)
                            .min(main_w * 0.7);
                        // One char of slack: shaped advances round up a little over a long label.
                        fit_detail(&d, avail - char_w, char_w * DETAIL_SCALE)
                    });
                let selector = if is_partial_selected {
                    format!("terminal-suggest-row:{row_idx}:partial")
                } else if is_full_selected {
                    format!("terminal-suggest-row:{row_idx}:selected")
                } else {
                    format!("terminal-suggest-row:{row_idx}")
                };

                div()
                    .id(("terminal-suggest-row", row_idx))
                    .debug_selector(move || selector.clone())
                    .relative()
                    .w_full()
                    .h(px(item_h))
                    .flex()
                    .items_center()
                    .pl(px(2.0 * scale))
                    .pr(px(ROW_PAD_RIGHT * scale))
                    .cursor_pointer()
                    .text_color(text_color)
                    .when(is_full_selected, |d| d.bg(sel_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                            if let Some(model) = this.suggest.model_mut() {
                                model.move_focus(row_idx);
                            }
                            this.accept_selected_suggestion(false, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .ml(px(2.0 * scale))
                            .mr(px(ICON_GAP * scale))
                            .child(icon_el),
                    )
                    // `suggest.css`: `.left` never shrinks and grows to push `.right` (the detail, ellipsized by fit_detail) to the end.
                    .child(
                        div()
                            .flex_1()
                            .flex_shrink_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(StyledText::new(entry.completion.label.clone()).with_runs(runs)),
                    )
                    .when_some(detail, |d, t| {
                        d.child(
                            div()
                                .flex_none()
                                .whitespace_nowrap()
                                .ml(px(font_size * 1.1))
                                .opacity(0.7)
                                .text_size(px(font_size * DETAIL_SCALE))
                                .child(t),
                        )
                    })
                    .when(is_partial_selected, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .border(px(1.0))
                                .border_color(focus_border),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        // Status bar row (`terminal.suggest.contribution.ts:283-438`, `simpleSuggestWidget.ts:282-285`, `suggest.css:66-93`).
        let status_bar = show_status.then(|| {
            let qs = self.settings.suggest.quick_suggestions;
            let on_type = (qs.commands || qs.arguments) && self.settings.suggest.suggest_on_trigger_characters;
            let (sel_label, next_mode) = match self.settings.suggest.selection_mode {
                TerminalSelectionMode::Never => ("Selection Mode: None", "partial"),
                TerminalSelectionMode::Partial => ("Selection Mode: Partial (Tab)", "always"),
                TerminalSelectionMode::Always => ("Selection Mode: Always (Tab or Enter)", "never"),
            };
            let eye_icon = if on_type { "eye" } else { "eye-closed" };
            let eye_tip = if on_type {
                "Do Not Show Suggest on Type"
            } else {
                "Show Suggest on Type"
            };
            let next_on_type = !on_type;
            let desc_fg = color_or(cx, &["descriptionForeground", "editorSuggestWidgetStatus.foreground"]);
            let btn_bg = color(cx, "button.background");
            let btn_fg = color(cx, "button.foreground");

            div()
                .id("terminal-suggest-status")
                .debug_selector(|| "terminal-suggest-status".into())
                .w_full()
                .h(px(item_h))
                .px(px(4.0 * scale))
                .border_t(px(WIDGET_BORDER))
                .border_color(border)
                .font_family("Segoe UI")
                .text_color(status_fg)
                .text_size(px(font_size * STATUS_BAR_SCALE))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .id("terminal-suggest-selection-mode")
                        .debug_selector(|| "terminal-suggest-selection-mode".into())
                        .cursor_pointer()
                        .text_color(desc_fg)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |_this, _ev: &MouseDownEvent, _window, cx| {
                                cx.stop_propagation();
                                cx.emit(TerminalEvent::WriteSetting {
                                    key: "terminal.integrated.suggest.selectionMode",
                                    value: serde_json::Value::String(next_mode.to_string()),
                                });
                            }),
                        )
                        .child(sel_label),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0 * scale))
                        .child(
                            // Code-OSS `suggest.css:90-93`: eye action styled with `button.background` / `button.foreground`.
                            div()
                                .id("terminal-suggest-toggle-on-type")
                                .debug_selector(|| "terminal-suggest-toggle-on-type".into())
                                .cursor_pointer()
                                .px(px(2.0 * scale))
                                .py(px(1.0 * scale))
                                .rounded(px(2.0 * scale))
                                .bg(btn_bg)
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(tooltip(eye_tip))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |_this, _ev: &MouseDownEvent, _window, cx| {
                                        cx.stop_propagation();
                                        let v = if next_on_type { "on" } else { "off" };
                                        cx.emit(TerminalEvent::WriteSetting {
                                            key: "terminal.integrated.suggest.quickSuggestions",
                                            value: serde_json::json!({
                                                "commands": v,
                                                "arguments": v,
                                                "unknown": "off"
                                            }),
                                        });
                                        cx.emit(TerminalEvent::WriteSetting {
                                            key: "terminal.integrated.suggest.suggestOnTriggerCharacters",
                                            value: serde_json::Value::Bool(next_on_type),
                                        });
                                    }),
                                )
                                .child(icon(eye_icon, 14.0 * scale, btn_fg)),
                        )
                        .child(
                            div()
                                .id("terminal-suggest-learn-more")
                                .cursor_pointer()
                                .tooltip(tooltip("Learn More"))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                    cx.open_url("https://aka.ms/vscode-terminal-intellisense");
                                })
                                .child(icon("question", 14.0 * scale, status_fg)),
                        )
                        .child(
                            div()
                                .id("terminal-suggest-configure")
                                .cursor_pointer()
                                .tooltip(tooltip("Configure"))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|_this, _ev: &MouseDownEvent, _window, cx| {
                                        cx.stop_propagation();
                                        cx.emit(TerminalEvent::OpenSettings {
                                            query: "terminal.integrated.suggest",
                                        });
                                    }),
                                )
                                .child(icon("gear", 14.0 * scale, status_fg)),
                        ),
                )
        });

        // Details pane (East -> South -> North, 330px width, `simpleSuggestWidgetDetails.ts`).
        let details_w = DETAILS_WIDTH * scale;
        let details_el = m.focused().filter(|_| m.details).and_then(|e| {
            let detail = e.completion.detail.clone().filter(|d| !d.is_empty());
            let doc = e.completion.documentation.clone().filter(|d| !d.trim().is_empty());
            if detail.is_none() && doc.is_none() {
                return None;
            }
            let md_font = EditorFont { font: base_font.clone(), size: font_size, line_height: item_h };
            let details_border = if m.details_focused { focus_border } else { border };
            let placement = details_placement((left, top), (width, list_h), (details_w, list_h), (viewport_w, viewport_h));
            let (d_left, d_top) = match placement {
                DetailsPlacement::East => (left + width, top),
                DetailsPlacement::South => (left, top + list_h),
                DetailsPlacement::North => (left, (top - list_h).max(0.0)),
            };
            Some(
                div()
                    .id("terminal-suggest-details")
                    .debug_selector(|| "terminal-suggest-details".into())
                    .absolute()
                    .left(px(d_left))
                    .top(px(d_top))
                    .w(px(details_w))
                    .max_h(px(list_h.max(item_h * 4.0)))
                    .overflow_y_scroll()
                    .bg(bg)
                    .text_color(fg)
                    .font_family("Segoe UI")
                    .text_size(px(DETAILS_FONT_SIZE * scale))
                    .border(px(WIDGET_BORDER))
                    .border_color(details_border)
                    .rounded(px(WIDGET_RADIUS * scale))
                    .shadow_md()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .flex()
                            .items_start()
                            .justify_between()
                            .when_some(detail, |d, t| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .font(base_font.clone())
                                        .opacity(0.7)
                                        .pl(px(5.0 * scale))
                                        .py(px(4.0 * scale))
                                        .pr(px(24.0 * scale))
                                        .child(t),
                                )
                            })
                            .child(
                                div()
                                    .id("terminal-suggest-details-close")
                                    .absolute()
                                    .top(px(4.0 * scale))
                                    .right(px(4.0 * scale))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _ev: &MouseDownEvent, _window, cx| {
                                            cx.stop_propagation();
                                            this.toggle_suggest_details(cx);
                                        }),
                                    )
                                    .child(icon("close", 14.0 * scale, fg)),
                            ),
                    )
                    .when_some(doc, |d, t| {
                        let body = markdown::render(&t, &md_font, cx);
                        d.child(div().px(px(5.0 * scale)).py(px(4.0 * scale)).child(body))
                    })
                    .into_any_element(),
            )
        });

        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(
                    div()
                        .id("terminal-suggest-widget")
                        .debug_selector(|| "terminal-suggest-widget".into())
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(width))
                        .h(px(list_h))
                        .bg(bg)
                        .border(px(WIDGET_BORDER))
                        .border_color(border)
                        .rounded(px(WIDGET_RADIUS * scale))
                        .shadow_md()
                        .overflow_hidden()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .font(base_font)
                        .text_size(px(font_size))
                        .flex()
                        .flex_col()
                        .children(list_rows)
                        .children(status_bar),
                )
                .children(details_el)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comp(label: &str, kind: CompletionKind, start: usize, len: usize) -> Completion {
        Completion {
            label: label.to_string(),
            detail: None,
            documentation: None,
            kind,
            replacement_start: start,
            replacement_len: len,
        }
    }

    #[test]
    fn model_filters_and_ranks_like_code_oss() {
        // 1. Punctuation penalty: `_private` ranks after `public`.
        let m = TerminalCompletionModel::new(
            vec![
                comp("_private", CompletionKind::File, 0, 0),
                comp("public", CompletionKind::File, 0, 0),
            ],
            "",
            true,
            TerminalSelectionMode::Partial,
            false,
        );
        let labels: Vec<&str> = m.shown.iter().map(|&i| m.items[i].completion.label.as_str()).collect();
        assert_eq!(labels, vec!["public", "_private"]);

        // 2. Windows executable extension priority at command position: ps1 > exe > bat > msi > sh.
        let m = TerminalCompletionModel::new(
            vec![
                comp("foo.sh", CompletionKind::File, 0, 3),
                comp("foo.msi", CompletionKind::File, 0, 3),
                comp("foo.bat", CompletionKind::File, 0, 3),
                comp("foo.exe", CompletionKind::File, 0, 3),
                comp("foo.ps1", CompletionKind::File, 0, 3),
            ],
            "foo",
            true,
            TerminalSelectionMode::Partial,
            false,
        );
        let labels: Vec<&str> = m.shown.iter().map(|&i| m.items[i].completion.label.as_str()).collect();
        assert_eq!(labels, vec!["foo.ps1", "foo.exe", "foo.bat", "foo.msi", "foo.sh"]);

        // 3. Folder depth: shallower folders first.
        let m = TerminalCompletionModel::new(
            vec![
                comp("a/b/c/", CompletionKind::Folder, 3, 0),
                comp("a/", CompletionKind::Folder, 3, 0),
                comp("a/b/", CompletionKind::Folder, 3, 0),
            ],
            "cd ",
            true,
            TerminalSelectionMode::Partial,
            false,
        );
        let labels: Vec<&str> = m.shown.iter().map(|&i| m.items[i].completion.label.as_str()).collect();
        assert_eq!(labels, vec!["a/", "a/b/", "a/b/c/"]);

        // 4. `git` Argument boost: `main` and `master` before other branches.
        let m = TerminalCompletionModel::new(
            vec![
                comp("alpha", CompletionKind::Argument, 13, 0),
                comp("master", CompletionKind::Argument, 13, 0),
                comp("main", CompletionKind::Argument, 13, 0),
            ],
            "git checkout ",
            true,
            TerminalSelectionMode::Partial,
            false,
        );
        let labels: Vec<&str> = m.shown.iter().map(|&i| m.items[i].completion.label.as_str()).collect();
        assert_eq!(labels, vec!["main", "master", "alpha"]);

        // 5. Kind precedence: Method/Alias > Argument > Flag > File/Folder.
        let m = TerminalCompletionModel::new(
            vec![
                comp("afile", CompletionKind::File, 2, 0),
                comp("aflag", CompletionKind::Flag, 2, 0),
                comp("aarg", CompletionKind::Argument, 2, 0),
                comp("amethod", CompletionKind::Method, 2, 0),
            ],
            "x ",
            true,
            TerminalSelectionMode::Partial,
            false,
        );
        let labels: Vec<&str> = m.shown.iter().map(|&i| m.items[i].completion.label.as_str()).collect();
        assert_eq!(labels, vec!["amethod", "aarg", "aflag", "afile"]);
    }

    #[test]
    fn acceptance_bytes_keeps_common_prefix_and_handles_edge_cases() {
        // Common prefix kept: typing `git ch` -> `checkout` sends only `eckout`.
        let c = comp("checkout", CompletionKind::Method, 4, 2);
        assert_eq!(
            acceptance_bytes(&c, "git ch", 6, false, TerminalRunOnEnter::Never, false),
            b"eckout"
        );

        // Mismatched tail deleted with DEL (\x7F), keeping shared prefix `ch`.
        let c = comp("checkout", CompletionKind::Method, 4, 4);
        assert_eq!(
            acceptance_bytes(&c, "git chxx", 8, false, TerminalRunOnEnter::Never, false),
            b"\x7F\x7Feckout"
        );

        // Mid-word delete: cursor inside word `git ch|zz rest` deletes `zz` via `\x1b[3~`.
        let c = comp("checkout", CompletionKind::Method, 4, 2);
        assert_eq!(
            acceptance_bytes(&c, "git chzz rest", 6, false, TerminalRunOnEnter::Never, false),
            b"\x1b[3~\x1b[3~eckout"
        );

        // Suffix-match fast path: `git ch|eckout` advances with SS3 Right (`\x1bOC`).
        let c = comp("checkout", CompletionKind::Method, 4, 2);
        assert_eq!(
            acceptance_bytes(&c, "git checkout", 6, false, TerminalRunOnEnter::Never, false),
            b"\x1bOC\x1bOC\x1bOC\x1bOC\x1bOC\x1bOC"
        );

        // Space escaping for Folder.
        let c = comp("my folder/", CompletionKind::Folder, 3, 2);
        assert_eq!(
            acceptance_bytes(&c, "cd my", 5, false, TerminalRunOnEnter::Never, false),
            b"\\ folder/"
        );

        // `runOnEnter` modes: never, exactMatch, exactMatchIgnoreExtension, always.
        let c_cmd = comp("git.exe", CompletionKind::File, 0, 3);
        assert_eq!(
            acceptance_bytes(&c_cmd, "git", 3, true, TerminalRunOnEnter::Never, false),
            b".exe"
        );
        assert_eq!(
            acceptance_bytes(&c_cmd, "git", 3, true, TerminalRunOnEnter::ExactMatch, false),
            b".exe"
        );
        assert_eq!(
            acceptance_bytes(&c_cmd, "git.exe", 7, true, TerminalRunOnEnter::ExactMatch, false),
            b"\r"
        );
        assert_eq!(
            acceptance_bytes(&c_cmd, "git", 3, true, TerminalRunOnEnter::ExactMatchIgnoreExtension, false),
            b".exe\r"
        );
        assert_eq!(
            acceptance_bytes(&c_cmd, "gi", 2, true, TerminalRunOnEnter::Always, false),
            b"t.exe\r"
        );

        // `insertTrailingSpace`: appends space for non-folders, not for folders.
        let c_file = comp("README.md", CompletionKind::File, 4, 2);
        assert_eq!(
            acceptance_bytes(&c_file, "cat RE", 6, false, TerminalRunOnEnter::Never, true),
            b"ADME.md "
        );
        let c_dir = comp("src/", CompletionKind::Folder, 3, 1);
        assert_eq!(
            acceptance_bytes(&c_dir, "cd s", 4, false, TerminalRunOnEnter::Never, true),
            b"rc/"
        );
    }

    #[test]
    fn widget_row_height_and_positioning_flip() {
        // Default 14px font, 1.0 line height -> 14 * 1.35 = 18.9.
        assert!((widget_row_height(14.0, 1.0) - 18.9).abs() < 0.01);
        // Flip above when not enough space below.
        let (_, top) = widget_position(20.0, 300.0, 18.0, 430.0, 200.0, 800.0, 350.0);
        assert_eq!(top, 100.0);
        // Flip left when overflowing right edge.
        let (left, _) = widget_position(600.0, 50.0, 18.0, 430.0, 100.0, 800.0, 400.0);
        assert_eq!(left, 170.0);
        // Details placement: East -> South -> North.
        assert_eq!(details_placement((20.0, 20.0), (430.0, 100.0), (330.0, 100.0), (900.0, 400.0)), DetailsPlacement::East);
        assert_eq!(details_placement((200.0, 20.0), (430.0, 100.0), (330.0, 100.0), (700.0, 400.0)), DetailsPlacement::South);
        assert_eq!(details_placement((200.0, 280.0), (430.0, 100.0), (330.0, 100.0), (700.0, 400.0)), DetailsPlacement::North);
    }

    #[test]
    fn widget_position_vertical_placement_matches_code_oss_window_height() {
        // (a) Enough room below: placed directly below the cursor line (`cursor_top + cursor_h`).
        // Code-OSS `simpleSuggestWidget.ts:775-803,828`.
        let (left, top) = widget_position(40.0, 100.0, 18.0, 430.0, 200.0, 1000.0, 600.0);
        assert_eq!(left, 40.0);
        assert_eq!(top, 118.0);

        // (b) Little room below within the window, but room above: flips above (`cursor_top - widget_h`).
        // Window height 600, cursor at y=520 (max_below = 600 - 538 - 22 = 40 < 200; max_above = 520 - 22 = 498).
        let (_, top) = widget_position(40.0, 520.0, 18.0, 430.0, 200.0, 1000.0, 600.0);
        assert_eq!(top, 320.0);

        // (c) Window height (not panel height) decides: short panel (height 180) starts at origin_y=400,
        // cursor near bottom of panel (panel-local y=150 -> window y=550, widget_h=200 exceeds panel height).
        let origin_y = 400.0;
        let cursor_in_panel = 150.0;
        let cursor_h = 18.0;
        let widget_h = 200.0;
        // When window has room below (window_h = 900 -> max_below = 900 - 568 - 22 = 310 >= 200),
        // widget stays below even though it extends past the 180px panel bottom.
        let (_, win_top_below) = widget_position(40.0, origin_y + cursor_in_panel, cursor_h, 430.0, widget_h, 1000.0, 900.0);
        assert_eq!(win_top_below - origin_y, cursor_in_panel + cursor_h);
        // When window does NOT have room below (window_h = 620 -> max_below = 30 < 200, max_above = 528),
        // widget flips above and extends over the editor (negative panel-local top).
        let (_, win_top_above) = widget_position(40.0, origin_y + cursor_in_panel, cursor_h, 430.0, widget_h, 1000.0, 620.0);
        assert_eq!(win_top_above, 350.0);
        assert_eq!(win_top_above - origin_y, -50.0);
    }

    #[test]
    fn cd_completions_match_code_oss_order_with_git_dir() {
        let dir = std::env::temp_dir().join(format!("edoctsur_cd_order_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".git")).unwrap();

        let req = edoctsur_terminal::CompletionRequest {
            value: "cd ",
            cursor: 3,
            cwd: Some(&dir),
            path_env: None,
            home: None,
            explicit: true,
        };
        let raw = edoctsur_terminal::complete(&req);
        let m = TerminalCompletionModel::new(raw, "cd ", true, TerminalSelectionMode::Partial, false);
        let ordered: Vec<(&str, CompletionKind)> = m
            .shown
            .iter()
            .map(|&i| {
                let c = &m.items[i].completion;
                (c.label.as_str(), c.kind)
            })
            .collect();

        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(
            ordered,
            vec![
                ("./.git/", CompletionKind::Folder),
                ("-", CompletionKind::Argument),
                (".", CompletionKind::Folder),
                ("../", CompletionKind::Folder),
                ("~", CompletionKind::Folder),
            ]
        );
        let dash = &m.items[m.shown[1]].completion;
        assert_eq!(dash.detail.as_deref(), Some("Switch to the last used folder"));
        assert_eq!(dash.documentation.as_deref(), Some("Switch to the last used folder"));
        let git_entry = &m.items[m.shown[0]].completion;
        assert!(git_entry.detail.as_deref().is_some_and(|d| d.ends_with(".git\\")));
    }

    #[test]
    fn home_folder_ordering_matches_code_oss_dotfile_penalty() {
        let make = |label: &str, kind: CompletionKind| Completion {
            label: label.to_string(),
            detail: None,
            documentation: None,
            kind,
            replacement_start: 7,
            replacement_len: 0,
        };
        let raw = vec![
            make(".", CompletionKind::Folder),
            make("./.849C9593-D756-4E56-8D6E-42412F2A707B", CompletionKind::File),
            make("./-1.14-windows.xml", CompletionKind::File),
            make("./.agent-browser/", CompletionKind::Folder),
            make("./.agents/", CompletionKind::Folder),
            make("./agy-acc-removal.md", CompletionKind::File),
            make("./.android/", CompletionKind::Folder),
            make("./.antigravity/", CompletionKind::Folder),
            make("./.bash_history", CompletionKind::File),
            make("./.claude.json", CompletionKind::File),
            make("../", CompletionKind::Folder),
            make("~", CompletionKind::Folder),
        ];

        let m = TerminalCompletionModel::new(raw, "docker ", true, TerminalSelectionMode::Partial, false);
        let ordered: Vec<&str> = m
            .shown
            .iter()
            .map(|&i| m.items[i].completion.label.as_str())
            .collect();

        // Top non-penalized items match Code-OSS `terminalCompletionModel.ts` + `terminalCompletionItem.ts:154-172`:
        // extensionless dotfiles (`./.849C...`, `./.bash_history`) reduce to `./` after stripping at
        // `lastIndexOf('.')`, get `punctuationPenalty = 1`, and sort into the penalized tail.
        assert_eq!(
            &ordered[..7],
            &[
                "./-1.14-windows.xml",
                "./.agent-browser/",
                "./.agents/",
                "./agy-acc-removal.md",
                "./.android/",
                "./.antigravity/",
                "./.claude.json",
            ]
        );
        // Hidden+system dotfile is still present, after the non-penalized group.
        let idx_guid = ordered
            .iter()
            .position(|&l| l == "./.849C9593-D756-4E56-8D6E-42412F2A707B")
            .expect(".849C... must still be listed");
        assert!(idx_guid >= 7, "expected .849C... in penalized group, got index {idx_guid}: {ordered:?}");
    }

    #[test]
    fn terminal_completion_file_icon_theme_resolution() {
        let (exts, _) = edoctsur_extensions::scan(&[(
            crate::resources::resources_dir().join("extensions"),
            true,
        )]);
        let seti = file_icons::FileIcons::load(
            &edoctsur_extensions::contributions(&exts),
            Some("vs-seti"),
            edoctsur_theme::ThemeKind::Dark,
        );
        let make = |label: &str, detail: Option<&str>, kind: CompletionKind| Completion {
            label: label.to_string(),
            detail: detail.map(ToOwned::to_owned),
            documentation: None,
            kind,
            replacement_start: 0,
            replacement_len: 0,
        };

        let xml_item = make("./-1.14-windows.xml", Some(r"C:\home\-1.14-windows.xml"), CompletionKind::File);
        let md_item = make("./agy-acc-removal.md", Some(r"C:\home\agy-acc-removal.md"), CompletionKind::File);
        let html_item = make("./battery-report.html", Some(r"C:\home\battery-report.html"), CompletionKind::File);
        let unknown_item = make(
            "./.849C9593-D756-4E56-8D6E-42412F2A707B",
            Some(r"C:\home\.849C9593-D756-4E56-8D6E-42412F2A707B"),
            CompletionKind::File,
        );
        let escaped_xml = make(r"./file\[1\].xml", Some(r"C:\home\file[1].xml"), CompletionKind::File);

        let xml_icon = seti.for_file(completion_icon_name(&xml_item)).expect("xml icon");
        let md_icon = seti.for_file(completion_icon_name(&md_item)).expect("md icon");
        let html_icon = seti.for_file(completion_icon_name(&html_item)).expect("html icon");
        let unknown_icon = seti.for_file(completion_icon_name(&unknown_item)).expect("default file icon");
        let escaped_xml_icon = seti.for_file(completion_icon_name(&escaped_xml)).expect("escaped xml icon");

        assert_eq!(xml_icon, escaped_xml_icon);
        assert_ne!(xml_icon, md_icon);
        assert_ne!(xml_icon, html_icon);
        assert_ne!(md_icon, unknown_icon);
        assert_ne!(html_icon, unknown_icon);

        // `vs-seti` has no folder icons, so Folder falls back to `symbol-folder` codicon
        // (`simpleSuggestWidgetRenderer.ts:156-169`).
        assert!(seti.for_folder(".agent-browser", false).is_none());
        assert_eq!(kind_icon(CompletionKind::Folder).0, "symbol-folder");
        assert_eq!(kind_icon(CompletionKind::SymbolicLinkFolder).0, "file-symlink-directory");
    }

    #[test]
    fn fit_detail_keeps_short_and_ellipsizes_long() {
        assert_eq!(fit_detail("C:\\Users", 100.0, 10.0).as_deref(), Some("C:\\Users"));
        assert_eq!(fit_detail("C:\\Users\\dev\\file", 100.0, 10.0).as_deref(), Some("C:\\Users\\…"));
        assert_eq!(fit_detail("abc", 15.0, 10.0), None);
    }
}
