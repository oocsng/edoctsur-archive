//! Editor hover widget: diagnostics and LSP `textDocument/hover` rendered with Markdown.
use crate::code_actions::QuickFixes;
use crate::colors::color;
use crate::settings::HoverSettings;
use crate::editor_view::{EditorFont, EditorView, scrollbar_width};
use crate::lsp::LanguageServersGlobal;
use crate::markdown;
use crate::marker_nav::{MarkerRequest, range_of, severity_rank};
use crate::scale::ui_scale;
use crate::title_bar::shortcut_text;
use edoctsur_text::Position;
use std::time::Duration;
use gpui::{deferred, StyledText, TextRun, 
    AnyElement, App, Bounds, Context, Entity, Focusable, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Point, StatefulInteractiveElement, Styled, Task, Window, canvas, div, px,
};
use lsp_types::{
    Diagnostic, Hover, HoverContents, HoverProviderCapability, MarkedString, MarkupKind,
    NumberOrString, ServerCapabilities,
};
use std::cell::Cell;
use std::rc::Rc;

// source: .cache/code-oss/src/vs/editor/contrib/hover/browser/hover.css
const HOVER_BORDER_WIDTH: f32 = 1.0;
// source: .cache/code-oss/src/vs/editor/contrib/hover/browser/hover.css
const HOVER_BORDER_RADIUS: f32 = 8.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const HOVER_PAD_Y: f32 = 4.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const HOVER_PAD_X: f32 = 8.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const HOVER_MAX_WIDTH: f32 = 500.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const HOVER_RULE_HEIGHT: f32 = 1.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css
const HOVER_LINE_HEIGHT_EM: f32 = 1.5;
// source: .cache/code-oss/src/vs/editor/contrib/hover/browser/contentHoverWidget.ts
const HOVER_MIN_MAX_HEIGHT: f32 = 250.0;

const HOVER_BODY_FONT_SIZE: f32 = 13.0;
const HOVER_GAP: f32 = 2.0;
// source: .cache/code-oss/src/vs/base/browser/ui/hover/hoverWidget.css (.hover-row.status-bar)
const STATUS_ROW_FONT_SIZE: f32 = 12.0;
const STATUS_ROW_LINE_HEIGHT: f32 = 22.0;
const STATUS_ROW_ACTION_GAP: f32 = 16.0;
// source: markerHoverParticipant.ts
const QUICK_FIX_CHECK_DELAY_MS: u64 = 200;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HoverAnchor {
    pub position: Position,
    pub col_start: u32,
    pub col_end: u32,
    pub left: f32,
    pub top: f32,
    pub line_height: f32,
}

