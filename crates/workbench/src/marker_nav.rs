//! Problem navigation and its peek-style zone widget, as Code-OSS `editor/contrib/gotoError`.
use std::path::{Path, PathBuf};

use edoctsur_editor::{Command, Selection, col_len, word_at};
use edoctsur_lsp::uri::{normalize, path_to_uri, uri_to_path};
use edoctsur_text::{Position, TextChange};
use gpui::{
    AnyElement, Bounds, Context, EventEmitter, Focusable, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    PathBuilder, Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point, prelude::*, px,
    size,
};
use lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString};

use crate::app::Workbench;
use crate::colors::{color, color_or};
use crate::editor_area::TabContent;
use crate::editor_view::{Drag, EditorView, Reveal, scrollbar_width};
use crate::find_widget::tooltip_text;
use crate::icons::icon;
use crate::lsp::Diagnostics;
use crate::scale::ui_scale;
use crate::settings::ProblemsSettings;
use crate::title_bar::shortcut_text;

#[derive(Clone, Debug)]
pub(crate) struct Marker {
    pub uri: String,
    pub path: PathBuf,
    pub diag: Diagnostic,
}

/// What an editor asks of the workbench, which holds every file's problems.
pub(crate) enum MarkerRequest {
    Navigate { forward: bool, multi_file: bool },
    /// The problems may have changed: the open zones follow them.
    Refresh,
    /// The marker hover's "View Problem".
    ShowAt(Box<Diagnostic>),
    OpenRelated { path: PathBuf, at: Position },
}

impl EventEmitter<MarkerRequest> for EditorView {}

pub(crate) struct MarkerZone {
    pub(crate) marker: Diagnostic,
    /// The list being walked, to tell a real change from a report of the same problems.
    list: Vec<Marker>,
    /// The height the sash was dragged to, in lines.
    dragged: Option<u32>,
    /// The list index F8 continues from (Code-OSS `_nextIdx`); none once the cursor leaves the marker or the markers change.
    selected: Option<usize>,
    number: usize,
    multi_file: bool,
    /// The zone sits under this position's line.
    at: Position,
    pub(crate) stale: bool,
}

pub(crate) fn uri_of(path: Option<&Path>) -> String {
    path.map_or_else(|| "untitled:".into(), |p| normalize(&path_to_uri(p)).as_str().to_string())
}

/// Error, Warning, Info, Hint; a missing severity is an error.
pub(crate) fn severity_rank(d: &Diagnostic) -> u8 {
    match d.severity {
        None | Some(DiagnosticSeverity::ERROR) => 0,
        Some(DiagnosticSeverity::WARNING) => 1,
        Some(DiagnosticSeverity::INFORMATION) => 2,
        _ => 3,
    }
}

/// The marker's range as ordered (line, column) pairs.
pub(crate) fn range_of(d: &Diagnostic) -> ((u32, u32), (u32, u32)) {
    let a = (d.range.start.line, d.range.start.character);
    let b = (d.range.end.line, d.range.end.character);
    (a.min(b), a.max(b))
}

fn contains(d: &Diagnostic, p: Position) -> bool {
    let (start, end) = range_of(d);
    start <= (p.line, p.column) && (p.line, p.column) <= end
}

fn at((line, column): (u32, u32)) -> Position {
    Position { line, column }
}

/// Order within a file, by `problems.sortOrder`: severity then range, or range then severity.
fn compare(a: &Diagnostic, b: &Diagnostic, by_position: bool) -> std::cmp::Ordering {
    let severity = severity_rank(a).cmp(&severity_rank(b));
    let range = range_of(a).cmp(&range_of(b));
    if by_position { range.then(severity) } else { severity.then(range) }
}

fn sort_by_position(cx: &gpui::App) -> bool {
    cx.try_global::<ProblemsSettings>().copied().unwrap_or_default().sort_by_position
}

fn same_list(a: &[Marker], b: &[Marker]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.uri == b.uri && a.diag.range == b.diag.range && a.diag.severity == b.diag.severity && a.diag.message == b.diag.message
        })
}

