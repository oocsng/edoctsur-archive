//! LSP code actions: debounced gutter light bulb and grouped action menu (ctrl-.).
use crate::colors::{color, color_or, hsla, rgba_or};
use crate::editor_view::{EditorFont, EditorView, scrollbar_width};
use crate::exthost::{ExtHostGlobal, convert as ext_convert, languages as ext_languages};
use crate::icons::icon;
use crate::lsp::{DocId, LanguageServersGlobal};
use crate::lsp::apply::apply_workspace_edit;
use crate::scale::ui_scale;
use edoctsur_editor::Selection;
use edoctsur_lsp::client::Pending;
use edoctsur_lsp::uri::path_to_uri;
use edoctsur_text::Position;
use gpui::{
    AnyElement, App, Bounds, Context, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Styled, Task, div, prelude::*, px,
};
use lsp_types::request::{CodeActionRequest, CodeActionResolveRequest, ExecuteCommand};
use lsp_types::{
    CodeActionContext, CodeActionKind, CodeActionOrCommand, CodeActionParams, CodeActionProviderCapability,
    CodeActionResponse, CodeActionTriggerKind, Diagnostic, ExecuteCommandParams, ServerCapabilities,
    TextDocumentIdentifier,
};
use std::ops::Range;
use std::time::Duration;

const DEBOUNCE_MS: u64 = 250;
// source: .cache/code-oss/src/vs/platform/actionWidget/browser/actionWidget.css
const BORDER: f32 = 1.0;
const RADIUS: f32 = 8.0;
const ROW_RADIUS: f32 = 4.0;
const WIDGET_PAD: f32 = 4.0;
const MIN_WIDTH: f32 = 180.0;
const MAX_WIDTH: f32 = 450.0;
const FONT_SIZE: f32 = 13.0;
const HEADER_FONT_SIZE: f32 = 11.0;
const ROW_HEIGHT: f32 = 24.0;
const HEADER_HEIGHT: f32 = 20.0;
const ROW_PAD_LEFT: f32 = 6.0;
const ROW_PAD_RIGHT: f32 = 12.0;
const ICON_SIZE: f32 = 12.0;
const ROW_GAP: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BulbKind {
    QuickFix,
    AutoFix,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Bulb {
    pub(crate) line: u32,
    pub(crate) kind: BulbKind,
}

/// Where the light bulb goes: Code-OSS `lightBulbWidget.ts` `update`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BulbPlace {
    /// In the glyph margin of the cursor's line.
    Gutter,
    /// A widget over the text at this line and UTF-16 column.
    At { line: u32, column: u32 },
    Hidden,
}

pub(crate) struct BulbLines<'a> {
    pub count: u32,
    pub text: &'a dyn Fn(u32) -> String,
    pub folded: &'a dyn Fn(u32) -> bool,
}

/// The room the widget needs left of the text (`22 > fontInfo.spaceWidth * indent`).
const BULB_ROOM: f32 = 22.0;

/// Columns of leading white space; none for a line of white space only (`computeIndentLevel`).
fn indent_level(line: &str, tab_size: u32) -> Option<u32> {
    let mut indent = 0;
    for c in line.chars() {
        match c {
            ' ' => indent += 1,
            '\t' => indent += tab_size - indent % tab_size,
            _ => return Some(indent),
        }
    }
    None
}

/// `line` and `column` are where the actions were asked for; `space_width` is in unscaled px.
pub(crate) fn bulb_place(lines: &BulbLines, line: u32, column: u32, tab_size: u32, space_width: f32, has_glyph: bool) -> BulbPlace {
    if indent_level(&(lines.text)(line), tab_size).is_some_and(|i| space_width * i as f32 > BULB_ROOM) {
        return BulbPlace::At { line, column: 0 };
    }
    let open = |l: u32| {
        let text = (lines.text)(l);
        text.starts_with(char::is_whitespace) || text.encode_utf16().count() <= 1
    };
    let last = line + 1 == lines.count;
    let mut at = line;
    if line > 0 && !(lines.folded)(line - 1) {
        let (above, below, here) = (open(line - 1), !last && open(line + 1), open(line));
        if !below && !above && !has_glyph {
            return BulbPlace::Gutter;
        } else if above || last {
            at -= 1;
        } else if below || here {
            at += 1;
        }
    } else if line == 0 && (lines.count == 1 || (!open(1) && !open(0))) {
        if !has_glyph {
            return BulbPlace::Gutter;
        }
    } else if line + 1 < lines.count && !(lines.folded)(line + 1) {
        at += 1;
    } else if (column + 1) as f32 * space_width < BULB_ROOM {
        return BulbPlace::Hidden;
    }
    // A line of one character leaves room after it.
    let mut chars = (lines.text)(at).chars().collect::<Vec<_>>().into_iter();
    let single = chars.next().is_some_and(|c| !c.is_whitespace()) && chars.all(char::is_whitespace);
    BulbPlace::At { line: at, column: u32::from(single) }
}

#[cfg(test)]
mod place_tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActionGroup {
    QuickFix,
    Refactor,
    Source,
    Other,
}

impl ActionGroup {
    const ALL: [Self; 4] = [Self::QuickFix, Self::Refactor, Self::Source, Self::Other];

    fn label(self) -> &'static str {
        match self {
            Self::QuickFix => "Quick Fix",
            Self::Refactor => "Refactor",
            Self::Source => "Source",
            Self::Other => "More Actions",
        }
    }
}

fn is_disabled(item: &CodeActionOrCommand) -> bool {
    matches!(item, CodeActionOrCommand::CodeAction(a) if a.disabled.is_some())
}

fn group_of(item: &CodeActionOrCommand) -> ActionGroup {
    match item {
        CodeActionOrCommand::Command(_) => ActionGroup::QuickFix,
        CodeActionOrCommand::CodeAction(a) => match a.kind.as_ref().map(|k| k.as_str()) {
            None | Some("") => ActionGroup::QuickFix,
            Some(k) if k == "quickfix" || k.starts_with("quickfix.") => ActionGroup::QuickFix,
            Some(k) if k == "refactor" || k.starts_with("refactor.") => ActionGroup::Refactor,
            Some(k) if k == "source" || k.starts_with("source.") => ActionGroup::Source,
            Some(_) => ActionGroup::Other,
        },
    }
}