impl HoverAnchor {
    fn same_span(&self, other: &Self) -> bool {
        self.position.line == other.position.line
            && self.col_start == other.col_start
            && self.col_end == other.col_end
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HoverDiagnostic {
    pub message: String,
    pub source_code: Option<String>,
}

impl HoverDiagnostic {
    pub(crate) fn from_lsp(d: &Diagnostic) -> Self {
        let source = d.source.as_deref().filter(|s| !s.is_empty());
        let code = d.code.as_ref().and_then(|c| {
            let s = match c {
                NumberOrString::Number(n) => n.to_string(),
                NumberOrString::String(s) => s.clone(),
            };
            (!s.is_empty()).then_some(s)
        });
        let source_code = match (source, code.as_deref()) {
            (Some(s), Some(c)) => Some(format!("{s}({c})")),
            (Some(s), None) => Some(s.to_string()),
            (None, Some(c)) => Some(format!("({c})")),
            (None, None) => None,
        };
        Self {
            message: d.message.clone(),
            source_code,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HoverContent {
    Markdown(String),
    PlainText(String),
}

// Code-OSS `resizableContentWidget.ts`: room a hover leaves at the window's top and bottom.
const TOP_HEIGHT: f32 = 30.0;
const BOTTOM_HEIGHT: f32 = 24.0;

/// Code-OSS `_findPositionPreference`: the preferred side if it fits there, else the other one if it fits,
/// else whichever has more room (ties go to the preferred side).
fn hover_goes_above(height: f32, space_above: f32, space_below: f32, prefer_above: bool) -> bool {
    if prefer_above {
        space_above >= height || space_above >= space_below
    } else {
        !(space_below >= height || space_below >= space_above)
    }
}

pub(crate) fn hover_supported(caps: &ServerCapabilities) -> bool {
    matches!(
        caps.hover_provider,
        Some(HoverProviderCapability::Simple(true) | HoverProviderCapability::Options(_))
    )
}

fn marked_string_to_content(ms: &MarkedString) -> Option<HoverContent> {
    match ms {
        MarkedString::String(s) => (!s.trim().is_empty()).then(|| HoverContent::Markdown(s.clone())),
        MarkedString::LanguageString(ls) => {
            (!ls.value.trim().is_empty()).then(|| {
                HoverContent::Markdown(format!("```{}\n{}\n```", ls.language, ls.value))
            })
        }
    }
}

pub(crate) fn extract_hover_contents(hover: &Hover) -> Vec<HoverContent> {
    match &hover.contents {
        HoverContents::Scalar(ms) => marked_string_to_content(ms).into_iter().collect(),
        HoverContents::Array(items) => items.iter().filter_map(marked_string_to_content).collect(),
        HoverContents::Markup(mc) => {
            if mc.value.trim().is_empty() {
                Vec::new()
            } else if mc.kind == MarkupKind::PlainText {
                vec![HoverContent::PlainText(mc.value.clone())]
            } else {
                vec![HoverContent::Markdown(mc.value.clone())]
            }
        }
    }
}

/// The marker the status row acts on, and what the search for its quick fixes has found.
struct MarkerStatus {
    diag: Diagnostic,
    fix: QuickFix,
}

enum QuickFix {
    Pending,
    Checking,
    None,
    Ready(QuickFixes),
}

#[derive(Clone, Copy, PartialEq)]
enum StatusItem {
    ViewProblem,
    QuickFix,
    Message,
}

struct ActiveHover {
    anchor: HoverAnchor,
    diagnostics: Vec<HoverDiagnostic>,
    contents: Vec<HoverContent>,
}

impl ActiveHover {
    fn estimated_height(&self, status: bool, scale: f32, inner_w: f32, code_font: &EditorFont) -> f32 {
        let body_size = HOVER_BODY_FONT_SIZE * scale;
        let body_lh = body_size * HOVER_LINE_HEIGHT_EM;
        let char_w = (body_size * 0.55).max(1.0);
        let mut h = HOVER_BORDER_WIDTH * 2.0;
        if status {
            h += STATUS_ROW_LINE_HEIGHT * scale + HOVER_RULE_HEIGHT;
        }

        if !self.diagnostics.is_empty() {
            h += HOVER_PAD_Y * 2.0 * scale;
            for (i, d) in self.diagnostics.iter().enumerate() {
                if i > 0 {
                    h += 4.0 * scale;
                }
                let chars = d.message.chars().count()
                    + d.source_code.as_ref().map_or(0, |s| s.chars().count() + 1);
                let lines = ((chars as f32 * code_font.size * 0.55) / inner_w).ceil().max(1.0)
                    + d.message.matches('\n').count() as f32;
                h += lines * code_font.line_height;
            }
        }

        if !self.diagnostics.is_empty() && !self.contents.is_empty() {
            h += HOVER_RULE_HEIGHT;
        }

        for (i, c) in self.contents.iter().enumerate() {
            if i > 0 {
                h += HOVER_RULE_HEIGHT;
            }
            h += HOVER_PAD_Y * 2.0 * scale;
            h += match c {
                HoverContent::Markdown(md) => markdown::estimate_height(md, inner_w, scale, code_font),
                HoverContent::PlainText(text) => {
                    let lines: f32 = text
                        .lines()
                        .map(|l| ((l.chars().count().max(1) as f32 * char_w) / inner_w).ceil().max(1.0))
                        .sum();
                    lines.max(1.0) * body_lh
                }
            };
        }
        h
    }
}

impl EditorView {
    /// The texts of the marker status row, left to right.
    #[cfg(test)]
    pub(crate) fn hover_status_labels(&self, cx: &App) -> Vec<String> {
        self.hover.status_items(cx).into_iter().map(|(_, label)| label).collect()
    }

    /// Starts the status row for the most severe marker at `position`, and the search for its quick fixes.
    pub(crate) fn hover_status_start(&mut self, position: Position, cx: &mut Context<Self>) {
        let Some(diag) = self.path.as_deref().and_then(|path| {
            let lsp = cx.try_global::<LanguageServersGlobal>()?;
            lsp.0.read(cx).diagnostics().at(path, position).into_iter().min_by_key(|d| severity_rank(d)).cloned()
        }) else {
            return;
        };
        let (start, end) = range_of(&diag);
        let range = edoctsur_text::Range {
            start: Position { line: start.0, column: start.1 },
            end: Position { line: end.0, column: end.1 },
        };
        let request = self.request_quick_fixes(range, cx);
        // A marker known to have none says so at once, and only changes if one turns up.
        let known_none = self.hover.without_fixes.as_ref() == Some(&diag);
        let fix = if request.is_none() || known_none { QuickFix::None } else { QuickFix::Pending };
        self.hover.status = Some(MarkerStatus { diag, fix });
        let Some(request) = request else { return };
        let generation = self.hover.generation();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(QUICK_FIX_CHECK_DELAY_MS)).await;
            let _ = this.update(cx, |v, cx| {
                if v.hover.generation == generation
                    && let Some(status) = v.hover.status.as_mut()
                    && matches!(status.fix, QuickFix::Pending)
                {
                    status.fix = QuickFix::Checking;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let fixes = request.await;
            let _ = this.update(cx, |v, cx| {
                let current = v.hover.generation == generation;
                let Some(status) = v.hover.status.as_mut().filter(|_| current) else { return fixes.release(cx) };
                if fixes.is_empty() {
                    status.fix = QuickFix::None;
                    v.hover.without_fixes = Some(status.diag.clone());
                } else {
                    status.fix = QuickFix::Ready(fixes);
                    v.hover.without_fixes = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn hover_view_problem(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(diag) = self.hover.status.as_ref().map(|s| s.diag.clone()) else { return };
        self.hover.hide(cx);
        window.focus(&self.focus_handle(cx), cx);
        cx.emit(MarkerRequest::ShowAt(Box::new(diag)));
    }

    fn hover_quick_fix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(MarkerStatus { diag, fix: QuickFix::Ready(fixes) }) = self.hover.status.take() else { return };
        self.hover.hide(cx);
        window.focus(&self.focus_handle(cx), cx);
        let (start, _) = range_of(&diag);
        self.open_quick_fixes(fixes, Position { line: start.0, column: start.1 }, cx);
    }
}

#[derive(Default)]
pub(crate) struct HoverState {
    generation: u64,
    pending_anchor: Option<HoverAnchor>,
    active: Option<ActiveHover>,
    widget_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    task: Option<Task<()>>,
    status: Option<MarkerStatus>,
    /// The last marker that had no quick fixes (Code-OSS `recentMarkerCodeActionsInfo`).
    without_fixes: Option<Diagnostic>,
}

impl HoverState {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.active.is_some()
    }

    pub(crate) fn contains_point(&self, p: Point<Pixels>) -> bool {
        self.active.is_some() && self.widget_bounds.get().is_some_and(|b| b.contains(&p))
    }

    pub(crate) fn matches_active(&self, anchor: &HoverAnchor) -> bool {
        self.active.as_ref().is_some_and(|a| a.anchor.same_span(anchor))
    }

    pub(crate) fn matches_pending(&self, anchor: &HoverAnchor) -> bool {
        self.pending_anchor.as_ref().is_some_and(|a| a.same_span(anchor))
    }

    fn drop_status(&mut self, cx: &mut App) {
        if let Some(MarkerStatus { fix: QuickFix::Ready(fixes), .. }) = self.status.take() {
            fixes.release(cx);
        }
    }

    fn status_items(&self, cx: &App) -> Vec<(StatusItem, String)> {
        let Some(status) = self.status.as_ref().filter(|_| self.active.is_some()) else { return Vec::new() };
        let label = |text: &str, command: &str| {
            let keys = shortcut_text(command, cx);
            if keys.is_empty() { text.to_string() } else { format!("{text} ({keys})") }
        };
        let mut items = Vec::new();
        if severity_rank(&status.diag) < 3 {
            items.push((StatusItem::ViewProblem, label("View Problem", "editor.action.marker.next")));
        }
        items.push(match status.fix {
            QuickFix::Pending => (StatusItem::Message, "\u{a0}".into()),
            QuickFix::Checking => (StatusItem::Message, "Checking for quick fixes...".into()),
            QuickFix::None => (StatusItem::Message, "No quick fixes available".into()),
            QuickFix::Ready(_) => (StatusItem::QuickFix, label("Quick Fix...", "editor.action.quickFix")),
        });
        items
    }

    pub(crate) fn start_pending(&mut self, anchor: HoverAnchor, cx: &mut Context<EditorView>) -> u64 {
        self.drop_status(cx);
        self.generation = self.generation.wrapping_add(1);
        self.task = None;
        self.pending_anchor = Some(anchor);
        if self.active.take().is_some() {
            self.widget_bounds.set(None);
            cx.notify();
        }
        self.generation
    }

    pub(crate) fn set_task(&mut self, task: Task<()>) {
        self.task = Some(task);
    }

    pub(crate) fn show(
        &mut self,
        anchor: HoverAnchor,
        diagnostics: Vec<HoverDiagnostic>,
        contents: Vec<HoverContent>,
        cx: &mut Context<EditorView>,
    ) {
        if diagnostics.is_empty() && contents.is_empty() {
            return;
        }
        self.pending_anchor = None;
        self.active = Some(ActiveHover { anchor, diagnostics, contents });
        cx.notify();
    }

    pub(crate) fn hide(&mut self, cx: &mut Context<EditorView>) {
        self.drop_status(cx);
        self.generation = self.generation.wrapping_add(1);
        self.task = None;
        self.pending_anchor = None;
        self.widget_bounds.set(None);
        if self.active.take().is_some() {
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(crate) fn diagnostic_messages(&self) -> Vec<String> {
        self.active
            .as_ref()
            .map(|a| a.diagnostics.iter().map(|d| d.message.clone()).collect())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn content_texts(&self) -> Vec<String> {
        self.active
            .as_ref()
            .map(|a| {
                a.contents
                    .iter()
                    .map(|c| match c {
                        HoverContent::Markdown(s) | HoverContent::PlainText(s) => s.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn hover_contents(&self) -> Vec<HoverContent> {
        self.active
            .as_ref()
            .map(|a| a.contents.clone())
            .unwrap_or_default()
    }

    pub(crate) fn render(
        &self,
        editor_bounds: Bounds<Pixels>,
        window_height: f32,
        code_font: &EditorFont,
        view: Entity<EditorView>,
        cx: &App,
    ) -> Option<AnyElement> {
        let active = self.active.as_ref()?;
        let scale = ui_scale(cx);
        let bg = color(cx, "editorHoverWidget.background");
        let border = color(cx, "editorHoverWidget.border");
        let fg = color(cx, "editorHoverWidget.foreground");

        let editor_w = (f32::from(editor_bounds.size.width) - scrollbar_width(scale)).max(120.0);
        let editor_h = f32::from(editor_bounds.size.height);
        let max_w = (HOVER_MAX_WIDTH * scale).min((editor_w - 8.0 * scale).max(120.0));
        let max_h_cap = (editor_h * 0.25).max(HOVER_MIN_MAX_HEIGHT * scale);

        let gap = HOVER_GAP * scale;
        // Measured from the window, not the editor: a hover may cover the tabs above it.
        let line_top = f32::from(editor_bounds.origin.y) + active.anchor.top;
        let space_above = (line_top - TOP_HEIGHT * scale).max(0.0);
        let space_below = (window_height - line_top - active.anchor.line_height - BOTTOM_HEIGHT * scale).max(0.0);
        let inner_w = (max_w - HOVER_PAD_X * 2.0 * scale - HOVER_BORDER_WIDTH * 2.0).max(80.0);
        let status = self.status_items(cx);
        let est_h = active.estimated_height(!status.is_empty(), scale, inner_w, code_font).min(max_h_cap);
        let prefer_above = cx.try_global::<HoverSettings>().copied().unwrap_or_default().above;
        let place_above = hover_goes_above(est_h, space_above, space_below, prefer_above);
        let max_h = (if place_above { space_above } else { space_below })
            .min(max_h_cap)
            .max(24.0 * scale);
        let left = if active.anchor.left + max_w <= editor_w {
            active.anchor.left.max(0.0)
        } else {
            (editor_w - max_w).max(0.0).min(active.anchor.left.max(0.0))
        };

        let body_size = HOVER_BODY_FONT_SIZE * scale;
        let body_lh = body_size * HOVER_LINE_HEIGHT_EM;
        let mut sections: Vec<AnyElement> = Vec::new();

        if !active.diagnostics.is_empty() {
            let diag_rows: Vec<AnyElement> = active
                .diagnostics
                .iter()
                .map(|d| {
                    // Code-OSS (markerHoverParticipant): the message in the editor font, then the source inline at 0.6 opacity.
                    let run = |len: usize, color| TextRun {
                        len,
                        font: code_font.font.clone(),
                        color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let mut text = d.message.clone();
                    let mut runs = vec![run(text.len(), fg)];
                    if let Some(sc) = &d.source_code {
                        let tail = format!(" {sc}");
                        runs.push(run(tail.len(), fg.opacity(0.6)));
                        text.push_str(&tail);
                    }
                    div()
                        .w_full()
                        .text_size(px(code_font.size))
                        .line_height(px(code_font.line_height))
                        .child(StyledText::new(text).with_runs(runs))
                        .into_any_element()
                })
                .collect();
            sections.push(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.0 * scale))
                    .px(px(HOVER_PAD_X * scale))
                    .py(px(HOVER_PAD_Y * scale))
                    .children(diag_rows)
                    .into_any_element(),
            );
        }

        if !active.diagnostics.is_empty() && !active.contents.is_empty() {
            sections.push(div().w_full().h(px(HOVER_RULE_HEIGHT)).bg(border).into_any_element());
        }

        for (idx, content) in active.contents.iter().enumerate() {
            if idx > 0 {
                sections.push(div().w_full().h(px(HOVER_RULE_HEIGHT)).bg(border).into_any_element());
            }
            let body = match content {
                HoverContent::Markdown(md) => markdown::render(md, code_font, cx),
                HoverContent::PlainText(text) => div()
                    .w_full()
                    .text_size(px(body_size))
                    .line_height(px(body_lh))
                    .child(text.clone())
                    .into_any_element(),
            };
            sections.push(
                div()
                    .w_full()
                    .px(px(HOVER_PAD_X * scale))
                    .py(px(HOVER_PAD_Y * scale))
                    .child(body)
                    .into_any_element(),
            );
        }

        if !status.is_empty() {
            let link = color(cx, "textLink.foreground");
            let actions: Vec<AnyElement> = status
                .into_iter()
                .enumerate()
                .map(|(idx, (item, label))| {
                    let row = div().id(("hover-action", idx)).flex_none().mr(px(STATUS_ROW_ACTION_GAP * scale)).child(label);
                    if item == StatusItem::Message {
                        return row.into_any_element();
                    }
                    let selector = if item == StatusItem::ViewProblem { "hover-view-problem" } else { "hover-quick-fix" };
                    let view = view.clone();
                    row.debug_selector(move || selector.into())
                        .cursor_pointer()
                        .text_color(link)
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            cx.stop_propagation();
                            view.update(cx, |v, cx| match item {
                                StatusItem::ViewProblem => v.hover_view_problem(window, cx),
                                _ => v.hover_quick_fix(window, cx),
                            });
                        })
                        .into_any_element()
                })
                .collect();
            sections.push(
                div()
                    .w_full()
                    .flex()
                    .px(px(HOVER_PAD_X * scale))
                    .text_size(px(STATUS_ROW_FONT_SIZE * scale))
                    .line_height(px(STATUS_ROW_LINE_HEIGHT * scale))
                    .whitespace_nowrap()
                    .border_t(px(HOVER_RULE_HEIGHT))
                    .border_color(border.opacity(0.5))
                    .bg(color(cx, "editorHoverWidget.statusBarBackground"))
                    .children(actions)
                    .into_any_element(),
            );
        }

        let bounds_cell = Rc::clone(&self.widget_bounds);
        // The gap to the word belongs to the hover, so the pointer can travel to its links.
        let slack = px(gap + HOVER_BORDER_WIDTH);
        let mut container = div()
            .id("editor-hover")
            .debug_selector(|| "editor-hover".into())
            .absolute()
            .left(px(left))
            .max_w(px(max_w))
            .max_h(px(max_h))
            .overflow_y_scroll()
            .bg(bg)
            .text_color(fg)
            .font_family("Segoe UI")
            .border(px(HOVER_BORDER_WIDTH))
            .border_color(border)
            .rounded(px(HOVER_BORDER_RADIUS * scale))
            .shadow_md()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .children(sections)
            .child(
                canvas(|_, _, _| (), move |bounds: Bounds<Pixels>, (), _, _| bounds_cell.set(Some(bounds.dilate(slack))))
                    .absolute()
                    .inset_0(),
            );

        container = if place_above {
            container.bottom(px(editor_h - active.anchor.top + gap))
        } else {
            container.top(px(active.anchor.top + active.anchor.line_height + gap))
        };

        // Deferred: the editor clips its children, and the hover may reach past its edges.
        Some(deferred(container).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use crate::editor_view::EditorView;
    use crate::lsp::test_support::{count_method, read_log, wait_until_vcx, with_syntax, write_script};
    use crate::lsp::{LanguageServers, LanguageServersGlobal};
    use edoctsur_editor::{Command, EditorState};
    use edoctsur_lsp::uri::path_to_uri;
    use gpui::{AppContext, Modifiers, Pixels, Point, TestAppContext, point, px};
    use serde_json::json;
    use std::fs;
    use std::time::Duration;

    fn word_point(view: &gpui::Entity<EditorView>, vcx: &mut gpui::VisualTestContext, line: u32, col: u32) -> (Point<Pixels>, Pixels) {
        view.read_with(vcx, |v, _| {
            let b = v.editor_bounds();
            let lh = v.font_line_height();
            let top = b.origin.y + px(line as f32 * lh);
            let center_y = top + px(lh * 0.5);
            // Approximate x inside the word using gutter + 7.5px per ASCII char (Consolas 14px ~7.7px).
            let x = b.origin.x + px(v.editor_gutter() + col as f32 * 7.5 + 3.0);
            (point(x, center_y), top)
        })
    }

    #[gpui::test]
    fn resting_300ms_on_a_word_requests_hover_and_shows_it_above_the_word(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let content = "\n\n\n\n\nfn greet() {}\nfn main() { greet(); }\n";
        fs::write(&file, content).unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "hover_basic.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"hoverProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/hover"},
                {"reply": {
                    "contents": {
                        "kind": "markdown",
                        "value": "```rust\nfn greet()\n```\n\nSays **hello**."
                    }
                }},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });
        vcx.run_until_parked();

        // Line 5: "fn greet() {}" — column 4 is inside "greet".
        let (pt, word_top) = word_point(&view, vcx, 5, 4);
        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        vcx.run_until_parked();

        // Before 300ms, no hover request yet.
        vcx.background_executor.advance_clock(Duration::from_millis(200));
        vcx.run_until_parked();
        assert_eq!(count_method(&log, "textDocument/hover"), 0);
        assert!(vcx.debug_bounds("editor-hover").is_none());

        // Reaching 300ms fires textDocument/hover and shows the widget above the word.
        vcx.background_executor.advance_clock(Duration::from_millis(100));
        wait_until_vcx(vcx, |vcx| {
            count_method(&log, "textDocument/hover") == 1
                && vcx.debug_bounds("editor-hover").is_some()
        });

        let hover_req = read_log(&log)
            .into_iter()
            .find(|m| m["method"] == "textDocument/hover")
            .expect("hover request logged");
        assert_eq!(hover_req["params"]["position"]["line"], 5);
        let col = hover_req["params"]["position"]["character"].as_u64().unwrap();
        assert!((3..=8).contains(&col), "expected character in 'greet', got {col}");

        let hover_bounds = vcx.debug_bounds("editor-hover").expect("hover widget laid out");
        assert!(
            hover_bounds.bottom() <= word_top + px(1.0),
            "expected hover bottom ({:?}) above word top ({:?})",
            hover_bounds.bottom(),
            word_top
        );

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn moving_away_or_typing_hides_hover_and_a_late_reply_is_dropped(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let content = "\n\n\n\n\nfn greet() {}\n";
        fs::write(&file, content).unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "hover_hide_stale.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"hoverProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/hover"},
                {"reply": {"contents": {"kind": "markdown", "value": "first hover"}}},
                {"expect": "textDocument/hover"},
                {"expect": "textDocument/didChange"},
                {"reply": {"contents": {"kind": "markdown", "value": "stale late hover"}}},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });
        vcx.run_until_parked();

        // 1. Show hover on "greet", then move far away -> hides immediately.
        let (pt, _) = word_point(&view, vcx, 5, 4);
        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        vcx.background_executor.advance_clock(Duration::from_millis(300));
        wait_until_vcx(vcx, |vcx| vcx.debug_bounds("editor-hover").is_some());

        let (away_pt, _) = word_point(&view, vcx, 0, 0);
        vcx.simulate_mouse_move(away_pt, None, Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("editor-hover").is_none(), "moving away must hide hover");

        // 2. Trigger a second hover request; before the server replies, type a character.
        // The server replies only after seeing textDocument/didChange; that late reply must be dropped.
        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        vcx.background_executor.advance_clock(Duration::from_millis(300));
        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/hover") == 2);

        view.update(vcx, |v, cx| v.run(Command::Type("x".into()), cx));
        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/didChange") == 1);
        std::thread::sleep(Duration::from_millis(50));
        vcx.run_until_parked();

        assert!(
            vcx.debug_bounds("editor-hover").is_none(),
            "late hover reply after typing must be dropped"
        );

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn hover_on_a_squiggle_shows_the_diagnostic_even_without_a_server_reply(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let content = "\n\n\n\n\nlet bad_var = 1;\n";
        fs::write(&file, content).unwrap();
        let uri = path_to_uri(&file);

        let (cmd, log) = write_script(
            dir.path(),
            "hover_diag_only.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"hoverProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"send": {
                    "jsonrpc": "2.0",
                    "method": "textDocument/publishDiagnostics",
                    "params": {
                        "uri": uri.as_str(),
                        "diagnostics": [{
                            "range": {"start": {"line": 5, "character": 4}, "end": {"line": 5, "character": 11}},
                            "severity": 1,
                            "source": "rustc",
                            "code": "E0425",
                            "message": "cannot find value `bad_var`"
                        }]
                    }
                }},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        wait_until_vcx(vcx, |vcx| {
            count_method(&log, "textDocument/didOpen") == 1
                && servers.read_with(vcx, |s, _| s.diagnostics().for_path(&file).len() == 1)
        });
        vcx.run_until_parked();

        // Line 5: "let bad_var = 1;" — column 5 is inside "bad_var".
        let (pt, _) = word_point(&view, vcx, 5, 5);
        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        vcx.background_executor.advance_clock(Duration::from_millis(300));
        wait_until_vcx(vcx, |vcx| vcx.debug_bounds("editor-hover").is_some());

        let diag_msgs = view.read_with(vcx, |v, _| v.hover_diagnostic_messages());
        assert_eq!(diag_msgs, vec!["cannot find value `bad_var`"]);

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    const ONE_PROBLEM: &str = "\n\n\n\n\nlet bad_var = 1;\n";

    /// A server that reports one error on `bad_var`, then plays `steps`.
    fn one_problem_script(dir: &std::path::Path, file: &std::path::Path, caps: serde_json::Value, steps: Vec<serde_json::Value>) -> (edoctsur_lsp::servers::ServerCommand, std::path::PathBuf) {
        let mut all = vec![
            json!({"expect": "initialize"}),
            json!({"reply": {"capabilities": caps}}),
            json!({"expect": "initialized"}),
            json!({"expect": "textDocument/didOpen"}),
            json!({"send": {"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
                "uri": path_to_uri(file).as_str(),
                "diagnostics": [{"range": {"start": {"line": 5, "character": 4}, "end": {"line": 5, "character": 11}},
                    "severity": 1, "message": "cannot find value `bad_var`"}]
            }}}),
        ];
        all.extend(steps);
        all.extend([json!({"expect": "shutdown"}), json!({"reply": null}), json!({"expect": "exit"}), json!({"exit": 0})]);
        write_script(dir, "hover_status.json", serde_json::Value::Array(all))
    }

    fn rest_on(view: &gpui::Entity<EditorView>, vcx: &mut gpui::VisualTestContext, line: u32, col: u32) -> Pixels {
        let (pt, word_top) = word_point(view, vcx, line, col);
        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        vcx.background_executor.advance_clock(Duration::from_millis(300));
        vcx.run_until_parked();
        word_top
    }

    fn click(vcx: &mut gpui::VisualTestContext, selector: &'static str) {
        let bounds = vcx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} not rendered"));
        vcx.simulate_click(bounds.center(), Modifiers::none());
        vcx.run_until_parked();
    }

    fn labels(view: &gpui::Entity<EditorView>, vcx: &mut gpui::VisualTestContext) -> Vec<String> {
        view.read_with(vcx, |v, cx| v.hover_status_labels(cx))
    }

    #[gpui::test]
    fn marker_hover_view_problem_opens_the_zone(cx: &mut TestAppContext) {
        use crate::app::Workbench;
        cx.background_executor.allow_parking();
        with_syntax(cx);
        cx.update(|cx| cx.set_global(crate::scale::UiScale(1.0)));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, ONE_PROBLEM).unwrap();
        let (cmd, log) = one_problem_script(dir.path(), &file, json!({}), vec![]);
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));
        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
            wb.open_path(file.clone(), false, window, cx);
            wb
        });
        wait_until_vcx(vcx, |vcx| {
            count_method(&log, "textDocument/didOpen") == 1 && servers.read_with(vcx, |s, _| s.diagnostics().for_path(&file).len() == 1)
        });
        vcx.run_until_parked();
        let view = wb.read_with(vcx, |w, _| w.area.active_view().unwrap().clone());

        let word_top = rest_on(&view, vcx, 5, 6);
        assert_eq!(labels(&view, vcx), ["View Problem (Alt+F8)", "No quick fixes available"]);

        // The gap between the word and the hover belongs to the hover, so its links can be reached.
        let hover = vcx.debug_bounds("editor-hover").unwrap();
        vcx.simulate_mouse_move(point(hover.center().x, word_top - px(1.0)), None, Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("editor-hover").is_some(), "moving into the gap keeps the hover");

        click(vcx, "hover-view-problem");
        assert!(vcx.debug_bounds("editor-hover").is_none());
        assert!(vcx.debug_bounds("marker-zone").is_some());
        assert_eq!(view.read_with(vcx, |v, _| v.marker_zone_title()).map(|t| t.1).as_deref(), Some("1 of 1 problem"));
        assert_eq!(view.read_with(vcx, |v, _| v.state.primary().head), edoctsur_text::Position { line: 5, column: 4 });

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn marker_hover_quick_fix_opens_the_menu_for_the_marker(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, ONE_PROBLEM).unwrap();
        let (cmd, log) = one_problem_script(dir.path(), &file, json!({"codeActionProvider": true}), vec![
            json!({"expect": "textDocument/codeAction"}),
            json!({"reply": []}),
            json!({"expect": "textDocument/codeAction"}),
            json!({"reply": [
                {"title": "Declare it", "kind": "quickfix"},
                {"title": "Extract function", "kind": "refactor.extract"}
            ]}),
        ]);
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));
        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));
        wait_until_vcx(vcx, |vcx| {
            count_method(&log, "textDocument/didOpen") == 1 && servers.read_with(vcx, |s, _| s.diagnostics().for_path(&file).len() == 1)
        });
        // The light bulb asks first, for the cursor's line.
        vcx.run_until_parked();
        vcx.background_executor.advance_clock(Duration::from_millis(250));
        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/codeAction") == 1);

        rest_on(&view, vcx, 5, 6);
        wait_until_vcx(vcx, |vcx| labels(&view, vcx).iter().any(|l| l == "Quick Fix... (Ctrl+.)"));
        assert_eq!(labels(&view, vcx), ["View Problem (Alt+F8)", "Quick Fix... (Ctrl+.)"]);
        let asked = read_log(&log).into_iter().filter(|m| m["method"] == "textDocument/codeAction").nth(1).unwrap();
        assert_eq!(asked["params"]["range"], json!({"start": {"line": 5, "character": 4}, "end": {"line": 5, "character": 11}}));
        assert_eq!(asked["params"]["context"]["only"], json!(["quickfix"]));
        assert_eq!(asked["params"]["context"]["diagnostics"][0]["message"], "cannot find value `bad_var`");

        click(vcx, "hover-quick-fix");
        assert!(vcx.debug_bounds("editor-hover").is_none());
        let menu = vcx.debug_bounds("code-actions-widget").expect("code action menu");
        assert!(vcx.debug_bounds("code-action-row:0").is_some());
        assert!(vcx.debug_bounds("code-action-row:1").is_none(), "only quick fixes");
        let line5 = view.read_with(vcx, |v, _| v.editor_bounds().origin.y + px(5.0 * v.font_line_height()));
        assert!(menu.top() >= line5, "the menu opens at the marker, not at the cursor on line 0");

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn marker_hover_says_it_is_checking_while_the_server_is_slow(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, ONE_PROBLEM).unwrap();
        let (cmd, log) = one_problem_script(dir.path(), &file, json!({"codeActionProvider": true}), vec![
            json!({"expect": "textDocument/codeAction"}),
        ]);
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));
        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));
        wait_until_vcx(vcx, |vcx| {
            count_method(&log, "textDocument/didOpen") == 1 && servers.read_with(vcx, |s, _| s.diagnostics().for_path(&file).len() == 1)
        });
        vcx.run_until_parked();

        rest_on(&view, vcx, 5, 6);
        assert_eq!(labels(&view, vcx), ["View Problem (Alt+F8)", "\u{a0}"]);
        vcx.background_executor.advance_clock(Duration::from_millis(200));
        vcx.run_until_parked();
        assert_eq!(labels(&view, vcx), ["View Problem (Alt+F8)", "Checking for quick fixes..."]);

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn decoration_hover_message_shows(cx: &mut TestAppContext) {
        use crate::exthost::decorations::decode_decoration_options;
        use crate::exthost::{ExtHostGlobal, ExtHostService};
        use edoctsur_exthost::host::StartError;

        cx.background_executor.allow_parking();
        with_syntax(cx);
        let svc = ExtHostService::with_starter(|_| Err(StartError::CodeOssNotFound));
        let eh = cx.new(|_| svc);
        cx.update(|cx| cx.set_global(ExtHostGlobal(eh.clone())));

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let content = "\n\n\n\n\nlet speling = 1;\n";
        fs::write(&file, content).unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "hover_deco_and_lsp.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"hoverProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/hover"},
                {"reply": {
                    "contents": {
                        "kind": "markdown",
                        "value": "LSP hover info"
                    }
                }},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        eh.update(vcx, |s, _| {
            s.decorations_mut().register("cspell".into(), json!({ "textDecoration": "underline wavy" }));
        });
        view.update(vcx, |v, cx| {
            let ranges = decode_decoration_options(
                json!([{
                    "range": { "startLineNumber": 6, "startColumn": 5, "endLineNumber": 6, "endColumn": 12 },
                    "hoverMessage": { "value": "Unknown word: **speling**" }
                }])
                .as_array()
                .unwrap(),
            );
            v.decorations.set("cspell".into(), ranges);
            cx.notify();
        });
        vcx.run_until_parked();

        // Line 5 ("let speling = 1;"), column 6 is inside "speling".
        let (pt, _) = word_point(&view, vcx, 5, 6);
        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        vcx.background_executor.advance_clock(Duration::from_millis(300));
        wait_until_vcx(vcx, |vcx| {
            count_method(&log, "textDocument/hover") == 1
                && view.read_with(vcx, |v, _| v.hover_content_texts().len() == 2)
        });

        let contents = view.read_with(vcx, |v, _| v.hover_content_texts());
        assert_eq!(contents, vec!["Unknown word: **speling**", "LSP hover info"]);

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    /// The editor below a 300px strip, like the tab bar and title bar above a real one.
    struct Below(gpui::Entity<EditorView>);
    impl gpui::Render for Below {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            use gpui::{ParentElement as _, Styled as _};
            gpui::div()
                .size_full()
                .flex()
                .flex_col()
                .child(gpui::div().h(px(300.0)).flex_none())
                .child(gpui::div().flex_1().min_h_0().child(self.0.clone()))
        }
    }

    #[test]
    fn placement_prefers_above_then_below_then_the_larger_side() {
        use super::hover_goes_above;
        assert!(hover_goes_above(100.0, 100.0, 500.0, true));
        assert!(!hover_goes_above(100.0, 90.0, 100.0, true), "fits only below, although above is nearly as large");
        assert!(hover_goes_above(100.0, 90.0, 80.0, true));
        assert!(!hover_goes_above(100.0, 20.0, 80.0, true));
        assert!(!hover_goes_above(100.0, 500.0, 100.0, false));
        assert!(hover_goes_above(100.0, 500.0, 90.0, false));
    }

    #[gpui::test]
    fn a_hover_near_the_editor_top_opens_above_over_what_sits_there(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "\n\nfn greet() {}\n").unwrap();
        let (cmd, log) = write_script(
            dir.path(),
            "hover_top.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"hoverProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/hover"},
                {"reply": {"contents": {"kind": "markdown", "value": "one\n\ntwo\n\nthree\n\nfour"}}},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));
        let buffer = edoctsur_text::load(&file).unwrap();
        let (root, vcx) = cx.add_window_view(|_, cx| {
            Below(cx.new(|cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx)))
        });
        let view = root.read_with(vcx, |r, _| r.0.clone());
        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some()) && count_method(&log, "textDocument/didOpen") == 1
        });
        vcx.run_until_parked();

        let (pt, word_top) = word_point(&view, vcx, 2, 4);
        let editor_top = view.read_with(vcx, |v, _| v.editor_bounds().top());
        assert_eq!(editor_top, px(300.0));
        vcx.simulate_mouse_move(pt, None, Modifiers::none());
        vcx.background_executor.advance_clock(Duration::from_millis(300));
        wait_until_vcx(vcx, |vcx| vcx.debug_bounds("editor-hover").is_some());
        let hover = vcx.debug_bounds("editor-hover").unwrap();
        assert!(hover.bottom() <= word_top + px(1.0), "above the word: {hover:?}");
        assert!(hover.top() < editor_top, "and out over what is above the editor: {hover:?}");

        // The pointer can go up into the part outside the editor.
        vcx.simulate_mouse_move(gpui::point(hover.left() + px(5.0), hover.top() + px(3.0)), None, Modifiers::none());
        vcx.background_executor.advance_clock(Duration::from_millis(600));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("editor-hover").is_some());

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }
}