/// Code-OSS `MarkerList`: hints left out, ordered by file, then as `compare`.
pub(crate) fn marker_list(diags: &Diagnostics, by_position: bool) -> Vec<Marker> {
    let mut out: Vec<Marker> = diags
        .iter()
        .filter_map(|(uri, items)| Some((uri, uri_to_path(uri)?, items)))
        .flat_map(|(uri, path, items)| {
            items
                .iter()
                .filter(|d| severity_rank(d) < 3)
                .map(move |d| Marker { uri: uri.as_str().to_string(), path: path.clone(), diag: d.clone() })
        })
        .collect();
    out.sort_by(|a, b| a.uri.cmp(&b.uri).then_with(|| compare(&a.diag, &b.diag, by_position)));
    out
}

/// Code-OSS `MarkerList.move`: from `selected` to its neighbour, else from the cursor to the nearest marker.
pub(crate) fn move_index(
    markers: &[Marker],
    selected: Option<usize>,
    uri: &str,
    position: Position,
    word: impl Fn(Position) -> Option<(u32, u32)>,
    forward: bool,
) -> Option<usize> {
    let len = markers.len();
    if len == 0 {
        return None;
    }
    let neighbour = |i: usize| if forward { (i + 1) % len } else { (i + len - 1) % len };
    if let Some(i) = selected {
        return Some(neighbour(i));
    }
    let Some(first) = markers.iter().position(|m| m.uri == uri) else {
        // Code-OSS leaves the index past the end when this file sorts last, so the first press does nothing; wrap instead.
        let next_file = markers.partition_point(|m| m.uri.as_str() < uri);
        return Some(if forward { next_file % len } else { (next_file + len - 1) % len });
    };
    let cursor = (position.line, position.column);
    for (i, m) in markers.iter().enumerate().skip(first) {
        let (mut start, mut end) = range_of(&m.diag);
        if start == end && let Some((from, to)) = word(at(start)) {
            (start.1, end.1) = (from, to);
        }
        let inside = start <= cursor && cursor <= end;
        if inside || cursor <= start {
            return Some(if !inside && !forward { neighbour(i) } else { i });
        }
        if m.uri != uri {
            break;
        }
    }
    Some(if forward { 0 } else { len - 1 })
}

