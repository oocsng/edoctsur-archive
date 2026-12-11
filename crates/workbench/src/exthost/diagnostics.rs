//! Diagnostics bridge (`MainThreadDiagnostics` <-> `ExtHostDiagnostics`).

use std::collections::HashSet;
use std::time::Duration;

use edoctsur_exthost::host::{Reply, Request};
use edoctsur_lsp::uri::normalize;
use gpui::{App, Context, Task};
use lsp_types::Uri;
use serde_json::{Value, json};

use crate::app::Workbench;
use crate::exthost::router::Routed;
use crate::exthost::{ExtHostGlobal, ExtHostService, convert};
use crate::lsp::LanguageServersGlobal;

const COALESCE_DELAY: Duration = Duration::from_millis(50);

/// Tracks extension-owned diagnostic collections and coalesces host-bound marker updates.
#[derive(Default)]
pub struct DiagSync {
    active_owners: HashSet<String>,
    pending_uris: Vec<Uri>,
    flush_task: Option<Task<()>>,
}

impl DiagSync {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_owners(&self) -> &HashSet<String> {
        &self.active_owners
    }

    pub fn mark_owner_active(&mut self, owner: String) {
        self.active_owners.insert(owner);
    }

    pub fn remove_owner(&mut self, owner: &str) {
        self.active_owners.remove(owner);
    }

    /// Cancels pending flushes and returns all active extension owners to clear.
    pub fn reset_host_state(&mut self) -> Vec<String> {
        self.flush_task = None;
        self.pending_uris.clear();
        self.active_owners.drain().collect()
    }

    pub fn schedule_uri(&mut self, uri: Uri, cx: &mut Context<ExtHostService>) {
        let key = normalize(&uri);
        if !self.pending_uris.contains(&key) {
            self.pending_uris.push(key);
        }
        if self.flush_task.is_none() {
            self.flush_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(COALESCE_DELAY).await;
                let _ = this.update(cx, |svc, cx| {
                    svc.flush_pending_diagnostics(cx);
                });
            }));
        }
    }

    pub fn take_pending(&mut self) -> Vec<Uri> {
        self.flush_task = None;
        std::mem::take(&mut self.pending_uris)
    }
}

/// Schedules a coalesced `ExtHostDiagnostics.$acceptMarkersChange` for `uri`.
pub fn notify_diagnostics_changed(uri: &Uri, cx: &mut App) {
    let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) else {
        return;
    };
    if !eh.read(cx).is_running() {
        return;
    }
    eh.update(cx, |svc, cx| {
        svc.diagnostics_mut().schedule_uri(uri.clone(), cx);
    });
}

/// Builds the `$acceptMarkersChange` payload for `uris`, excluding extension-owned markers.
pub fn build_markers_change_payload(
    uris: &[Uri],
    excluded_owners: &HashSet<String>,
    cx: &App,
) -> Vec<Value> {
    let Some(lsp) = cx.try_global::<LanguageServersGlobal>() else {
        return Vec::new();
    };
    let store = lsp.0.read(cx);
    let diags = store.diagnostics();
    uris.iter()
        .map(|uri| {
            let markers: Vec<Value> = diags
                .for_uri_excluding_owners(uri, excluded_owners)
                .iter()
                .map(convert::diagnostic_to_marker)
                .collect();
            json!([convert::lsp_uri_to_components(uri), markers])
        })
        .collect()
}

/// Handles `MainThreadDiagnostics` requests (`$changeMany`, `$clear`).
pub fn handle(req: &Request, _wb: &mut Workbench, cx: &mut Context<Workbench>) -> Routed {
    match req.method.as_str() {
        "$changeMany" => handle_change_many(req, cx),
        "$clear" => handle_clear(req, cx),
        _ => Routed::Now(Err(format!("not implemented: {}.{}", req.actor, req.method))),
    }
}

fn handle_change_many(req: &Request, cx: &mut Context<Workbench>) -> Routed {
    let Some(owner) = req.args.first().and_then(Value::as_str) else {
        return Routed::Now(Err("MainThreadDiagnostics.$changeMany: missing owner".into()));
    };
    let Some(entries) = req.args.get(1).and_then(Value::as_array) else {
        return Routed::Now(Err("MainThreadDiagnostics.$changeMany: missing entries".into()));
    };

    if let Some(lsp) = cx.try_global::<LanguageServersGlobal>().map(|g| g.0.clone()) {
        lsp.update(cx, |s, cx| {
            for entry in entries {
                let Some(arr) = entry.as_array() else {
                    continue;
                };
                let Some(uri) = arr.first().and_then(convert::to_lsp_uri) else {
                    continue;
                };
                let items = arr
                    .get(1)
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .filter_map(convert::marker_to_diagnostic)
                            .collect()
                    })
                    .unwrap_or_default();
                s.set_owner_diagnostics(owner, uri, items, cx);
            }
        });
    }

    if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
        eh.update(cx, |svc, _| {
            svc.diagnostics_mut().mark_owner_active(owner.to_owned());
        });
    }

    Routed::Now(Ok(Reply::Empty))
}

