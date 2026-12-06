use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use edoctsur_lsp::uri::uri_to_path;
use edoctsur_text::Position;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, UniformListScrollHandle, div, prelude::*, px, uniform_list,
};
use lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString};

use crate::app::Workbench;
use crate::colors::{color, color_or};
use crate::file_icons;
use crate::icons::icon;
use crate::layout::LIST_ROW_HEIGHT;
use crate::lsp::{Diagnostics, LanguageServersGlobal};
use crate::scale::ui_scale;

pub(crate) struct ProblemsState {
    pub scroll: UniformListScrollHandle,
    pub collapsed: HashSet<PathBuf>,
}

impl Default for ProblemsState {
    fn default() -> Self {
        Self {
            scroll: UniformListScrollHandle::new(),
            collapsed: HashSet::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProblemRow {
    File {
        path: PathBuf,
        name: String,
        dir: String,
        count: usize,
        collapsed: bool,
    },
    Item {
        path: PathBuf,
        severity: DiagnosticSeverity,
        message: String,
        source: Option<String>,
        code: Option<String>,
        position: Position,
    },
}

fn severity_rank(severity: Option<DiagnosticSeverity>) -> u8 {
    match severity {
        None | Some(DiagnosticSeverity::ERROR) => 0,
        Some(DiagnosticSeverity::WARNING) => 1,
        Some(DiagnosticSeverity::INFORMATION) => 2,
        _ => 3,
    }
}

fn format_dir(path: &Path, folder: Option<&Path>) -> String {
    let parent = path.parent();
    match (parent, folder) {
        (Some(p), Some(root)) => match p.strip_prefix(root) {
            Ok(rel) => rel.to_string_lossy().into_owned(),
            Err(_) => p.to_string_lossy().into_owned(),
        },
        (Some(p), None) => p.to_string_lossy().into_owned(),
        (None, _) => String::new(),
    }
}

pub fn build_rows(
    diagnostics: &Diagnostics,
    folder: Option<&Path>,
    collapsed: &HashSet<PathBuf>,
) -> Vec<ProblemRow> {
    let mut groups: Vec<(u8, String, PathBuf, Vec<&Diagnostic>)> = diagnostics
        .iter()
        .filter_map(|(uri, diags)| {
            let path = uri_to_path(uri)?;
            let mut items: Vec<&Diagnostic> = diags
                .iter()
                .filter(|d| d.severity != Some(DiagnosticSeverity::HINT))
                .collect();
            if items.is_empty() {
                return None;
            }
            items.sort_by(|a, b| {
                severity_rank(a.severity)
                    .cmp(&severity_rank(b.severity))
                    .then_with(|| a.range.start.line.cmp(&b.range.start.line))
                    .then_with(|| a.range.start.character.cmp(&b.range.start.character))
                    .then_with(|| a.range.end.line.cmp(&b.range.end.line))
                    .then_with(|| a.range.end.character.cmp(&b.range.end.character))
                    .then_with(|| a.message.cmp(&b.message))
            });
            let min_rank = severity_rank(items[0].severity);
            let sort_key = path.to_string_lossy().to_lowercase();
            Some((min_rank, sort_key, path, items))
        })
        .collect();

    groups.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let mut rows = Vec::new();
    for (_, _, path, items) in groups {
        let is_collapsed = collapsed.contains(&path);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let dir = format_dir(&path, folder);
        rows.push(ProblemRow::File {
            path: path.clone(),
            name,
            dir,
            count: items.len(),
            collapsed: is_collapsed,
        });
        if !is_collapsed {
            for d in items {
                let severity = d.severity.unwrap_or(DiagnosticSeverity::ERROR);
                let message = d.message.replace("\r\n", " ").replace('\n', " ");
                let source = d.source.clone().filter(|s| !s.is_empty());
                let code = d
                    .code
                    .as_ref()
                    .map(|c| match c {
                        NumberOrString::Number(n) => n.to_string(),
                        NumberOrString::String(s) => s.clone(),
                    })
                    .filter(|s| !s.is_empty());
                rows.push(ProblemRow::Item {
                    path: path.clone(),
                    severity,
                    message,
                    source,
                    code,
                    position: Position {
                        line: d.range.start.line,
                        column: d.range.start.character,
                    },
                });
            }
        }
    }
    rows
}

fn format_source_code(source: Option<&str>, code: Option<&str>) -> Option<String> {
    match (source, code) {
        (Some(s), Some(c)) => Some(format!("{s}({c})")),
        (Some(s), None) => Some(s.to_string()),
        (None, Some(c)) => Some(format!("({c})")),
        (None, None) => None,
    }
}

impl Workbench {
    pub(crate) fn render_problems_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = ui_scale(cx);
        let rows: Rc<Vec<ProblemRow>> = Rc::new(
            cx.try_global::<LanguageServersGlobal>()
                .map(|g| {
                    build_rows(
                        g.0.read(cx).diagnostics(),
                        self.folder.as_deref(),
                        &self.problems.collapsed,
                    )
                })
                .unwrap_or_default(),
        );
        if rows.is_empty() {
            return div()
                .debug_selector(|| "panel-problems".into())
                .flex_1()
                .min_h_0()
                .w_full()
                .pl(px(20. * s))
                .line_height(px(LIST_ROW_HEIGHT * s))
                .text_color(color_or(cx, &["descriptionForeground", "foreground"]))
                .child("No problems have been detected in the workspace.")
                .into_any_element();
        }

        let count = rows.len();
        let scroll = self.problems.scroll.clone();
        div()
            .debug_selector(|| "panel-problems".into())
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                uniform_list(
                    "panel-problems-rows",
                    count,
                    cx.processor(move |_this, range: Range<usize>, _window, cx| {
                        let s = ui_scale(cx);
                        let fg = color(cx, "foreground");
                        let hover_bg = color(cx, "list.hoverBackground");
                        let badge_bg = color(cx, "badge.background");
                        let badge_fg = color(cx, "badge.foreground");
                        let err_c = color_or(cx, &["problemsErrorIcon.foreground", "editorError.foreground"]);
                        let warn_c = color_or(cx, &["problemsWarningIcon.foreground", "editorWarning.foreground"]);
                        let info_c = color_or(cx, &["problemsInfoIcon.foreground", "editorInfo.foreground"]);

                        range
                            .filter_map(|i| {
                                let row = rows.get(i)?.clone();
                                let el = match row {
                                    ProblemRow::File {
                                        path,
                                        name,
                                        dir,
                                        count,
                                        collapsed,
                                    } => {
                                        let file_icon = file_icons::file_icon(cx, &name, fg);
                                        let has_icon = file_icon.is_some();
                                        div()
                                            .id(("problems-row", i))
                                            .debug_selector(move || format!("problems-row:{i}"))
                                            .h(px(LIST_ROW_HEIGHT * s))
                                            .w_full()
                                            .pl(px(8. * s))
                                            .pr(px(10. * s))
                                            .flex()
                                            .items_center()
                                            .hover(move |st| st.bg(hover_bg))
                                            .child(
                                                icon(
                                                    if collapsed { "chevron-right" } else { "chevron-down" },
                                                    16. * s,
                                                    fg,
                                                )
                                                .mr(px(4. * s))
                                                .flex_none(),
                                            )
                                            .children(file_icon)
                                            .child(
                                                div()
                                                    .when(has_icon, |d| d.pl(px(6. * s)))
                                                    .whitespace_nowrap()
                                                    .child(name),
                                            )
                                            .when(!dir.is_empty(), |d| {
                                                d.child(
                                                    div()
                                                        .ml(px(6. * s))
                                                        .opacity(0.7)
                                                        .whitespace_nowrap()
                                                        .overflow_hidden()
                                                        .text_ellipsis()
                                                        .child(dir),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .ml(px(10. * s))
                                                    .px(px(6. * s))
                                                    .h(px(16. * s))
                                                    .rounded(px(8. * s))
                                                    .bg(badge_bg)
                                                    .text_color(badge_fg)
                                                    .text_size(px(11. * s))
                                                    .flex()
                                                    .items_center()
                                                    .flex_none()
                                                    .child(count.to_string()),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if !this.problems.collapsed.remove(&path) {
                                                    this.problems.collapsed.insert(path.clone());
                                                }
                                                cx.notify();
                                            }))
                                            .into_any_element()
                                    }
                                    ProblemRow::Item {
                                        path,
                                        severity,
                                        message,
                                        source,
                                        code,
                                        position,
                                    } => {
                                        let (icon_name, icon_color) = match severity {
                                            DiagnosticSeverity::WARNING => ("warning", warn_c),
                                            DiagnosticSeverity::INFORMATION => ("info", info_c),
                                            _ => ("error", err_c),
                                        };
                                        let source_code =
                                            format_source_code(source.as_deref(), code.as_deref());
                                        let loc = format!(
                                            "[Ln {}, Col {}]",
                                            position.line + 1,
                                            position.column + 1
                                        );
                                        div()
                                            .id(("problems-row", i))
                                            .debug_selector(move || format!("problems-row:{i}"))
                                            .h(px(LIST_ROW_HEIGHT * s))
                                            .w_full()
                                            .pl(px(24. * s))
                                            .pr(px(10. * s))
                                            .flex()
                                            .items_center()
                                            .hover(move |st| st.bg(hover_bg))
                                            .child(
                                                icon(icon_name, 16. * s, icon_color)
                                                    .mx(px(6. * s))
                                                    .flex_none(),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .child(message),
                                            )
                                            .when_some(source_code, |d, sc| {
                                                d.child(
                                                    div()
                                                        .ml(px(6. * s))
                                                        .opacity(0.7)
                                                        .whitespace_nowrap()
                                                        .flex_none()
                                                        .child(sc),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .ml(px(6. * s))
                                                    .opacity(0.7)
                                                    .whitespace_nowrap()
                                                    .flex_none()
                                                    .child(loc),
                                            )
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_path(path.clone(), false, window, cx);
                                                if let Some(view) = this.area.active_view().cloned()
                                                {
                                                    view.update(cx, |v, cx| {
                                                        v.reveal_position(position, cx);
                                                    });
                                                }
                                            }))
                                            .into_any_element()
                                    }
                                };
                                Some(el)
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&scroll)
                .size_full(),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Workbench;
    use crate::lsp::test_support::{count_method, wait_until_vcx, with_syntax, write_script};
    use crate::lsp::{LanguageServers, LanguageServersGlobal};
    use edoctsur_lsp::uri::path_to_uri;
    use gpui::{AppContext, Modifiers, TestAppContext};
    use serde_json::json;
    use std::fs;

    #[gpui::test]
    fn problems_rows_group_by_file_sorted_by_severity_then_position_and_click_reveals(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.rs");
        let b = dir.path().join("b.rs");
        fs::write(&a, "fn a() {\n    let x = 1;\n    let y = 2;\n}\n").unwrap();
        fs::write(&b, "fn b() {\n    let z = 3;\n}\n").unwrap();
        let uri_a = path_to_uri(&a);
        let uri_b = path_to_uri(&b);

        let (cmd, log) = write_script(
            dir.path(),
            "problems.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"send": {
                    "jsonrpc": "2.0",
                    "method": "textDocument/publishDiagnostics",
                    "params": {
                        "uri": uri_a.as_str(),
                        "diagnostics": [
                            {"range": {"start": {"line": 2, "character": 8}, "end": {"line": 2, "character": 9}}, "severity": 2, "source": "rustc", "code": "unused", "message": "warn_line2"},
                            {"range": {"start": {"line": 1, "character": 8}, "end": {"line": 1, "character": 9}}, "severity": 2, "source": "rustc", "message": "warn_line1"}
                        ]
                    }
                }},
                {"send": {
                    "jsonrpc": "2.0",
                    "method": "textDocument/publishDiagnostics",
                    "params": {
                        "uri": uri_b.as_str(),
                        "diagnostics": [
                            {"range": {"start": {"line": 1, "character": 8}, "end": {"line": 1, "character": 9}}, "severity": 3, "message": "info_b"},
                            {"range": {"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 7}}, "severity": 1, "source": "rustc", "code": "E0308", "message": "err_b"},
                            {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 2}}, "severity": 4, "message": "hint_ignored"}
                        ]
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

        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
            wb.open_path(a.clone(), false, window, cx);
            wb.run_command("workbench.actions.view.problems", window, cx);
            wb
        });

        wait_until_vcx(vcx, |vcx| {
            count_method(&log, "textDocument/didOpen") == 1
                && servers.read_with(vcx, |s, _| s.diagnostics().counts() == (1, 2))
        });

        // Verify row grouping and sorting: b.rs has an Error so it comes before a.rs (warnings only).
        // Within b.rs: Error before Info, Hint excluded. Within a.rs: line 1 before line 2.
        let rows = servers.read_with(vcx, |s, _| build_rows(s.diagnostics(), Some(dir.path()), &HashSet::new()));
        assert_eq!(rows.len(), 6, "expected 2 file rows + 4 diagnostic rows, got {rows:?}");
        assert!(matches!(&rows[0], ProblemRow::File { name, count: 2, .. } if name == "b.rs"));
        assert!(matches!(&rows[1], ProblemRow::Item { message, severity: DiagnosticSeverity::ERROR, .. } if message == "err_b"));
        assert!(matches!(&rows[2], ProblemRow::Item { message, severity: DiagnosticSeverity::INFORMATION, .. } if message == "info_b"));
        assert!(matches!(&rows[3], ProblemRow::File { name, count: 2, .. } if name == "a.rs"));
        assert!(matches!(&rows[4], ProblemRow::Item { message, .. } if message == "warn_line1"));
        assert!(matches!(&rows[5], ProblemRow::Item { message, .. } if message == "warn_line2"));

        // Click the error row in b.rs (index 1) and verify it opens b.rs and moves cursor to (1, 4).
        vcx.run_until_parked();
        let row_bounds = vcx
            .debug_bounds("problems-row:1")
            .expect("problems-row:1 should render");
        assert_eq!(f32::from(row_bounds.size.height), 22.0);
        vcx.simulate_click(row_bounds.center(), Modifiers::none());
        vcx.run_until_parked();

        let (active_path, head) = wb.read_with(vcx, |wb, cx| {
            let view = wb.area.active_view().expect("b.rs should be open");
            let v = view.read(cx);
            (v.path.clone(), v.state.primary().head)
        });
        assert_eq!(active_path, Some(b));
        assert_eq!(head, Position { line: 1, column: 4 });

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }
}