fn basename(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

impl EditorView {
    /// F8 and friends. Editor commands, so the keys work only while an editor has focus.
    pub(crate) fn marker_command(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let (forward, multi_file) = match id {
            "editor.action.marker.next" => (true, false),
            "editor.action.marker.prev" => (false, false),
            "editor.action.marker.nextInFiles" => (true, true),
            "editor.action.marker.prevInFiles" => (false, true),
            _ => return false,
        };
        cx.emit(MarkerRequest::Navigate { forward, multi_file });
        true
    }

    fn marker_word(&self, p: Position) -> Option<(u32, u32)> {
        (p.line < self.state.buffer.line_count())
            .then(|| word_at(&self.state.buffer.line(p.line), p.column, &self.state.options.word_separators))?
    }

    /// The problems a next/previous request walks, and the one it lands on (Code-OSS `MarkerController.navigate`).
    pub(crate) fn marker_step(&self, diags: &Diagnostics, forward: bool, multi_file: bool, cx: &gpui::App) -> Option<(Vec<Marker>, usize)> {
        let uri = uri_of(self.path.as_deref());
        let markers = self.marker_scope(diags, multi_file, cx);
        let head = self.state.primary().head;
        let word = |p| self.marker_word(p);
        let selected = match &self.marker {
            Some(z) if z.multi_file == multi_file => {
                z.selected.filter(|&i| markers.get(i).is_some_and(|m| m.uri == uri && m.diag == z.marker))
            }
            // Switching between this file and all files finds the position first, so the move that follows advances.
            Some(_) => move_index(&markers, None, &uri, head, word, true),
            None => None,
        };
        let index = move_index(&markers, selected, &uri, head, word, forward)?;
        Some((markers, index))
    }

    /// The problems this file's walk, or the all-files walk, goes through.
    fn marker_scope(&self, diags: &Diagnostics, multi_file: bool, cx: &gpui::App) -> Vec<Marker> {
        let mut markers = marker_list(diags, sort_by_position(cx));
        if !multi_file {
            let uri = uri_of(self.path.as_deref());
            markers.retain(|m| m.uri == uri);
        }
        markers
    }

    /// Opens the zone for `list[index]`, at the cursor when it is inside the marker, else at the marker's start.
    pub(crate) fn show_marker(&mut self, list: Vec<Marker>, index: usize, multi_file: bool, cx: &mut Context<Self>) {
        let marker = list[index].diag.clone();
        let (start, _) = range_of(&marker);
        let head = self.state.primary().head;
        let position = if contains(&marker, head) { head } else { self.state.buffer.clamp(at(start)) };
        self.marker = Some(MarkerZone {
            marker,
            list,
            dragged: None,
            selected: Some(index),
            number: index + 1,
            multi_file,
            at: position,
            stale: false,
        });
        self.state.exec(Command::SetCursors(vec![Selection::caret(position)]));
        self.code_actions_on_cursor_or_edit(cx);
        self.schedule_exthost_properties(cx);
        self.reveal = Reveal::Marker;
        self.last_input = std::time::Instant::now();
        cx.notify();
    }

    pub(crate) fn close_marker(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.marker.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    pub(crate) fn marker_on_cursor(&mut self) {
        let head = self.state.primary().head;
        if let Some(zone) = self.marker.as_mut()
            && !contains(&zone.marker, head)
        {
            zone.selected = None;
        }
    }

    /// New diagnostics from any source: show the one now at the zone, or grey the old one out.
    pub(crate) fn marker_on_diagnostics(&mut self, diags: &Diagnostics, cx: &mut Context<Self>) {
        let Some(multi_file) = self.marker.as_ref().map(|z| z.multi_file) else { return };
        let now = self.marker_scope(diags, multi_file, cx);
        let uri = uri_of(self.path.as_deref());
        let Some(zone) = self.marker.as_mut() else { return };
        if same_list(&zone.list, &now) {
            return;
        }
        zone.selected = None;
        let found = now.iter().find(|m| m.uri == uri && contains(&m.diag, zone.at));
        zone.stale = found.is_none();
        match found {
            Some(m) => zone.marker = m.diag.clone(),
            None => zone.dragged = None,
        }
        zone.list = now;
        cx.notify();
    }

    /// Keeps the zone under its line while text above it is added or removed.
    pub(crate) fn marker_on_edit(&mut self, changes: &[TextChange]) {
        let Some(zone) = self.marker.as_mut() else { return };
        for c in changes {
            let (start, end) = (c.range.start, c.range.end);
            if (end.line, end.column) <= (zone.at.line, zone.at.column) {
                let added = c.text.matches('\n').count() as u32;
                if end.line == zone.at.line {
                    let tail = col_len(c.text.rsplit('\n').next().unwrap_or_default());
                    zone.at.column = zone.at.column - end.column + tail + if added == 0 { start.column } else { 0 };
                }
                zone.at.line = zone.at.line + added - (end.line - start.line);
            } else if start.line < zone.at.line {
                zone.at.line = start.line;
            }
        }
        zone.at = self.state.buffer.clamp(zone.at);
    }

    /// The line the zone sits under, and its height in pixels.
    pub(crate) fn zone(&self) -> Option<(u32, f32)> {
        let zone = self.marker.as_ref()?;
        let line_h = self.font.line_height;
        let related = zone.marker.related_information.as_ref().map_or(0, Vec::len);
        let lines = zone.marker.message.split('\n').count() + if related > 0 { related + 1 } else { 0 };
        // Code-OSS: three lines of chrome, at most 17 of message, and no more than 80% of the editor.
        let most = (f32::from(self.bounds.size.height) / line_h * 0.8).max(12.0);
        let rows = zone.dragged.map_or_else(|| ((3 + lines.min(17)) as f32).min(most), |r| r as f32);
        Some((zone.at.line.min(self.state.buffer.line_count() - 1), rows * line_h))
    }

    /// Where the zone is drawn, in window coordinates.
    fn zone_bounds(&self, cx: &gpui::App) -> Option<Bounds<Pixels>> {
        let (line, height) = self.zone()?;
        let editor = self.bounds;
        let top = self.line_top(line) + self.font.line_height - self.scroll_y;
        let width = f32::from(editor.size.width) - scrollbar_width(ui_scale(cx));
        Some(Bounds::new(point(editor.origin.x, editor.origin.y + px(top)), size(px(width.max(0.0)), px(height))))
    }

    pub(crate) fn zone_contains(&self, p: Point<Pixels>, cx: &gpui::App) -> bool {
        self.zone_bounds(cx).is_some_and(|b| b.contains(&p))
    }

    /// The zone's title: file name and "N of M problems".
    fn marker_title(&self) -> Option<(String, String)> {
        let zone = self.marker.as_ref()?;
        let total = zone.list.len();
        let noun = if total > 1 { "problems" } else { "problem" };
        let name = self.path.as_deref().map(basename).unwrap_or_else(|| "Untitled".into());
        Some((name, format!("{} of {total} {noun}", zone.number)))
    }

    #[cfg(test)]
    pub(crate) fn marker_zone_title(&self) -> Option<(String, String)> {
        self.marker_title()
    }

    pub(crate) fn render_marker_zone(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let zone = self.marker.as_ref()?;
        let bounds = self.zone_bounds(cx)?;
        let (name, detail) = self.marker_title()?;
        let s = ui_scale(cx);
        let editor = self.bounds;
        let line_h = self.font.line_height;
        let font = self.font.clone();
        let (kind, glyph, icon_key) = match severity_rank(&zone.marker) {
            0 => ("Error", "error", "problemsErrorIcon.foreground"),
            1 => ("Warning", "warning", "problemsWarningIcon.foreground"),
            _ => ("Info", "info", "problemsInfoIcon.foreground"),
        };
        let frame = color(cx, &format!("editorMarkerNavigation{kind}.background"));
        let header = color(cx, &format!("editorMarkerNavigation{kind}.headerBackground"));
        let fg = color(cx, "editor.foreground");
        let link = color(cx, "textLink.activeForeground");
        let icon_color = color_or(cx, &[icon_key, "editor.foreground"]);
        let button_hover = color_or(cx, &["toolbar.hoverBackground", "list.hoverBackground"]);
        let arrow = (line_h / 3.0).round();
        let sash_hover = color_or(cx, &["sash.hoverBorder", "focusBorder"]);
        let arrow_x = self.point_at(window, zone.at).0;
        let button = |id: &'static str, glyph: &'static str, tip: SharedString| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .size(px(22. * s))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(px(4. * s))
                .cursor_pointer()
                .hover(move |d| d.bg(button_hover))
                .tooltip(tooltip_text(tip))
                .child(icon(glyph, 16. * s, fg))
        };
        let tip = |label: &str, command: &str| -> SharedString {
            let keys = shortcut_text(command, cx);
            let label = format!("Go to {label} Problem (Error, Warning, Info)");
            if keys.is_empty() { label.into() } else { format!("{label} ({keys})").into() }
        };
        let (next_tip, prev_tip) = (tip("Next", "editor.action.marker.next"), tip("Previous", "editor.action.marker.prev"));
        let navigate = |forward: bool| {
            move |v: &mut Self, _: &gpui::MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                cx.stop_propagation();
                window.focus(&v.focus_handle(cx), cx);
                cx.emit(MarkerRequest::Navigate { forward, multi_file: false });
            }
        };
        let head = div()
            .h(px((line_h * 1.2).ceil()))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .bg(header)
            .font_family("Segoe UI")
            .text_size(px(13. * s))
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .ml(px(20. * s))
                    .child(icon(glyph, 16. * s, icon_color).mr(px(4. * s)).flex_none())
                    .child(div().text_color(color(cx, "peekViewTitleLabel.foreground")).child(name))
                    .child(
                        div()
                            .ml(px(6. * s))
                            .text_size(px(13. * 0.9 * s))
                            .text_color(color(cx, "peekViewTitleDescription.foreground"))
                            .child(detail),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .pr(px(2. * s))
                    .child(button("marker-zone-next", "arrow-down", next_tip).on_mouse_down(MouseButton::Left, cx.listener(navigate(true))))
                    .child(button("marker-zone-prev", "arrow-up", prev_tip).on_mouse_down(MouseButton::Left, cx.listener(navigate(false))))
                    .child(button("marker-zone-close", "close", "Close".into()).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, _, window, cx| {
                            cx.stop_propagation();
                            window.focus(&v.focus_handle(cx), cx);
                            v.close_marker(cx);
                        }),
                    )),
            );
        let body = div()
            .id("marker-zone-body")
            .flex_1()
            .min_h_0()
            .flex()
            .items_start()
            .overflow_scroll()
            .border_t_1()
            .border_color(frame)
            .bg(color(cx, "editorMarkerNavigation.background"))
            .child(self.marker_message(zone, link, cx));
        let pointer = canvas(
            |_, _, _| (),
            move |b, (), window, _| {
                let mut path = PathBuilder::fill();
                path.move_to(point(b.left(), b.bottom()));
                path.line_to(point(b.left() + b.size.width / 2.0, b.top()));
                path.line_to(point(b.right(), b.bottom()));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, frame);
                }
            },
        )
        .absolute()
        .top_0()
        .left(px(arrow_x - arrow))
        .w(px(arrow * 2.0))
        .h(px(arrow));
        Some(
            div()
                .id("marker-zone")
                .debug_selector(|| "marker-zone".into())
                .absolute()
                .left_0()
                .top(bounds.origin.y - editor.origin.y)
                .w(bounds.size.width)
                .h(bounds.size.height)
                .overflow_hidden()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .font_family(font.font.family.clone())
                .text_color(fg)
                .child(pointer)
                .child(
                    div()
                        .id("marker-zone-sash")
                        .debug_selector(|| "marker-zone-sash".into())
                        .absolute()
                        .left_0()
                        .w_full()
                        .top(bounds.size.height - px(arrow + 2.0 * s))
                        .h(px(4.0 * s))
                        .cursor_ns_resize()
                        .hover(move |d| d.bg(sash_hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|v, ev: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                v.marker_sash_down(f32::from(ev.position.y));
                            }),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(arrow))
                        .w_full()
                        .h((bounds.size.height - px(arrow * 2.0)).max(px(0.0)))
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .border_t_1()
                        .border_b_1()
                        .border_color(frame)
                        .child(head)
                        .child(body),
                )
                .into_any_element(),
        )
    }

    fn marker_sash_down(&mut self, y: f32) {
        if let Some((_, height)) = self.zone() {
            self.drag = Some(Drag::Zone { y, lines: (height / self.font.line_height).round() as i32 });
        }
    }

    /// Code-OSS `ZoneWidget` sash: whole lines, rounded toward zero, between 5 and 35 lines.
    pub(crate) fn marker_sash_drag(&mut self, y: f32, from_y: f32, from_lines: i32, cx: &mut Context<Self>) {
        let lines = from_lines + ((y - from_y) / self.font.line_height) as i32;
        if let Some(zone) = self.marker.as_mut()
            && lines > 5
            && lines < 35
        {
            zone.dragged = Some(lines as u32);
            cx.notify();
        }
    }

    /// The message, its source and code, and the related locations (`MessageWidget.update`).
    fn marker_message(&self, zone: &MarkerZone, link: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let font = &self.font;
        let line_h = font.line_height;
        let d = &zone.marker;
        let code = d.code.as_ref().map(|c| match c {
            NumberOrString::Number(n) => n.to_string(),
            NumberOrString::String(s) => s.clone(),
        });
        let source = d.source.clone().unwrap_or_default();
        let details = (!source.is_empty() || code.is_some()).then(|| {
            let href = d.code_description.as_ref().map(|c| c.href.as_str().to_string());
            div().flex().pl(px(6. * s)).opacity(0.6).child(source).when_some(code, |row, code| match href {
                Some(href) => row.child("(").child(
                    div()
                        .id("marker-zone-code")
                        .cursor_pointer()
                        .underline()
                        .text_color(link)
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            cx.stop_propagation();
                            cx.open_url(&href);
                        })
                        .child(code),
                )
                .child(")"),
                None => row.child(format!("({code})")),
            })
        });
        let mut lines: Vec<&str> = d.message.split('\n').collect();
        let last = lines.pop().unwrap_or_default();
        let related: Vec<AnyElement> = d
            .related_information
            .iter()
            .flatten()
            .enumerate()
            .filter_map(|(i, r)| {
                let path = uri_to_path(&r.location.uri)?;
                let target = at((r.location.range.start.line, r.location.range.start.character));
                let label = format!("{}({}, {}): ", basename(&path), target.line + 1, target.column + 1);
                Some(
                    div()
                        .flex()
                        .h(px(line_h))
                        .child(
                            div()
                                .id(("marker-zone-related", i))
                                .debug_selector(move || format!("marker-zone-related:{i}"))
                                .cursor_pointer()
                                .text_color(link)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.emit(MarkerRequest::OpenRelated { path: path.clone(), at: target });
                                    }),
                                )
                                .child(label),
                        )
                        .child(r.message.clone())
                        .into_any_element(),
                )
            })
            .collect();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .pt(px(8. * s))
            .pl(px(20. * s))
            .pr(px(12. * s))
            .text_size(px(font.size))
            .line_height(px(line_h))
            .whitespace_nowrap()
            .when(zone.stale, |el| el.opacity(0.6).italic())
            .children(lines.iter().map(|l| div().h(px(line_h)).child(l.to_string())))
            .child(div().flex().h(px(line_h)).child(last.to_string()).children(details))
            .when(!related.is_empty(), |el| el.child(div().pt(px((line_h * 0.66).floor())).flex().flex_col().children(related)))
            .into_any_element()
    }
}