fn handle_clear(req: &Request, cx: &mut Context<Workbench>) -> Routed {
    let Some(owner) = req.args.first().and_then(Value::as_str) else {
        return Routed::Now(Err("MainThreadDiagnostics.$clear: missing owner".into()));
    };

    if let Some(lsp) = cx.try_global::<LanguageServersGlobal>().map(|g| g.0.clone()) {
        lsp.update(cx, |s, cx| {
            s.clear_owner_diagnostics(owner, cx);
        });
    }

    if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
        eh.update(cx, |svc, _| {
            svc.diagnostics_mut().remove_owner(owner);
        });
    }

    Routed::Now(Ok(Reply::Empty))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::editor_view::{EditorView, Syntax, SyntaxGlobal};
    use crate::exthost::{
        ExtHostGlobal, ExtHostService, ExtensionsGlobal, OutputChannels, OutputChannelsGlobal,
        fixture_ext_dir,
    };
    use crate::lsp::{LanguageServers, LanguageServersGlobal};
    use crate::scale::UiScale;
    use edoctsur_editor::EditorState;
    use edoctsur_exthost::host::{FakeHost, FakeHostCmd, HostEvent, HostHandle};
    use edoctsur_exthost::uri::file_uri;
    use edoctsur_extensions::Extension;
    use edoctsur_lsp::uri::path_to_uri;
    use edoctsur_theme::Theme;
    use gpui::{AppContext, TestAppContext};
    use lsp_types::{Diagnostic, DiagnosticSeverity, Position as LspPos, Range as LspRange};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    fn load_dark_2026() -> Theme {
        Theme::load(
            &crate::resources::resources_dir()
                .join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap()
    }

    type FakeHosts = Rc<RefCell<Vec<FakeHost>>>;

    fn boot_diag_host(
        cx: &mut TestAppContext,
    ) -> (
        gpui::Entity<ExtHostService>,
        gpui::Entity<LanguageServers>,
        gpui::Entity<Workbench>,
        FakeHosts,
        &mut gpui::VisualTestContext,
    ) {
        let fakes: Rc<RefCell<Vec<FakeHost>>> = Rc::new(RefCell::new(Vec::new()));
        let fakes_c = fakes.clone();
        let svc = ExtHostService::with_starter(move |_| {
            let (h, rx, fake) = HostHandle::fake();
            fakes_c.borrow_mut().push(fake);
            Ok((h, rx))
        });
        let ext = Extension {
            id: "acme.diag".to_owned(),
            dir: fixture_ext_dir("acme.diag"),
            builtin: false,
            manifest: json!({
                "name": "diag",
                "publisher": "acme",
                "version": "1.0.0",
                "main": "./out/ext.js",
                "activationEvents": ["*"],
            }),
        };
        let theme = load_dark_2026();
        let syntax = Arc::new(Syntax::new(&edoctsur_extensions::Contributions::default(), &theme));
        let oc = cx.new(|_| OutputChannels::new());
        let eh = cx.new(|_| svc);
        let lsp = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(theme));
            cx.set_global(SyntaxGlobal(syntax));
            cx.set_global(UiScale(1.0));
            cx.set_global(ExtensionsGlobal(vec![ext]));
            cx.set_global(OutputChannelsGlobal(oc));
            cx.set_global(LanguageServersGlobal(lsp.clone()));
            cx.set_global(ExtHostGlobal(eh.clone()));
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();

        eh.update(vcx, |s, cx| s.fire("*", cx));
        vcx.run_until_parked();
        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        (eh, lsp, wb, fakes, vcx)
    }

    #[gpui::test]
    fn markers_merge_with_lsp(cx: &mut TestAppContext) {
        let (_eh, lsp, wb, fakes, vcx) = boot_diag_host(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.rs");
        std::fs::write(&file, "let speling = 1;\n").unwrap();
        let lsp_uri = path_to_uri(&file);

        let buf = edoctsur_text::load(&file).unwrap();
        let view = vcx.new(|cx| EditorView::new(EditorState::new(buf), Some(file.clone()), cx));

        // 1. LSP publishes an error on `let`.
        lsp.update(vcx, |s, cx| {
            s.set_owner_diagnostics(
                "rust-analyzer",
                lsp_uri.clone(),
                vec![Diagnostic {
                    range: LspRange::new(LspPos::new(0, 0), LspPos::new(0, 3)),
                    severity: Some(DiagnosticSeverity::ERROR),
                    source: Some("rustc".into()),
                    message: "lsp error".into(),
                    ..Default::default()
                }],
                cx,
            );
        });
        vcx.run_until_parked();

        // 2. Extension publishes a warning on `speling` via MainThreadDiagnostics.$changeMany.
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 10,
            actor: "MainThreadDiagnostics",
            method: "$changeMany".into(),
            args: vec![
                json!("cSpell"),
                json!([[
                    file_uri(&file),
                    [{
                        "severity": 4,
                        "message": "Unknown word (speling)",
                        "source": "cSpell",
                        "startLineNumber": 1,
                        "startColumn": 5,
                        "endLineNumber": 1,
                        "endColumn": 12
                    }]
                ]]),
            ],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();

        // Both appear in Problems (`all_diagnostics`) and as squiggle runs on the line.
        let all = wb.read_with(vcx, |w, cx| w.all_diagnostics(cx));
        let for_file = all.for_path(&file);
        assert_eq!(for_file.len(), 2);
        assert_eq!(all.counts(), (1, 1));
        assert!(for_file.iter().any(|d| d.message == "lsp error"));
        assert!(for_file.iter().any(|d| d.message == "Unknown word (speling)"));

        let squiggles = view.read_with(vcx, |v, cx| {
            v.line_text_runs(0, cx)
                .into_iter()
                .filter(|r| r.underline.as_ref().is_some_and(|u| u.wavy))
                .count()
        });
        assert_eq!(squiggles, 2, "both LSP and extension diagnostics must draw squiggles");

        // 3. $clear("cSpell") removes only cSpell's diagnostic; the LSP one stays.
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 11,
            actor: "MainThreadDiagnostics",
            method: "$clear".into(),
            args: vec![json!("cSpell")],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();

        let after = wb.read_with(vcx, |w, cx| w.all_diagnostics(cx));
        let remaining = after.for_path(&file);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].message, "lsp error");
        assert_eq!(after.counts(), (1, 0));
    }

    #[gpui::test]
    fn markers_sent_to_host(cx: &mut TestAppContext) {
        let (_eh, lsp, _wb, fakes, vcx) = boot_diag_host(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("err.rs");
        std::fs::write(&file, "let x = 1;\n").unwrap();
        let lsp_uri = path_to_uri(&file);

        // Two rapid LSP diagnostic updates on the same file must coalesce into one $acceptMarkersChange.
        lsp.update(vcx, |s, cx| {
            s.set_owner_diagnostics(
                "rust-analyzer",
                lsp_uri.clone(),
                vec![Diagnostic {
                    range: LspRange::new(LspPos::new(0, 0), LspPos::new(0, 3)),
                    severity: Some(DiagnosticSeverity::WARNING),
                    message: "first".into(),
                    ..Default::default()
                }],
                cx,
            );
            notify_diagnostics_changed(&lsp_uri, cx);
        });
        lsp.update(vcx, |s, cx| {
            s.set_owner_diagnostics(
                "rust-analyzer",
                lsp_uri.clone(),
                vec![Diagnostic {
                    range: LspRange::new(LspPos::new(0, 4), LspPos::new(0, 5)),
                    severity: Some(DiagnosticSeverity::ERROR),
                    source: Some("rustc".into()),
                    message: "second".into(),
                    ..Default::default()
                }],
                cx,
            );
            notify_diagnostics_changed(&lsp_uri, cx);
        });
        vcx.run_until_parked();

        // Advance clock by 60 ms (within 100 ms): one coalesced call arrives.
        vcx.background_executor.advance_clock(Duration::from_millis(60));
        vcx.run_until_parked();

        let mut marker_calls = Vec::new();
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Call { actor, method, args, .. } = cmd
                && actor == "ExtHostDiagnostics"
                && method == "$acceptMarkersChange"
            {
                marker_calls.push(args);
            }
        }
        assert_eq!(marker_calls.len(), 1, "updates within coalesce window must coalesce into 1 call");
        let entries = marker_calls[0][0].as_array().expect("entries array");
        assert_eq!(entries.len(), 1);
        let markers = entries[0][1].as_array().expect("markers array");
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0]["message"], "second");
        assert_eq!(markers[0]["severity"], 8);
        assert_eq!(markers[0]["startLineNumber"], 1);
        assert_eq!(markers[0]["startColumn"], 5);
    }
}