fn is_preferred(item: &CodeActionOrCommand) -> bool {
    matches!(item, CodeActionOrCommand::CodeAction(a) if a.is_preferred == Some(true))
}

fn title_of(item: &CodeActionOrCommand) -> String {
    match item {
        CodeActionOrCommand::Command(c) => c.title.clone(),
        CodeActionOrCommand::CodeAction(a) => a.title.clone(),
    }
}

fn bulb_kind(actions: &[CodeActionOrCommand]) -> Option<BulbKind> {
    let mut has_fix = false;
    for a in actions {
        if group_of(a) == ActionGroup::QuickFix {
            if is_preferred(a) {
                return Some(BulbKind::AutoFix);
            }
            has_fix = true;
        }
    }
    has_fix.then_some(BulbKind::QuickFix)
}

fn code_action_supported(caps: &ServerCapabilities) -> bool {
    matches!(
        &caps.code_action_provider,
        Some(CodeActionProviderCapability::Simple(true) | CodeActionProviderCapability::Options(_))
    )
}

fn code_action_resolve_supported(caps: &ServerCapabilities) -> bool {
    matches!(
        &caps.code_action_provider,
        Some(CodeActionProviderCapability::Options(opts)) if opts.resolve_provider == Some(true)
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActionSource {
    Lsp,
    ExtHost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CodeActionStamp {
    buf_version: u64,
    lsp: Option<(DocId, i32)>,
}

struct MenuItem {
    source: ActionSource,
    action: CodeActionOrCommand,
    title: String,
    group: ActionGroup,
    preferred: bool,
}

struct MenuModel {
    items: Vec<MenuItem>,
    groups: Vec<(ActionGroup, Range<usize>)>,
    focus: usize,
    stamp: CodeActionStamp,
    /// Where the menu opens when that is not the cursor (the marker hover's quick fix).
    at: Option<Position>,
}

impl MenuModel {
    fn group_actions(
        actions: Vec<(ActionSource, CodeActionOrCommand)>,
    ) -> (Vec<MenuItem>, Vec<(ActionGroup, Range<usize>)>) {
        let mut buckets: [Vec<MenuItem>; 4] = Default::default();
        for (source, action) in actions {
            if is_disabled(&action) {
                continue;
            }
            let group = group_of(&action);
            let preferred = is_preferred(&action);
            let title = title_of(&action);
            let idx = ActionGroup::ALL.iter().position(|g| *g == group).unwrap();
            buckets[idx].push(MenuItem { source, action, title, group, preferred });
        }
        // Preferred quick fixes come first, keeping server order otherwise.
        buckets[0].sort_by_key(|item| !item.preferred);

        let mut items = Vec::new();
        let mut groups = Vec::new();
        for (group, bucket) in ActionGroup::ALL.into_iter().zip(buckets) {
            if bucket.is_empty() {
                continue;
            }
            let start = items.len();
            items.extend(bucket);
            groups.push((group, start..items.len()));
        }
        (items, groups)
    }

    fn new(actions: Vec<(ActionSource, CodeActionOrCommand)>, stamp: CodeActionStamp) -> Option<Self> {
        let (items, groups) = Self::group_actions(actions);
        if items.is_empty() {
            return None;
        }
        Some(Self { items, groups, focus: 0, stamp, at: None })
    }
}

struct CachedActions {
    stamp: CodeActionStamp,
    selection: Selection,
    actions: Vec<(ActionSource, CodeActionOrCommand)>,
    ext_leases: Vec<(u32, u32)>,
}

#[derive(Default)]
pub(crate) struct CodeActionsState {
    pub(crate) bulb: Option<Bulb>,
    pub(crate) bulb_bounds: Option<Bounds<Pixels>>,
    pub(crate) diag_rev: u64,
    cached: Option<CachedActions>,
    menu: Option<MenuModel>,
    request: Option<Task<()>>,
    /// Ext host actions the hover's quick fix put in the menu, held until the next one.
    hover_leases: Vec<(u32, u32)>,
}

/// The quick fixes for a marker, fetched for its hover.
pub(crate) struct QuickFixes {
    stamp: CodeActionStamp,
    actions: Vec<(ActionSource, CodeActionOrCommand)>,
}

impl QuickFixes {
    pub(crate) fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    pub(crate) fn release(&self, cx: &mut App) {
        for (handle, cache_id) in collect_ext_leases(&self.actions) {
            ext_languages::release_code_actions(handle, cache_id, cx);
        }
    }
}

impl CodeActionsState {
    pub(crate) fn is_menu_open(&self) -> bool {
        self.menu.is_some()
    }

    pub(crate) fn menu_at(&self) -> Option<Position> {
        self.menu.as_ref()?.at
    }

    pub(crate) fn render(
        &self,
        anchor: Option<(f32, f32)>,
        editor: Bounds<Pixels>,
        font: &EditorFont,
        view: Entity<EditorView>,
        cx: &App,
    ) -> Option<AnyElement> {
        let (menu, (x, y)) = (self.menu.as_ref()?, anchor?);
        let scale = ui_scale(cx);
        let lh = font.line_height;
        let bg = color(cx, "menu.background");
        let fg = color(cx, "menu.foreground");
        let border = color(cx, "editorHoverWidget.border");
        let desc = color(cx, "descriptionForeground");
        let hover_bg = color(cx, "list.hoverBackground");
        let hover_fg = color_or(cx, &["list.hoverForeground", "menu.foreground"]);
        let sel_border = rgba_or(cx, &["menu.selectionBorder"]).map(hsla);
        let bulb_fg = color(cx, "editorLightBulb.foreground");

        let est_h = menu.groups.len() as f32 * HEADER_HEIGHT * scale
            + menu.items.len() as f32 * ROW_HEIGHT * scale
            + (WIDGET_PAD * 2.0 + BORDER * 2.0) * scale;
        let editor_w = f32::from(editor.size.width) - scrollbar_width(scale);
        let editor_h = f32::from(editor.size.height);
        let left = x.min((editor_w - MIN_WIDTH * scale).max(0.0)).max(0.0);
        let top = if y + lh + est_h > editor_h && y >= est_h { y - est_h } else { y + lh };

        let mut rows: Vec<AnyElement> = Vec::new();
        for (group_idx, (group, range)) in menu.groups.iter().enumerate() {
            let label = group.label();
            if group_idx > 0 {
                rows.push(
                    div()
                        .w_full()
                        .h(px(1.0))
                        .my(px(4.0 * scale))
                        .bg(border)
                        .into_any_element(),
                );
            }
            rows.push(
                div()
                    .debug_selector(move || format!("code-action-group:{label}"))
                    .h(px(HEADER_HEIGHT * scale))
                    .pl(px(ROW_PAD_LEFT * scale))
                    .pr(px(ROW_PAD_RIGHT * scale))
                    .flex()
                    .items_center()
                    .text_size(px(HEADER_FONT_SIZE * scale))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(desc)
                    .child(label)
                    .into_any_element(),
            );
            for idx in range.clone() {
                let item = &menu.items[idx];
                let focused = idx == menu.focus;
                let text_color = if focused { hover_fg } else { fg };
                // Code-OSS's action list shows the plain bulb for every quick fix; only the gutter marks preferred ones.
                let (glyph, icon_color) = match (item.group, item.preferred) {
                    (ActionGroup::QuickFix, _) => ("lightbulb", bulb_fg),
                    (ActionGroup::Refactor, _) => ("wrench", text_color),
                    (ActionGroup::Source, _) => ("symbol-event", text_color),
                    (ActionGroup::Other, _) => ("lightbulb", text_color),
                };
                let view = view.clone();
                rows.push(
                    div()
                        .id(("code-action-row", idx))
                        .debug_selector(move || format!("code-action-row:{idx}"))
                        .h(px(ROW_HEIGHT * scale))
                        .pl(px(ROW_PAD_LEFT * scale))
                        .pr(px(ROW_PAD_RIGHT * scale))
                        .rounded(px(ROW_RADIUS * scale))
                        .flex()
                        .items_center()
                        .gap(px(ROW_GAP * scale))
                        .text_color(text_color)
                        .when(focused, |d| {
                            d.bg(hover_bg)
                                .when_some(sel_border, |d, b| d.border(px(1.0)).border_color(b))
                        })
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            cx.stop_propagation();
                            view.update(cx, |v, cx| v.choose_code_action(idx, cx));
                        })
                        .child(div().flex_none().child(icon(glyph, ICON_SIZE * scale, icon_color)))
                        .child(div().flex_1().overflow_hidden().whitespace_nowrap().child(item.title.clone()))
                        .into_any_element(),
                );
            }
        }

        Some(
            div()
                .id("code-actions-widget")
                .debug_selector(|| "code-actions-widget".into())
                .absolute()
                .left(px(left))
                .top(px(top))
                .min_w(px(MIN_WIDTH * scale))
                .max_w(px(MAX_WIDTH * scale))
                .p(px(WIDGET_PAD * scale))
                .bg(bg)
                .text_color(fg)
                .font_family("Segoe UI")
                .text_size(px(FONT_SIZE * scale))
                .border(px(BORDER))
                .border_color(border)
                .rounded(px(RADIUS * scale))
                .shadow_lg()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .flex()
                .flex_col()
                .children(rows)
                .into_any_element(),
        )
    }
}

struct Begun {
    stamp: CodeActionStamp,
    selection: Selection,
    lsp: Option<Pending<Option<CodeActionResponse>>>,
    ext: Option<Task<Vec<CodeActionOrCommand>>>,
}

async fn await_begun(
    lsp: Option<Pending<Option<CodeActionResponse>>>,
    ext: Option<Task<Vec<CodeActionOrCommand>>>,
) -> Vec<(ActionSource, CodeActionOrCommand)> {
    let lsp_actions: Vec<(ActionSource, CodeActionOrCommand)> = match lsp {
        Some(p) => match p.await {
            Ok(Some(list)) => list
                .into_iter()
                .filter(|a| !is_disabled(a))
                .map(|a| (ActionSource::Lsp, a))
                .collect(),
            Ok(None) | Err(_) => Vec::new(),
        },
        None => Vec::new(),
    };
    let ext_actions: Vec<(ActionSource, CodeActionOrCommand)> = match ext {
        Some(t) => t
            .await
            .into_iter()
            .filter(|a| !is_disabled(a))
            .map(|a| (ActionSource::ExtHost, a))
            .collect(),
        None => Vec::new(),
    };
    let mut all = lsp_actions;
    all.extend(ext_actions);
    all
}

fn collect_ext_leases(actions: &[(ActionSource, CodeActionOrCommand)]) -> Vec<(u32, u32)> {
    let mut leases = Vec::new();
    for (src, item) in actions {
        if *src != ActionSource::ExtHost {
            continue;
        }
        if let CodeActionOrCommand::CodeAction(a) = item
            && let Some((handle, Some([session_id, _]), _)) = ext_convert::ext_code_action_meta(a)
        {
            let pair = (handle, session_id);
            if !leases.contains(&pair) {
                leases.push(pair);
            }
        }
    }
    leases
}

impl EditorView {
    fn is_code_action_stamp_current(&self, stamp: CodeActionStamp, cx: &App) -> bool {
        if self.state.buffer.version() != stamp.buf_version {
            return false;
        }
        if let Some((doc, lsp_version)) = stamp.lsp {
            let current = cx
                .try_global::<LanguageServersGlobal>()
                .and_then(|g| g.0.read(cx).server_for(doc).map(|(_, _, v)| v));
            if current != Some(lsp_version) {
                return false;
            }
        }
        true
    }

    /// Schedules a debounced (250 ms) codeAction request for the gutter light bulb.
    pub(crate) fn code_actions_schedule(&mut self, cx: &mut Context<Self>) {
        self.code_actions.request = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(DEBOUNCE_MS))
                .await;
            let Ok(Some(Begun { stamp, selection, lsp, ext })) =
                this.update(cx, |v, cx| v.begin_code_actions(CodeActionTriggerKind::AUTOMATIC, cx))
            else {
                return;
            };
            let actions = await_begun(lsp, ext).await;
            let _ = this.update(cx, |v, cx| v.finish_code_actions(stamp, selection, false, actions, cx));
        }));
    }

    /// Cursor moved or text changed: close menu, drop stale bulb on another line/edit, debounce a fresh query.
    pub(crate) fn code_actions_on_cursor_or_edit(&mut self, cx: &mut Context<Self>) {
        self.marker_on_cursor();
        self.code_actions.menu = None;
        let head_line = self.state.primary().head.line;
        let buf_version = self.state.buffer.version();
        let line_changed = self.code_actions.bulb.is_some_and(|b| b.line != head_line);
        let text_changed = self
            .code_actions
            .cached
            .as_ref()
            .is_some_and(|c| c.stamp.buf_version != buf_version);
        if line_changed || text_changed {
            self.code_actions.bulb = None;
            self.code_actions.bulb_bounds = None;
        }
        self.code_actions_schedule(cx);
    }

    /// `ctrl-.` or clicking the light bulb: opens the menu from cached actions if current, else requests immediately.
    pub(crate) fn code_actions_open(&mut self, cx: &mut Context<Self>) {
        self.suggest_close(cx);
        self.hints_close(cx);
        self.rename_close(cx);

        let selection = self.state.primary();
        if let Some(cached) = &self.code_actions.cached
            && self.is_code_action_stamp_current(cached.stamp, cx)
            && cached.selection == selection
            && !cached.actions.is_empty()
        {
            self.code_actions.menu = MenuModel::new(cached.actions.clone(), cached.stamp);
            cx.notify();
            return;
        }

        self.code_actions.request = None;
        let Some(Begun { stamp, selection, lsp, ext }) =
            self.begin_code_actions(CodeActionTriggerKind::INVOKED, cx)
        else {
            return;
        };
        self.code_actions.request = Some(cx.spawn(async move |this, cx| {
            let actions = await_begun(lsp, ext).await;
            let _ = this.update(cx, |v, cx| v.finish_code_actions(stamp, selection, true, actions, cx));
        }));
    }

    pub(crate) fn code_actions_close_menu(&mut self, cx: &mut Context<Self>) {
        if self.code_actions.menu.take().is_some() {
            cx.notify();
        }
    }

    /// Keys while the action menu is open; returns true when consumed.
    pub(crate) fn code_actions_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.code_actions.menu.as_mut() else {
            return false;
        };
        let n = menu.items.len();
        match key {
            "escape" | "ctrl-." => {
                self.code_actions.menu = None;
                cx.notify();
                true
            }
            "up" => {
                menu.focus = (menu.focus + n - 1) % n;
                cx.notify();
                true
            }
            "down" => {
                menu.focus = (menu.focus + 1) % n;
                cx.notify();
                true
            }
            "enter" => {
                let idx = menu.focus;
                self.choose_code_action(idx, cx);
                true
            }
            _ => {
                self.code_actions.menu = None;
                cx.notify();
                false
            }
        }
    }

    fn diagnostics_for_selection(&self, selection: Selection, cx: &App) -> Vec<Diagnostic> {
        let (Some(path), Some(lsp)) = (self.path.as_deref(), cx.try_global::<LanguageServersGlobal>()) else {
            return Vec::new();
        };
        let diags = lsp.0.read(cx);
        let store = diags.diagnostics();
        if selection.is_empty() {
            return store.at(path, selection.head).into_iter().cloned().collect();
        }
        let s0 = (selection.start().line, selection.start().column);
        let s1 = (selection.end().line, selection.end().column);
        store
            .for_path(path)
            .iter()
            .filter(|d| {
                let a = (d.range.start.line, d.range.start.character);
                let b = (d.range.end.line, d.range.end.character);
                let (d0, d1) = if a <= b { (a, b) } else { (b, a) };
                d0 <= s1 && s0 <= d1
            })
            .cloned()
            .collect()
    }

    /// Asks for the quick fixes over `range`; None when nothing provides code actions.
    pub(crate) fn request_quick_fixes(&mut self, range: edoctsur_text::Range, cx: &mut Context<Self>) -> Option<Task<QuickFixes>> {
        let selection = Selection { anchor: range.start, head: range.end };
        let only = Some(vec![CodeActionKind::QUICKFIX]);
        let Begun { stamp, lsp, ext, .. } = self.begin_code_actions_for(selection, only, CodeActionTriggerKind::INVOKED, cx)?;
        Some(cx.spawn(async move |_, _| {
            let mut actions = await_begun(lsp, ext).await;
            // A server may ignore `only`; the hover offers quick fixes and nothing else.
            actions.retain(|(_, a)| match a {
                CodeActionOrCommand::CodeAction(a) => {
                    a.kind.as_ref().is_some_and(|k| k.as_str() == "quickfix" || k.as_str().starts_with("quickfix."))
                }
                CodeActionOrCommand::Command(_) => false,
            });
            QuickFixes { stamp, actions }
        }))
    }

    pub(crate) fn open_quick_fixes(&mut self, fixes: QuickFixes, at: Position, cx: &mut Context<Self>) {
        self.suggest_close(cx);
        self.hints_close(cx);
        self.rename_close(cx);
        for (handle, cache_id) in std::mem::replace(&mut self.code_actions.hover_leases, collect_ext_leases(&fixes.actions)) {
            ext_languages::release_code_actions(handle, cache_id, cx);
        }
        self.code_actions.menu = MenuModel::new(fixes.actions, fixes.stamp).map(|m| MenuModel { at: Some(at), ..m });
        cx.notify();
    }

    fn begin_code_actions(&mut self, trigger_kind: CodeActionTriggerKind, cx: &mut Context<Self>) -> Option<Begun> {
        self.begin_code_actions_for(self.state.primary(), None, trigger_kind, cx)
    }

    fn begin_code_actions_for(
        &mut self,
        selection: Selection,
        only: Option<Vec<CodeActionKind>>,
        trigger_kind: CodeActionTriggerKind,
        cx: &mut Context<Self>,
    ) -> Option<Begun> {
        let diagnostics = self.diagnostics_for_selection(selection, cx);
        let start = selection.start();
        let end = selection.end();
        let ctx = CodeActionContext {
            diagnostics,
            only,
            trigger_kind: Some(trigger_kind),
        };

        let mut lsp_stamp: Option<(DocId, i32)> = None;
        let lsp = self
            .lsp_doc()
            .zip(self.path.as_deref())
            .and_then(|(doc, path)| {
                let lsp = cx.try_global::<LanguageServersGlobal>()?.0.clone();
                lsp.update(cx, |s, _| s.flush(doc));
                let (client, caps, lsp_version) = lsp.read(cx).server_for(doc)?;
                if !code_action_supported(&caps) {
                    return None;
                }
                lsp_stamp = Some((doc, lsp_version));
                Some(client.request::<CodeActionRequest>(CodeActionParams {
                    text_document: TextDocumentIdentifier { uri: path_to_uri(path) },
                    range: lsp_types::Range {
                        start: lsp_types::Position { line: start.line, character: start.column },
                        end: lsp_types::Position { line: end.line, character: end.column },
                    },
                    context: ctx.clone(),
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                }))
            });

        let has_ext = cx.try_global::<ExtHostGlobal>().is_some_and(|g| {
            let svc = g.0.read(cx);
            let scheme = self
                .ext_doc()
                .uri
                .get("scheme")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("file");
            svc.is_running()
                && !svc
                    .providers()
                    .matching(
                        ext_languages::ProviderKind::CodeAction,
                        scheme,
                        self.path.as_deref(),
                        &self.ext_doc().lang,
                    )
                    .is_empty()
        });
        let ext = has_ext.then(|| {
            ext_languages::code_actions(
                self.ext_doc(),
                edoctsur_text::Range { start, end },
                &ctx,
                cx,
            )
        });

        if lsp.is_none() && ext.is_none() {
            return None;
        }
        Some(Begun {
            stamp: CodeActionStamp {
                buf_version: self.state.buffer.version(),
                lsp: lsp_stamp,
            },
            selection,
            lsp,
            ext,
        })
    }

    fn finish_code_actions(
        &mut self,
        stamp: CodeActionStamp,
        selection: Selection,
        open_menu: bool,
        actions: Vec<(ActionSource, CodeActionOrCommand)>,
        cx: &mut Context<Self>,
    ) {
        if !self.is_code_action_stamp_current(stamp, cx) || self.state.primary() != selection {
            for (handle, cache_id) in collect_ext_leases(&actions) {
                ext_languages::release_code_actions(handle, cache_id, cx);
            }
            return;
        }
        if let Some(prev) = self.code_actions.cached.take() {
            for (handle, cache_id) in prev.ext_leases {
                ext_languages::release_code_actions(handle, cache_id, cx);
            }
        }
        let raw: Vec<CodeActionOrCommand> = actions.iter().map(|(_, a)| a.clone()).collect();
        self.code_actions.bulb = bulb_kind(&raw).map(|kind| Bulb {
            line: selection.head.line,
            kind,
        });
        if self.code_actions.bulb.is_none() {
            self.code_actions.bulb_bounds = None;
        }
        if open_menu {
            self.code_actions.menu = MenuModel::new(actions.clone(), stamp);
        }
        let ext_leases = collect_ext_leases(&actions);
        self.code_actions.cached = Some(CachedActions { stamp, selection, actions, ext_leases });
        cx.notify();
    }

    /// Resolves the chosen action if it has no edit, applies its WorkspaceEdit, then runs its command.
    fn choose_code_action(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(menu) = self.code_actions.menu.take() else { return };
        cx.notify();
        let Some(item) = menu.items.into_iter().nth(idx) else { return };
        let stamp = menu.stamp;
        if !self.is_code_action_stamp_current(stamp, cx) {
            return;
        }
        let chosen = item.action;

        match item.source {
            ActionSource::Lsp => {
                let Some((doc, _)) = stamp.lsp else { return };
                let Some(lsp) = cx.try_global::<LanguageServersGlobal>().map(|g| g.0.clone()) else { return };
                let (server, server_id) = {
                    let s = lsp.read(cx);
                    (s.server_for(doc), s.server_id_for(doc))
                };
                let Some((client, caps, _)) = server else { return };
                let resolve_supported = code_action_resolve_supported(&caps);

                cx.spawn(async move |this, cx| {
                    let (edit, command) = match chosen {
                        CodeActionOrCommand::Command(cmd) => (None, Some(cmd)),
                        CodeActionOrCommand::CodeAction(action) => {
                            let orig_command = action.command.clone();
                            let action = if action.edit.is_none() && resolve_supported {
                                match client.request::<CodeActionResolveRequest>(action).await {
                                    Ok(resolved) => resolved,
                                    Err(err) => {
                                        if let Some(id) = server_id {
                                            lsp.update(cx, |s, cx| {
                                                s.log_output(id, format!("codeAction/resolve failed: {err}"), cx);
                                            });
                                        }
                                        return;
                                    }
                                }
                            } else {
                                action
                            };
                            (action.edit, action.command.or(orig_command))
                        }
                    };

                    let Ok(true) = this.update(cx, |v, cx| v.is_code_action_stamp_current(stamp, cx)) else {
                        return;
                    };

                    if let Some(edit) = edit {
                        // Apply outside any update of this view because apply_workspace_edit updates open views.
                        let outcome = cx.update(|cx| apply_workspace_edit(edit, cx));
                        if let Err(reason) = outcome {
                            if let Some(id) = server_id {
                                lsp.update(cx, |s, cx| {
                                    s.log_output(id, format!("code action edit rejected: {reason}"), cx);
                                });
                            }
                            return;
                        }
                        lsp.update(cx, |s, _| s.flush(doc));
                    }

                    if let Some(cmd) = command {
                        let reply = client
                            .request::<ExecuteCommand>(ExecuteCommandParams {
                                command: cmd.command,
                                arguments: cmd.arguments.unwrap_or_default(),
                                work_done_progress_params: Default::default(),
                            })
                            .await;
                        if let Err(err) = reply
                            && let Some(id) = server_id
                        {
                            lsp.update(cx, |s, cx| {
                                s.log_output(id, format!("workspace/executeCommand failed: {err}"), cx);
                            });
                        }
                    }
                })
                .detach();
            }
            ActionSource::ExtHost => {
                let resolve_task = match &chosen {
                    CodeActionOrCommand::CodeAction(action) if action.edit.is_none() => {
                        ext_convert::ext_code_action_meta(action).and_then(|(handle, cache_id, supports)| {
                            (supports)
                                .then(|| cache_id.map(|cid| ext_languages::resolve_code_action(handle, cid, cx)))
                                .flatten()
                        })
                    }
                    _ => None,
                };
                cx.spawn(async move |this, cx| {
                    let (edit, command) = match chosen {
                        CodeActionOrCommand::Command(cmd) => (None, Some(cmd)),
                        CodeActionOrCommand::CodeAction(action) => {
                            let (mut edit, mut command) = (action.edit, action.command);
                            if let Some(task) = resolve_task
                                && let Some((res_edit, res_cmd)) = task.await
                            {
                                if res_edit.is_some() {
                                    edit = res_edit;
                                }
                                if res_cmd.is_some() {
                                    command = res_cmd;
                                }
                            }
                            (edit, command)
                        }
                    };

                    let Ok(true) = this.update(cx, |v, cx| v.is_code_action_stamp_current(stamp, cx)) else {
                        return;
                    };

                    if let Some(edit) = edit {
                        let _ = cx.update(|cx| apply_workspace_edit(edit, cx));
                    }

                    if let Some(cmd) = command {
                        cx.update(|cx| {
                            if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
                                let args = cmd.arguments.unwrap_or_default();
                                crate::exthost::ExtHostService::execute_command(&eh, cmd.command, args, cx);
                            }
                        });
                    }
                })
                .detach();
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn code_action_bulb(&self) -> Option<Bulb> {
        self.code_actions.bulb
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Workbench;
    use crate::editor_view::EditorView;
    use crate::lsp::test_support::{count_method, read_log, wait_until_vcx, with_syntax, write_script};
    use crate::lsp::{LanguageServers, LanguageServersGlobal};
    use edoctsur_editor::EditorState;
    use edoctsur_lsp::uri::path_to_uri;
    use edoctsur_text::Position;
    use gpui::{AppContext, Entity, TestAppContext, VisualContext, VisualTestContext};
    use lsp_types::{CodeAction, CodeActionKind};
    use serde_json::{Value, json};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    const TEXT: &str = "fn main() {\n    let x = 1;\n    let y = 2;\n}\n";

    fn script(caps: Value, steps: Vec<Value>) -> Value {
        let mut s = vec![
            json!({"expect": "initialize"}),
            json!({"reply": {"capabilities": caps}}),
            json!({"expect": "initialized"}),
            json!({"expect": "textDocument/didOpen"}),
        ];
        s.extend(steps);
        s.extend([
            json!({"expect": "shutdown"}),
            json!({"reply": null}),
            json!({"expect": "exit"}),
            json!({"exit": 0}),
        ]);
        Value::Array(s)
    }

    fn ready(
        view: &Entity<EditorView>,
        servers: &Entity<LanguageServers>,
        log: &Path,
        vcx: &mut VisualTestContext,
    ) {
        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(log, "textDocument/didOpen") >= 1
        });
    }

    fn boot<'a>(
        cx: &'a mut TestAppContext,
        dir: &Path,
        caps: Value,
        steps: Vec<Value>,
    ) -> (Entity<EditorView>, &'a mut VisualTestContext, PathBuf, Entity<LanguageServers>, PathBuf) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let file = dir.join("a.rs");
        std::fs::write(&file, TEXT).unwrap();
        let (cmd, log) = write_script(dir, "code_actions.json", script(caps, steps));
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));
        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));
        vcx.focus(&view);
        ready(&view, &servers, &log, vcx);
        (view, vcx, log, servers, file)
    }

    fn finish(servers: &Entity<LanguageServers>, vcx: &mut VisualTestContext) {
        futures::executor::block_on(servers.update(vcx, |s, _| s.shutdown()));
    }

    fn requests(log: &Path, method: &str) -> Vec<Value> {
        read_log(log).into_iter().filter(|m| m["method"] == method).collect()
    }

    #[test]
    fn capabilities_advertise_code_action_kinds_preferred_and_resolve_edit() {
        let caps = edoctsur_lsp::client::capabilities();
        let ca = caps
            .text_document
            .unwrap()
            .code_action
            .expect("code_action capability");
        assert_eq!(ca.is_preferred_support, Some(true));
        assert_eq!(ca.data_support, Some(true));
        assert_eq!(ca.resolve_support.unwrap().properties, vec!["edit".to_string()]);
        let kinds = ca.code_action_literal_support.unwrap().code_action_kind.value_set;
        for kind in [
            CodeActionKind::EMPTY,
            CodeActionKind::QUICKFIX,
            CodeActionKind::REFACTOR,
            CodeActionKind::REFACTOR_EXTRACT,
            CodeActionKind::REFACTOR_INLINE,
            CodeActionKind::REFACTOR_REWRITE,
            CodeActionKind::SOURCE,
            CodeActionKind::SOURCE_ORGANIZE_IMPORTS,
            CodeActionKind::SOURCE_FIX_ALL,
        ] {
            assert!(kinds.iter().any(|k| k == kind.as_str()), "missing kind {}", kind.as_str());
        }
    }

    #[test]
    fn menu_groups_by_kind_and_prefers_preferred_quick_fix() {
        let action = |title: &str, kind: CodeActionKind, preferred: bool| {
            CodeActionOrCommand::CodeAction(CodeAction {
                title: title.into(),
                kind: Some(kind),
                is_preferred: preferred.then_some(true),
                ..Default::default()
            })
        };
        let list = vec![
            action("Organize imports", CodeActionKind::SOURCE_ORGANIZE_IMPORTS, false),
            action("Extract fn", CodeActionKind::REFACTOR_EXTRACT, false),
            action("Regular fix", CodeActionKind::QUICKFIX, false),
            action("Preferred fix", CodeActionKind::QUICKFIX, true),
        ];
        assert_eq!(bulb_kind(&list), Some(BulbKind::AutoFix));
        let tagged: Vec<_> = list.into_iter().map(|a| (ActionSource::Lsp, a)).collect();
        let (items, groups) = MenuModel::group_actions(tagged);
        let labels: Vec<&str> = groups.iter().map(|(g, _)| g.label()).collect();
        assert_eq!(labels, vec!["Quick Fix", "Refactor", "Source"]);
        let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, vec!["Preferred fix", "Regular fix", "Extract fn", "Organize imports"]);
    }

    #[gpui::test]
    fn bulb_shows_for_quick_fixes_at_the_cursor_and_hides_when_none(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let uri = path_to_uri(&file);
        let diag = json!({
            "range": {"start": {"line": 1, "character": 8}, "end": {"line": 1, "character": 9}},
            "severity": 2,
            "message": "unused variable: `x`"
        });
        let (view, vcx, log, servers, _) = boot(
            cx,
            dir.path(),
            json!({"codeActionProvider": true}),
            vec![
                json!({"send": {
                    "jsonrpc": "2.0",
                    "method": "textDocument/publishDiagnostics",
                    "params": {"uri": uri.as_str(), "diagnostics": [diag]}
                }}),
                json!({"expect": "textDocument/codeAction"}),
                json!({"reply": [
                    {"title": "Prefix with underscore", "kind": "quickfix"}
                ]}),
                json!({"expect": "textDocument/codeAction"}),
                json!({"reply": [
                    {"title": "Auto fix", "kind": "quickfix", "isPreferred": true},
                    {"title": "Extract function", "kind": "refactor.extract"},
                    {"title": "Organize imports", "kind": "source.organizeImports"}
                ]}),
                json!({"expect": "textDocument/codeAction"}),
                json!({"reply": []}),
            ],
        );

        // Wait for diagnostics to arrive before moving the cursor.
        wait_until_vcx(vcx, |vcx| {
            servers.read_with(vcx, |s, _| !s.diagnostics().for_path(&file).is_empty())
        });

        // Move cursor onto diagnostic on line 1; must wait 250 ms before requesting.
        view.update(vcx, |v, cx| v.reveal_position(Position { line: 1, column: 8 }, cx));
        vcx.run_until_parked();
        vcx.background_executor.advance_clock(Duration::from_millis(249));
        vcx.run_until_parked();
        std::thread::sleep(Duration::from_millis(50));
        assert!(requests(&log, "textDocument/codeAction").is_empty(), "must debounce 250 ms");

        vcx.background_executor.advance_clock(Duration::from_millis(1));
        wait_until_vcx(vcx, |vcx| view.read_with(vcx, |v, _| v.code_action_bulb().is_some()));
        assert_eq!(
            view.read_with(vcx, |v, _| v.code_action_bulb()),
            Some(Bulb { line: 1, kind: BulbKind::QuickFix })
        );
        let reqs = requests(&log, "textDocument/codeAction");
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0]["params"]["context"]["diagnostics"].as_array().unwrap().len(), 1);
        assert_eq!(reqs[0]["params"]["context"]["diagnostics"][0]["message"], "unused variable: `x`");

        // Moving to another column on line 1 triggers a preferred quick fix -> lightbulb-autofix.
        view.update(vcx, |v, cx| v.reveal_position(Position { line: 1, column: 9 }, cx));
        vcx.background_executor.advance_clock(Duration::from_millis(250));
        wait_until_vcx(vcx, |vcx| {
            view.read_with(vcx, |v, _| v.code_action_bulb() == Some(Bulb { line: 1, kind: BulbKind::AutoFix }))
        });
        vcx.run_until_parked();

        // Clicking the bulb opens the grouped menu (Quick Fix, Refactor, Source).
        let bulb_rect = view.read_with(vcx, |v, _| v.code_actions.bulb_bounds).expect("bulb painted");
        let text_left = view.read_with(vcx, |v, _| v.editor_bounds().left() + gpui::px(v.editor_gutter()));
        assert!(bulb_rect.left() >= text_left, "in the indent of its line, not the gutter: {bulb_rect:?}");
        vcx.simulate_click(bulb_rect.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("code-actions-widget").is_some(), "menu opens on bulb click");
        assert!(vcx.debug_bounds("code-action-group:Quick Fix").is_some());
        assert!(vcx.debug_bounds("code-action-group:Refactor").is_some());
        assert!(vcx.debug_bounds("code-action-group:Source").is_some());

        // Move cursor to line 2 with no quick fixes -> bulb hides.
        view.update(vcx, |v, cx| v.reveal_position(Position { line: 2, column: 4 }, cx));
        vcx.background_executor.advance_clock(Duration::from_millis(250));
        wait_until_vcx(vcx, |_| requests(&log, "textDocument/codeAction").len() == 3);
        vcx.run_until_parked();
        assert_eq!(view.read_with(vcx, |v, _| v.code_action_bulb()), None);

        finish(&servers, vcx);
    }

    #[gpui::test]
    fn choosing_an_action_applies_its_edit_then_runs_its_command(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let uri = path_to_uri(&file);
        let (view, vcx, log, servers, _) = boot(
            cx,
            dir.path(),
            json!({"codeActionProvider": true}),
            vec![
                json!({"expect": "textDocument/codeAction"}),
                json!({"reply": [
                    {
                        "title": "Rename x to _x",
                        "kind": "quickfix",
                        "edit": {
                            "changes": {
                                uri.as_str(): [{
                                    "range": {"start": {"line": 1, "character": 8}, "end": {"line": 1, "character": 9}},
                                    "newText": "_x"
                                }]
                            }
                        },
                        "command": {
                            "title": "Post fix",
                            "command": "demo.postFix",
                            "arguments": ["ok", 1]
                        }
                    }
                ]}),
                json!({"expect": "workspace/executeCommand"}),
                json!({"reply": null}),
            ],
        );

        view.update(vcx, |v, cx| v.reveal_position(Position { line: 1, column: 8 }, cx));
        vcx.simulate_keystrokes("ctrl-.");
        wait_until_vcx(vcx, |vcx| vcx.debug_bounds("code-actions-widget").is_some());
        vcx.simulate_keystrokes("enter");

        wait_until_vcx(vcx, |_| count_method(&log, "workspace/executeCommand") == 1);
        assert_eq!(
            view.read_with(vcx, |v, _| v.full_text()),
            "fn main() {\n    let _x = 1;\n    let y = 2;\n}\n"
        );
        assert!(vcx.debug_bounds("code-actions-widget").is_none(), "menu closes after choosing");

        let msgs = read_log(&log);
        let change_idx = msgs.iter().position(|m| m["method"] == "textDocument/didChange").expect("didChange sent");
        let exec_idx = msgs.iter().position(|m| m["method"] == "workspace/executeCommand").expect("executeCommand sent");
        assert!(change_idx < exec_idx, "edit must be applied before executeCommand");
        assert_eq!(msgs[exec_idx]["params"]["command"], "demo.postFix");
        assert_eq!(msgs[exec_idx]["params"]["arguments"], json!(["ok", 1]));

        finish(&servers, vcx);
    }

    #[gpui::test]
    fn an_action_without_edit_is_resolved_first(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let uri = path_to_uri(&file);
        let (view, vcx, log, servers, _) = boot(
            cx,
            dir.path(),
            json!({"codeActionProvider": {"resolveProvider": true}}),
            vec![
                json!({"expect": "textDocument/codeAction"}),
                json!({"reply": [
                    {
                        "title": "Lazy quick fix",
                        "kind": "quickfix",
                        "data": {"fixId": 42}
                    }
                ]}),
                json!({"expect": "codeAction/resolve"}),
                json!({"reply": {
                    "title": "Lazy quick fix",
                    "kind": "quickfix",
                    "data": {"fixId": 42},
                    "edit": {
                        "changes": {
                            uri.as_str(): [{
                                "range": {"start": {"line": 1, "character": 12}, "end": {"line": 1, "character": 13}},
                                "newText": "99"
                            }]
                        }
                    }
                }}),
            ],
        );

        view.update(vcx, |v, cx| v.reveal_position(Position { line: 1, column: 8 }, cx));
        vcx.simulate_keystrokes("ctrl-.");
        wait_until_vcx(vcx, |vcx| vcx.debug_bounds("code-actions-widget").is_some());
        vcx.simulate_keystrokes("enter");

        wait_until_vcx(vcx, |vcx| {
            view.read_with(vcx, |v, _| v.full_text() == "fn main() {\n    let x = 99;\n    let y = 2;\n}\n")
        });
        let resolves = requests(&log, "codeAction/resolve");
        assert_eq!(resolves.len(), 1);
        assert_eq!(resolves[0]["params"]["data"], json!({"fixId": 42}));

        finish(&servers, vcx);
    }

    #[gpui::test]
    fn server_apply_edit_during_execute_command_is_applied_and_answered_applied_true(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        std::fs::write(&file, TEXT).unwrap();
        let uri = path_to_uri(&file);

        let (cmd, log) = write_script(
            dir.path(),
            "exec_apply.json",
            script(
                json!({"codeActionProvider": true}),
                vec![
                    json!({"expect": "textDocument/codeAction"}),
                    json!({"reply": [
                        {
                            "title": "Run server fix",
                            "kind": "quickfix",
                            "command": {"title": "Run server fix", "command": "demo.applyFix", "arguments": [7]}
                        }
                    ]}),
                    json!({"expect": "workspace/executeCommand"}),
                    json!({"send": {
                        "jsonrpc": "2.0",
                        "id": 99,
                        "method": "workspace/applyEdit",
                        "params": {
                            "label": "server fix",
                            "edit": {
                                "changes": {
                                    uri.as_str(): [{
                                        "range": {"start": {"line": 2, "character": 8}, "end": {"line": 2, "character": 9}},
                                        "newText": "_y"
                                    }]
                                }
                            }
                        }
                    }}),
                    json!({"reply": null}),
                ],
            ),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
            wb.open_path(file.clone(), false, window, cx);
            wb
        });
        let view = wb.read_with(vcx, |wb, _| wb.area.active_view().unwrap().clone());
        ready(&view, &servers, &log, vcx);
        vcx.focus(&view);
        view.update(vcx, |v, cx| v.reveal_position(Position { line: 2, column: 8 }, cx));

        vcx.simulate_keystrokes("ctrl-.");
        wait_until_vcx(vcx, |vcx| vcx.debug_bounds("code-actions-widget").is_some());
        vcx.simulate_keystrokes("enter");

        wait_until_vcx(vcx, |vcx| {
            view.read_with(vcx, |v, _| v.full_text() == "fn main() {\n    let x = 1;\n    let _y = 2;\n}\n")
        });

        finish(&servers, vcx);

        let msgs = read_log(&log);
        let apply_resp = msgs
            .iter()
            .find(|m| m.get("id") == Some(&json!(99)))
            .expect("workspace/applyEdit response logged");
        assert_eq!(apply_resp["result"]["applied"], true);
    }
}