impl Workbench {
    pub(crate) fn on_marker_request(
        &mut self,
        view: &gpui::Entity<EditorView>,
        request: &MarkerRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            MarkerRequest::Navigate { forward, multi_file } => self.navigate_marker(view.clone(), *forward, *multi_file, window, cx),
            MarkerRequest::Refresh => self.refresh_marker_zones(cx),
            MarkerRequest::ShowAt(diag) => {
                // Code-OSS `showAtMarker`: this file's list, found from the marker's start.
                let diags = self.all_diagnostics(cx);
                view.update(cx, |v, cx| {
                    let uri = uri_of(v.path.as_deref());
                    let markers = v.marker_scope(&diags, false, cx);
                    let start = at(range_of(diag).0);
                    if let Some(i) = move_index(&markers, None, &uri, start, |p| v.marker_word(p), true) {
                        v.show_marker(markers, i, false, cx);
                    }
                });
            }
            MarkerRequest::OpenRelated { path, at } => {
                view.update(cx, |v, cx| v.close_marker(cx));
                self.open_at(self.tab_path(path), edoctsur_text::Range { start: *at, end: *at }, window, cx);
                if let Some(v) = self.area.active_view() {
                    window.focus(&v.focus_handle(cx), cx);
                }
            }
        }
        cx.notify();
    }

    /// The spelling an open tab already uses for `path` (drive letter case differs after a trip through a URI).
    fn tab_path(&self, path: &Path) -> PathBuf {
        let uri = uri_of(Some(path));
        let open = self.area.model.tabs().iter().filter_map(|t| t.path.as_ref()).find(|p| uri_of(Some(p)) == uri);
        open.cloned().unwrap_or_else(|| path.to_path_buf())
    }

    /// Gives every open zone the problems of all sources (language servers, extensions and tasks).
    pub(crate) fn refresh_marker_zones(&mut self, cx: &mut Context<Self>) {
        let diags = self.all_diagnostics(cx);
        for content in self.area.content.values() {
            if let TabContent::Text(view) = content {
                view.update(cx, |v, cx| v.marker_on_diagnostics(&diags, cx));
            }
        }
    }

    /// Code-OSS `MarkerController.navigate`: a problem in another file opens it there with the problem selected,
    /// then navigates again from that selection, which may move on to yet another file.
    fn navigate_marker(
        &mut self,
        mut view: gpui::Entity<EditorView>,
        forward: bool,
        multi_file: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let diags = self.all_diagnostics(cx);
        let mut opened: Vec<String> = Vec::new();
        let Some((mut markers, mut index)) = view.read(cx).marker_step(&diags, forward, multi_file, cx) else { return };
        while markers[index].uri != uri_of(view.read(cx).path.as_deref()) {
            let target = markers[index].clone();
            view.update(cx, |v, cx| v.close_marker(cx));
            // Code-OSS opens it as a preview tab with the marker selected.
            self.open_path(self.tab_path(&target.path), true, window, cx);
            let Some(other) = self.area.active_view().filter(|v| uri_of(v.read(cx).path.as_deref()) == target.uri).cloned() else {
                return;
            };
            view = other;
            let (start, end) = range_of(&target.diag);
            view.update(cx, |v, cx| {
                v.close_marker(cx);
                v.select_range(edoctsur_text::Range { start: at(start), end: at(end) }, cx);
            });
            // Two files can hand the walk back and forth for ever (Code-OSS does): stop at a file seen before.
            if opened.contains(&target.uri) {
                break;
            }
            opened.push(target.uri);
            let Some(next) = view.read(cx).marker_step(&diags, forward, multi_file, cx) else { return };
            (markers, index) = next;
        }
        // Where the walk was stopped, the list can point elsewhere: show this file's problem at the cursor.
        let uri = uri_of(view.read(cx).path.as_deref());
        if markers[index].uri != uri {
            let head = view.read(cx).state.primary().head;
            let Some(here) = markers.iter().position(|m| m.uri == uri && contains(&m.diag, head)) else { return };
            index = here;
        }
        window.focus(&view.focus_handle(cx), cx);
        view.update(cx, |v, cx| v.show_marker(markers, index, multi_file, cx));
    }
}

#[cfg(test)]
mod tests;
