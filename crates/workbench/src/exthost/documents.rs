//! Document and editor synchronization with the extension host
//! (`MainThreadDocuments`, `MainThreadTextEditors`, `MainThreadBulkEdits`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use edoctsur_editor::{EditOptions, Selection};
use edoctsur_exthost::host::{Reply, Request};
use edoctsur_exthost::uri::{file_uri, uri_path};
use edoctsur_text::{Buffer, Edit, Eol, Position, Range, TextChange, save_atomic};
use gpui::{App, Context, Entity, WeakEntity, Window};
use serde_json::{Map, Value, json};

use crate::app::Workbench;
use crate::editor_area::TabContent;
use crate::editor_view::{EditorView, SyntaxGlobal};
use crate::exthost::ExtHostGlobal;
use crate::exthost::convert::{self, from_irange, to_irange, to_iselection, uri_key};
use crate::exthost::router::Routed;

const MAX_BACKGROUND_DOCS: usize = 50;

/// Extension-host mirror metadata kept on each `EditorView` next to `lsp_doc`.
#[derive(Clone, Debug)]
pub struct DocMirror {
    pub uri: Value,
    pub version: u32,
    pub lang: String,
}

impl DocMirror {
    pub fn new(uri: Value, lang: String) -> Self {
        Self {
            uri,
            version: 1,
            lang,
        }
    }
}

/// Stable editor id sent to the extension host (`"e<entity id>"`).
pub fn editor_id(view: &Entity<EditorView>) -> String {
    format!("e{}", view.entity_id().as_u64())
}

/// Builds a Code-OSS `UriComponents` for an untitled document.
pub fn untitled_uri(name: &str) -> Value {
    json!({
        "$mid": 1,
        "scheme": "untitled",
        "authority": "",
        "path": name,
        "external": format!("untitled:{name}"),
    })
}

/// Looks up an open `EditorView` by its extension-host editor id (`"e<id>"`).
pub fn view_for_editor_id(id: &str, cx: &App) -> Option<Entity<EditorView>> {
    let g = cx.try_global::<ExtHostGlobal>()?;
    g.0.read(cx).documents().view_for_editor_id(id)
}

/// Looks up an open `EditorView` by its Code-OSS `UriComponents`.
pub fn view_for_uri(uri: &Value, cx: &App) -> Option<Entity<EditorView>> {
    let key = uri_key(uri)?;
    let g = cx.try_global::<ExtHostGlobal>()?;
    g.0.read(cx).documents().view_for_uri(&key, cx)
}

struct BackgroundDoc {
    uri: Value,
    text: String,
    lang: String,
}

/// Tracks open views, background documents, and what the running host has already received.
pub struct DocSync {
    views: HashMap<String, WeakEntity<EditorView>>,
    synced_docs: HashMap<String, Value>,
    synced_editors: HashSet<String>,
    synced_active: Option<String>,
    background_docs: HashMap<String, BackgroundDoc>,
    background_order: VecDeque<String>,
    fired_languages: HashSet<String>,
    next_untitled: u64,
}

impl Default for DocSync {
    fn default() -> Self {
        Self::new()
    }
}

impl DocSync {
    pub fn new() -> Self {
        Self {
            views: HashMap::new(),
            synced_docs: HashMap::new(),
            synced_editors: HashSet::new(),
            synced_active: None,
            background_docs: HashMap::new(),
            background_order: VecDeque::new(),
            fired_languages: HashSet::new(),
            next_untitled: 0,
        }
    }

    /// Clears host-side sync state when the host stops or restarts, keeping open view refs.
    pub fn reset_host_state(&mut self) {
        self.synced_docs.clear();
        self.synced_editors.clear();
        self.synced_active = None;
        self.background_docs.clear();
        self.background_order.clear();
    }

    pub fn register_view(&mut self, view: &Entity<EditorView>) {
        self.views.insert(editor_id(view), view.downgrade());
    }

    pub fn unregister_view(&mut self, id: &str) {
        self.views.remove(id);
    }

    pub fn view_for_editor_id(&self, id: &str) -> Option<Entity<EditorView>> {
        self.views.get(id).and_then(WeakEntity::upgrade)
    }

    pub fn view_for_uri(&self, key: &str, cx: &App) -> Option<Entity<EditorView>> {
        self.views.values().find_map(|weak| {
            let v = weak.upgrade()?;
            let v_key = uri_key(&v.read(cx).ext_doc().uri)?;
            (v_key == key).then_some(v)
        })
    }

    fn next_untitled_uri(&mut self) -> Value {
        self.next_untitled += 1;
        untitled_uri(&format!("Untitled-{}", self.next_untitled))
    }

    fn insert_background(&mut self, key: String, doc: BackgroundDoc) -> Vec<Value> {
        let mut evicted = Vec::new();
        if !self.background_docs.contains_key(&key) {
            self.background_order.push_back(key.clone());
        }
        self.background_docs.insert(key, doc);
        while self.background_order.len() > MAX_BACKGROUND_DOCS {
            if let Some(old_key) = self.background_order.pop_front()
                && let Some(old_doc) = self.background_docs.remove(&old_key)
                && self.synced_docs.remove(&old_key).is_some()
            {
                evicted.push(old_doc.uri);
            }
        }
        evicted
    }

    fn take_background(&mut self, key: &str) -> Option<BackgroundDoc> {
        let doc = self.background_docs.remove(key)?;
        self.background_order.retain(|k| k != key);
        Some(doc)
    }

    /// Builds the initial `$acceptDocumentsAndEditorsDelta` payload when the host starts.
    pub(crate) fn build_initial_delta(
        &mut self,
        active_id: Option<String>,
        cx: &App,
    ) -> Value {
        self.reset_host_state();
        self.views.retain(|_, w| w.upgrade().is_some());

        let mut added_docs = Vec::new();
        let mut added_editors = Vec::new();
        let mut ordered_ids: Vec<String> = self.views.keys().cloned().collect();
        ordered_ids.sort();

        for ed_id in ordered_ids {
            let Some(view) = self.views.get(&ed_id).and_then(WeakEntity::upgrade) else {
                continue;
            };
            let v = view.read(cx);
            let doc = v.ext_doc();
            if let Some(key) = uri_key(&doc.uri)
                && !self.synced_docs.contains_key(&key)
            {
                added_docs.push(model_added_data_from_view(v));
                self.synced_docs.insert(key, doc.uri.clone());
            }
            added_editors.push(editor_add_data(&ed_id, v));
            self.synced_editors.insert(ed_id);
        }

        let valid_active = active_id.filter(|id| self.synced_editors.contains(id));
        self.synced_active = valid_active.clone();

        let mut delta = Map::new();
        if !added_docs.is_empty() {
            delta.insert("addedDocuments".into(), Value::Array(added_docs));
        }
        if !added_editors.is_empty() {
            delta.insert("addedEditors".into(), Value::Array(added_editors));
        }
        if let Some(active) = valid_active {
            delta.insert("newActiveEditor".into(), Value::String(active));
        }
        Value::Object(delta)
    }
}

fn eol_str(eol: Eol) -> &'static str {
    match eol {
        Eol::Lf => "\n",
        Eol::CrLf => "\r\n",
    }
}

fn lines_from_buffer(buf: &Buffer) -> Vec<String> {
    (0..buf.line_count()).map(|i| buf.line(i)).collect()
}

fn model_added_data(
    uri: &Value,
    version_id: u32,
    lines: Vec<String>,
    eol: Eol,
    lang: &str,
    is_dirty: bool,
) -> Value {
    json!({
        "uri": uri,
        "versionId": version_id,
        "lines": lines,
        "EOL": eol_str(eol),
        "languageId": lang,
        "isDirty": is_dirty,
        "encoding": "utf8",
    })
}

fn model_added_data_from_view(v: &EditorView) -> Value {
    let doc = v.ext_doc();
    model_added_data(
        &doc.uri,
        doc.version,
        lines_from_buffer(&v.state.buffer),
        v.state.buffer.eol(),
        &doc.lang,
        v.state.buffer.is_dirty(),
    )
}

pub(crate) fn resolved_options(opts: &EditOptions) -> Value {
    json!({
        "tabSize": opts.tab_size,
        "indentSize": opts.tab_size,
        "originalIndentSize": "tabSize",
        "insertSpaces": opts.insert_spaces,
        "cursorStyle": 1,
        "lineNumbers": 1,
    })
}

fn editor_add_data(id: &str, v: &EditorView) -> Value {
    let selections: Vec<Value> = v
        .state
        .selections()
        .iter()
        .copied()
        .map(to_iselection)
        .collect();
    let visible = vec![to_irange(v.visible_range())];
    json!({
        "id": id,
        "documentUri": v.ext_doc().uri,
        "options": resolved_options(&v.state.options),
        "selections": selections,
        "visibleRanges": visible,
        "editorPosition": 1,
    })
}

/// Reconciles the workbench's open text tabs and active editor with the extension host.
pub fn sync_workbench(wb: &Workbench, cx: &mut App) {
    let Some(g) = cx.try_global::<ExtHostGlobal>() else {
        return;
    };
    let svc_entity = g.0.clone();

    let mut open_views: Vec<(String, Entity<EditorView>)> = wb
        .area
        .content
        .values()
        .filter_map(|c| match c {
            TabContent::Text(v) => Some((editor_id(v), v.clone())),
            _ => None,
        })
        .collect();
    open_views.sort_by(|a, b| a.0.cmp(&b.0));

    let active_id = wb.area.active_view().map(editor_id);

    let mut languages_to_fire = Vec::new();
    let mut delta_to_send: Option<Value> = None;

    svc_entity.update(cx, |svc, cx| {
        let mut live_ids = HashSet::with_capacity(open_views.len());
        let mut live_doc_keys = HashSet::with_capacity(open_views.len());
        let mut added_docs = Vec::new();
        let mut added_editors = Vec::new();

        for (ed_id, view) in &open_views {
            live_ids.insert(ed_id.clone());
            svc.documents_mut().register_view(view);
            let v = view.read(cx);
            let doc = v.ext_doc();
            let lang = doc.lang.clone();
            if svc.documents_mut().fired_languages.insert(lang.clone()) {
                languages_to_fire.push(lang);
            }
            if let Some(key) = uri_key(&doc.uri) {
                live_doc_keys.insert(key.clone());
                // Promote any background model to the open tab without re-adding the document.
                svc.documents_mut().take_background(&key);
                if svc.is_running() && !svc.documents().synced_docs.contains_key(&key) {
                    added_docs.push(model_added_data_from_view(v));
                    svc.documents_mut()
                        .synced_docs
                        .insert(key, doc.uri.clone());
                }
            }
            if svc.is_running() && !svc.documents().synced_editors.contains(ed_id) {
                added_editors.push(editor_add_data(ed_id, v));
                svc.documents_mut().synced_editors.insert(ed_id.clone());
            }
        }

        // Prune closed views from the registry.
        svc.documents_mut()
            .views
            .retain(|id, w| live_ids.contains(id) && w.upgrade().is_some());

        if svc.is_running() {
            let removed_editors: Vec<String> = svc
                .documents()
                .synced_editors
                .iter()
                .filter(|id| !live_ids.contains(*id))
                .cloned()
                .collect();
            for id in &removed_editors {
                svc.documents_mut().synced_editors.remove(id);
            }

            let removed_doc_keys: Vec<String> = svc
                .documents()
                .synced_docs
                .keys()
                .filter(|k| {
                    !live_doc_keys.contains(*k) && !svc.documents().background_docs.contains_key(*k)
                })
                .cloned()
                .collect();
            let mut removed_docs = Vec::with_capacity(removed_doc_keys.len());
            for k in removed_doc_keys {
                if let Some(uri) = svc.documents_mut().synced_docs.remove(&k) {
                    removed_docs.push(uri);
                }
            }

            let valid_active = active_id.filter(|id| svc.documents().synced_editors.contains(id));
            let active_changed = valid_active != svc.documents().synced_active;
            if active_changed {
                svc.documents_mut().synced_active = valid_active.clone();
            }

            let mut delta = Map::new();
            if !removed_docs.is_empty() {
                delta.insert("removedDocuments".into(), Value::Array(removed_docs));
            }
            if !added_docs.is_empty() {
                delta.insert("addedDocuments".into(), Value::Array(added_docs));
            }
            if !removed_editors.is_empty() {
                delta.insert(
                    "removedEditors".into(),
                    Value::Array(removed_editors.into_iter().map(Value::String).collect()),
                );
            }
            if !added_editors.is_empty() {
                delta.insert("addedEditors".into(), Value::Array(added_editors));
            }
            if active_changed {
                delta.insert(
                    "newActiveEditor".into(),
                    valid_active.map_or(Value::Null, Value::String),
                );
            }
            if !delta.is_empty() {
                delta_to_send = Some(Value::Object(delta));
            }
        }
    });

    if let Some(delta) = delta_to_send {
        svc_entity.update(cx, |svc, cx| {
            svc.call_detached(
                "ExtHostDocumentsAndEditors",
                "$acceptDocumentsAndEditorsDelta",
                vec![delta],
                cx,
            );
        });
    }

    for lang in languages_to_fire {
        let ev = format!("onLanguage:{lang}");
        svc_entity.update(cx, |svc, cx| svc.fire(&ev, cx));
    }
}

/// Notifies the host that an open editor became active (e.g. via focus).
pub fn notify_active_editor(view: &Entity<EditorView>, cx: &mut App) {
    let Some(g) = cx.try_global::<ExtHostGlobal>() else {
        return;
    };
    let ed_id = editor_id(view);
    let svc_entity = g.0.clone();
    svc_entity.update(cx, |svc, cx| {
        if !svc.is_running() || !svc.documents().synced_editors.contains(&ed_id) {
            return;
        }
        if svc.documents().synced_active.as_deref() == Some(ed_id.as_str()) {
            return;
        }
        svc.documents_mut().synced_active = Some(ed_id.clone());
        svc.call_detached(
            "ExtHostDocumentsAndEditors",
            "$acceptDocumentsAndEditorsDelta",
            vec![json!({ "newActiveEditor": ed_id })],
            cx,
        );
    });
}

/// Sends `ExtHostDocuments.$acceptModelChanged` for a batch of pre-edit buffer changes.
pub fn notify_model_changed(
    doc: &DocMirror,
    eol: Eol,
    changes: &[TextChange],
    is_undoing: bool,
    is_redoing: bool,
    is_dirty: bool,
    cx: &mut App,
) {
    let Some(g) = cx.try_global::<ExtHostGlobal>() else {
        return;
    };
    let svc_entity = g.0.clone();
    let changes_json: Vec<Value> = changes
        .iter()
        .map(|c| {
            json!({
                "range": to_irange(c.range),
                "rangeOffset": c.range_offset,
                "rangeLength": c.range_length,
                "text": c.text,
            })
        })
        .collect();
    let event = json!({
        "changes": changes_json,
        "eol": eol_str(eol),
        "versionId": doc.version,
        "isUndoing": is_undoing,
        "isRedoing": is_redoing,
        "isEolChange": false,
        "isFlush": false,
    });
    let uri = doc.uri.clone();
    svc_entity.update(cx, |svc, cx| {
        if !svc.is_running() {
            return;
        }
        svc.call_detached(
            "ExtHostDocuments",
            "$acceptModelChanged",
            vec![uri, event, json!(is_dirty)],
            cx,
        );
    });
}

/// Sends `ExtHostDocuments.$acceptModelSaved` (and clears dirty state).
pub fn notify_model_saved(uri: &Value, cx: &mut App) {
    let Some(g) = cx.try_global::<ExtHostGlobal>() else {
        return;
    };
    let svc_entity = g.0.clone();
    svc_entity.update(cx, |svc, cx| {
        if !svc.is_running() {
            return;
        }
        svc.call_detached(
            "ExtHostDocuments",
            "$acceptDirtyStateChanged",
            vec![uri.clone(), json!(false)],
            cx,
        );
        svc.call_detached(
            "ExtHostDocuments",
            "$acceptModelSaved",
            vec![uri.clone()],
            cx,
        );
    });
}

/// Sends `ExtHostDocuments.$acceptModelLanguageChanged` and fires `onLanguage:<lang>`.
pub fn notify_language_changed(uri: &Value, lang: &str, cx: &mut App) {
    let Some(g) = cx.try_global::<ExtHostGlobal>() else {
        return;
    };
    let svc_entity = g.0.clone();
    let ev = format!("onLanguage:{lang}");
    svc_entity.update(cx, |svc, cx| {
        if svc.is_running() {
            svc.call_detached(
                "ExtHostDocuments",
                "$acceptModelLanguageChanged",
                vec![uri.clone(), json!(lang)],
                cx,
            );
        }
        svc.documents_mut().fired_languages.insert(lang.to_owned());
        svc.fire(&ev, cx);
    });
}

/// Replaces an open document's URI in the host (used on Save As).
pub fn notify_document_renamed(
    ed_id: &str,
    old_uri: &Value,
    v: &EditorView,
    cx: &mut App,
) {
    let Some(g) = cx.try_global::<ExtHostGlobal>() else {
        return;
    };
    let svc_entity = g.0.clone();
    let new_doc = v.ext_doc();
    let new_uri = new_doc.uri.clone();
    let new_lang = new_doc.lang.clone();
    let model_data = model_added_data_from_view(v);
    let editor_data = editor_add_data(ed_id, v);

    svc_entity.update(cx, |svc, cx| {
        if svc.is_running() && svc.documents().synced_editors.contains(ed_id) {
            if let Some(old_key) = uri_key(old_uri) {
                svc.documents_mut().synced_docs.remove(&old_key);
            }
            if let Some(new_key) = uri_key(&new_uri) {
                svc.documents_mut().take_background(&new_key);
                svc.documents_mut().synced_docs.insert(new_key, new_uri);
            }
            let was_active = svc.documents().synced_active.as_deref() == Some(ed_id);
            let mut delta = Map::new();
            delta.insert("removedEditors".into(), json!([ed_id]));
            delta.insert("removedDocuments".into(), json!([old_uri]));
            delta.insert("addedDocuments".into(), json!([model_data]));
            delta.insert("addedEditors".into(), json!([editor_data]));
            if was_active {
                delta.insert("newActiveEditor".into(), json!(ed_id));
            }
            svc.call_detached(
                "ExtHostDocumentsAndEditors",
                "$acceptDocumentsAndEditorsDelta",
                vec![Value::Object(delta)],
                cx,
            );
        }
        let ev = format!("onLanguage:{new_lang}");
        svc.documents_mut().fired_languages.insert(new_lang);
        svc.fire(&ev, cx);
    });
}

/// Sends `ExtHostEditors.$acceptEditorPropertiesChanged` when selections, visible ranges, or options changed.
pub fn notify_editor_properties_changed(
    ed_id: &str,
    options: Option<Value>,
    selections: Option<Vec<Selection>>,
    visible_ranges: Option<Vec<Range>>,
    cx: &mut App,
) {
    if options.is_none() && selections.is_none() && visible_ranges.is_none() {
        return;
    }
    let Some(g) = cx.try_global::<ExtHostGlobal>() else {
        return;
    };
    let svc_entity = g.0.clone();
    let props = json!({
        "options": options.unwrap_or(Value::Null),
        "selections": selections.map(|sels| json!({
            "selections": sels.into_iter().map(to_iselection).collect::<Vec<_>>(),
            "source": "keyboard",
        })).unwrap_or(Value::Null),
        "visibleRanges": visible_ranges
            .map(|rs| Value::Array(rs.into_iter().map(to_irange).collect()))
            .unwrap_or(Value::Null),
    });
    svc_entity.update(cx, |svc, cx| {
        if !svc.is_running() || !svc.documents().synced_editors.contains(ed_id) {
            return;
        }
        svc.call_detached(
            "ExtHostEditors",
            "$acceptEditorPropertiesChanged",
            vec![json!(ed_id), props],
            cx,
        );
    });
}

// ---- MainThread RPC handlers -------------------------------------------------------------------

/// Handles `MainThreadTextEditors.*` requests owned by Task 6.
pub fn handle_text_editors(
    req: &Request,
    wb: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Routed {
    match req.method.as_str() {
        "$tryApplyEdits" => handle_try_apply_edits(req, cx),
        "$trySetSelections" => handle_try_set_selections(req, cx),
        "$tryRevealRange" => handle_try_reveal_range(req, cx),
        "$trySetOptions" => handle_try_set_options(req, cx),
        "$tryShowTextDocument" => handle_try_show_text_document(req, wb, window, cx),
        "$tryShowEditor" => handle_try_show_editor(req, wb, window, cx),
        "$tryHideEditor" => handle_try_hide_editor(req, wb, window, cx),
        "$tryInsertSnippet" => handle_try_insert_snippet(req, cx),
        _ => Routed::Now(Err(format!("not implemented: {}.{}", req.actor, req.method))),
    }
}

/// Handles `MainThreadBulkEdits.$tryApplyWorkspaceEdit`.
pub fn handle_bulk_edits(
    req: &Request,
    _wb: &mut Workbench,
    cx: &mut Context<Workbench>,
) -> Routed {
    let Some(dto) = req.args.first() else {
        return Routed::Now(Ok(Reply::Json(json!(false))));
    };
    let Some(ws_edit) = convert::workspace_edit(dto) else {
        return Routed::Now(Ok(Reply::Json(json!(false))));
    };

    // Check optional per-edit versionId against open editors before mutating anything.
    let root = dto.get("value").filter(|v| v.get("edits").is_some()).unwrap_or(dto);
    if let Some(entries) = root.get("edits").and_then(Value::as_array) {
        for entry in entries {
            if let (Some(res), Some(expected_ver)) = (
                entry.get("resource"),
                entry.get("versionId").and_then(Value::as_u64),
            ) && let Some(view) = view_for_uri(res, cx)
                && u64::from(view.read(cx).ext_doc().version) != expected_ver
            {
                return Routed::Now(Ok(Reply::Json(json!(false))));
            }
        }
    }

    let req_id = req.req;
    // Apply outside Workbench's borrow because `apply_workspace_edit` updates Workbench windows.
    cx.spawn(async move |_, cx| {
        let applied = cx.update(|cx| crate::lsp::apply::apply_workspace_edit(ws_edit, cx).is_ok());
        cx.update(|cx| {
            if let Some(g) = cx.try_global::<ExtHostGlobal>() {
                g.0.read(cx).reply(req_id, Ok(Reply::Json(json!(applied))));
            }
        });
    })
    .detach();
    Routed::Later
}

/// Handles `MainThreadDocuments.*` requests.
pub fn handle_documents(
    req: &Request,
    wb: &mut Workbench,
    cx: &mut Context<Workbench>,
) -> Routed {
    match req.method.as_str() {
        "$trySaveDocument" => handle_try_save_document(req, wb, cx),
        "$tryOpenDocument" => handle_try_open_document(req, cx),
        "$tryCreateDocument" => handle_try_create_document(req, cx),
        _ => Routed::Now(Err(format!("not implemented: {}.{}", req.actor, req.method))),
    }
}

fn handle_try_apply_edits(req: &Request, cx: &mut Context<Workbench>) -> Routed {
    let Some(id) = req.args.first().and_then(Value::as_str) else {
        return Routed::Now(Err("missing editor id".into()));
    };
    let Some(version_id) = req.args.get(1).and_then(Value::as_u64) else {
        return Routed::Now(Err("missing modelVersionId".into()));
    };
    let Some(raw_edits) = req.args.get(2).and_then(Value::as_array) else {
        return Routed::Now(Err("missing edits".into()));
    };
    let opts = req.args.get(3);

    let Some(view) = view_for_editor_id(id, cx) else {
        return Routed::Now(Err(format!("TextEditor({id}) not found")));
    };

    if u64::from(view.read(cx).ext_doc().version) != version_id {
        return Routed::Now(Ok(Reply::Json(json!(false))));
    }

    let mut edits = Vec::with_capacity(raw_edits.len());
    for raw in raw_edits {
        let Some(range) = raw.get("range").and_then(from_irange) else {
            return Routed::Now(Ok(Reply::Json(json!(false))));
        };
        let text = raw
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        edits.push(Edit { range, text });
    }

    // Validate non-overlapping ranges before mutating the buffer.
    let clamped_non_overlapping = {
        let buf = &view.read(cx).state.buffer;
        let mut spans: Vec<(Position, Position)> = edits
            .iter()
            .map(|e| (buf.clamp(e.range.start), buf.clamp(e.range.end)))
            .collect();
        spans.sort_by_key(|(s, e)| (*s, *e));
        spans.windows(2).all(|w| w[0].1 <= w[1].0)
    };
    if !clamped_non_overlapping {
        return Routed::Now(Ok(Reply::Json(json!(false))));
    }

    let new_eol = opts
        .and_then(|o| o.get("setEndOfLine"))
        .and_then(Value::as_u64)
        .and_then(|v| match v {
            0 => Some(Eol::Lf),
            1 => Some(Eol::CrLf),
            _ => None,
        });

    view.update(cx, |v, cx| {
        if let Some(eol) = new_eol {
            v.state.buffer.set_eol(eol);
        }
        v.apply_server_edits(&edits, false, cx);
    });

    Routed::Now(Ok(Reply::Json(json!(true))))
}

fn handle_try_set_selections(req: &Request, cx: &mut Context<Workbench>) -> Routed {
    let Some(id) = req.args.first().and_then(Value::as_str) else {
        return Routed::Now(Err("missing editor id".into()));
    };
    let Some(view) = view_for_editor_id(id, cx) else {
        return Routed::Now(Err(format!("TextEditor({id}) not found")));
    };
    let sels: Vec<Selection> = req
        .args
        .get(1)
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(convert::selection).collect())
        .unwrap_or_default();
    if !sels.is_empty() {
        view.update(cx, |v, cx| v.set_selections(sels, cx));
    }
    Routed::Now(Ok(Reply::Empty))
}

fn handle_try_reveal_range(req: &Request, cx: &mut Context<Workbench>) -> Routed {
    let Some(id) = req.args.first().and_then(Value::as_str) else {
        return Routed::Now(Err("missing editor id".into()));
    };
    let Some(view) = view_for_editor_id(id, cx) else {
        return Routed::Now(Err(format!("TextEditor({id}) not found")));
    };
    let Some(range) = req.args.get(1).and_then(from_irange) else {
        return Routed::Now(Err("invalid range".into()));
    };
    let reveal_type = req.args.get(2).and_then(Value::as_u64).unwrap_or(0) as u32;
    view.update(cx, |v, cx| v.reveal_range_mode(range, reveal_type, cx));
    Routed::Now(Ok(Reply::Empty))
}

fn handle_try_set_options(req: &Request, cx: &mut Context<Workbench>) -> Routed {
    let Some(id) = req.args.first().and_then(Value::as_str) else {
        return Routed::Now(Err("missing editor id".into()));
    };
    let Some(view) = view_for_editor_id(id, cx) else {
        return Routed::Now(Err(format!("TextEditor({id}) not found")));
    };
    let opts = req.args.get(1);
    let tab_size = opts
        .and_then(|o| o.get("tabSize"))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0);
    let insert_spaces = opts
        .and_then(|o| o.get("insertSpaces"))
        .and_then(Value::as_bool);
    view.update(cx, |v, cx| v.set_editor_options(tab_size, insert_spaces, cx));
    Routed::Now(Ok(Reply::Empty))
}

fn handle_try_show_text_document(
    req: &Request,
    wb: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Routed {
    let Some(resource) = req.args.first() else {
        return Routed::Now(Ok(Reply::Json(Value::Null)));
    };
    let opts = req.args.get(1);
    let preserve_focus = opts
        .and_then(|o| o.get("preserveFocus"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let selection = opts.and_then(|o| o.get("selection")).and_then(from_irange);

    let view = if let Some(existing) = view_for_uri(resource, cx) {
        if let Some((&tab_id, _)) = wb.area.content.iter().find(|(_, c)| {
            matches!(c, TabContent::Text(v) if v.entity_id() == existing.entity_id())
        }) {
            wb.area.model.activate(tab_id);
            wb.tabs_changed(!preserve_focus, window, cx);
        }
        Some(existing)
    } else if let Some(path) = uri_path(resource) {
        wb.open_path(path, false, window, cx);
        if preserve_focus {
            // open_path with preview=false focuses; acceptable for now when opening a new tab.
        }
        view_for_uri(resource, cx)
    } else if let Some(key) = uri_key(resource) {
        // Promote a background untitled doc if present.
        let bg = cx
            .try_global::<ExtHostGlobal>()
            .map(|g| g.0.clone())
            .and_then(|eh| eh.update(cx, |s, _| s.documents_mut().take_background(&key)));
        if let Some(doc) = bg {
            wb.open_untitled_text(&doc.text, &doc.lang, window, cx);
            if let Some(view) = wb.area.active_view().cloned() {
                view.update(cx, |v, _| v.set_ext_doc_uri(doc.uri));
                sync_workbench(wb, cx);
                Some(view)
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    if let Some(ref view) = view
        && let Some(range) = selection
    {
        view.update(cx, |v, cx| v.select_range(range, cx));
    }

    let reply = view.map_or(Value::Null, |v| Value::String(editor_id(&v)));
    Routed::Now(Ok(Reply::Json(reply)))
}

fn handle_try_show_editor(
    req: &Request,
    wb: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Routed {
    if let Some(id) = req.args.first().and_then(Value::as_str)
        && let Some((&tab_id, _)) = wb.area.content.iter().find(|(_, c)| {
            matches!(c, TabContent::Text(v) if editor_id(v) == id)
        })
    {
        wb.area.model.activate(tab_id);
        wb.tabs_changed(true, window, cx);
    }
    Routed::Now(Ok(Reply::Empty))
}

fn handle_try_hide_editor(
    req: &Request,
    wb: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Routed {
    if let Some(id) = req.args.first().and_then(Value::as_str)
        && let Some((&tab_id, _)) = wb.area.content.iter().find(|(_, c)| {
            matches!(c, TabContent::Text(v) if editor_id(v) == id)
        })
    {
        wb.close_tab(tab_id, window, cx);
    }
    Routed::Now(Ok(Reply::Empty))
}

fn handle_try_insert_snippet(req: &Request, cx: &mut Context<Workbench>) -> Routed {
    let Some(id) = req.args.first().and_then(Value::as_str) else {
        return Routed::Now(Err("missing editor id".into()));
    };
    let Some(version_id) = req.args.get(1).and_then(Value::as_u64) else {
        return Routed::Now(Err("missing modelVersionId".into()));
    };
    let Some(template) = req.args.get(2).and_then(Value::as_str) else {
        return Routed::Now(Err("missing snippet template".into()));
    };
    let Some(view) = view_for_editor_id(id, cx) else {
        return Routed::Now(Err(format!("TextEditor({id}) not found")));
    };
    if u64::from(view.read(cx).ext_doc().version) != version_id {
        return Routed::Now(Ok(Reply::Json(json!(false))));
    }

    let ranges: Vec<Range> = req
        .args
        .get(3)
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(from_irange).collect())
        .unwrap_or_default();

    let (expanded, cursor_offset) = expand_snippet(template);
    view.update(cx, |v, cx| {
        let targets: Vec<Range> = if ranges.is_empty() {
            v.state.selections().iter().map(|s| s.range()).collect()
        } else {
            ranges
        };
        let edits: Vec<Edit> = targets
            .iter()
            .map(|&range| Edit {
                range,
                text: expanded.clone(),
            })
            .collect();
        let first_start = targets.first().map(|r| v.state.buffer.clamp(r.start));
        v.apply_server_edits(&edits, false, cx);
        if let (Some(start), Some(byte_off)) = (first_start, cursor_offset) {
            let pos = advance_position(start, &expanded[..byte_off]);
            v.set_selections(vec![Selection::caret(pos)], cx);
        }
    });

    Routed::Now(Ok(Reply::Json(json!(true))))
}

fn handle_try_save_document(
    req: &Request,
    wb: &mut Workbench,
    cx: &mut Context<Workbench>,
) -> Routed {
    let Some(uri) = req.args.first() else {
        return Routed::Now(Ok(Reply::Json(json!(false))));
    };
    let Some(view) = view_for_uri(uri, cx) else {
        return Routed::Now(Ok(Reply::Json(json!(false))));
    };
    let path_and_bytes = view.read(cx).path.clone().map(|p| {
        let bytes = view.read(cx).state.buffer.to_bytes();
        (p, bytes)
    });
    let Some((path, bytes)) = path_and_bytes else {
        return Routed::Now(Ok(Reply::Json(json!(false))));
    };
    if save_atomic(&path, &bytes).is_err() {
        return Routed::Now(Ok(Reply::Json(json!(false))));
    }
    view.update(cx, |v, cx| {
        v.state.buffer.mark_saved();
        v.on_saved(path, cx);
    });
    wb.sync_dirty(cx);
    cx.notify();
    Routed::Now(Ok(Reply::Json(json!(true))))
}

fn handle_try_open_document(req: &Request, cx: &mut Context<Workbench>) -> Routed {
    let Some(uri_val) = req.args.first() else {
        return Routed::Now(Err("missing uri".into()));
    };
    if let Some(view) = view_for_uri(uri_val, cx) {
        return Routed::Now(Ok(Reply::Json(view.read(cx).ext_doc().uri.clone())));
    }
    let Some(path) = uri_path(uri_val) else {
        return Routed::Now(Err("unsupported uri scheme".into()));
    };
    let canonical = file_uri(&path);
    let Some(key) = uri_key(&canonical) else {
        return Routed::Now(Err("invalid uri".into()));
    };

    let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) else {
        return Routed::Now(Err("exthost unavailable".into()));
    };
    if let Some(existing) = eh.read(cx).documents().background_docs.get(&key) {
        return Routed::Now(Ok(Reply::Json(existing.uri.clone())));
    }

    let buf = match edoctsur_text::load(&path) {
        Ok(b) => b,
        Err(e) => return Routed::Now(Err(format!("cannot open {}: {e:?}", path.display()))),
    };
    let lang = language_id_for_path(&path, &buf.line(0), cx);
    let eol = buf.eol();
    let lines = lines_from_buffer(&buf);
    let text = buf.text_in(Range {
        start: Position { line: 0, column: 0 },
        end: Position {
            line: u32::MAX,
            column: u32::MAX,
        },
    });
    let added = model_added_data(&canonical, 1, lines, eol, &lang, false);

    eh.update(cx, |svc, cx| {
        let evicted = svc.documents_mut().insert_background(
            key.clone(),
            BackgroundDoc {
                uri: canonical.clone(),
                text,
                lang,
            },
        );
        svc.documents_mut().synced_docs.insert(key, canonical.clone());
        let mut delta = Map::new();
        if !evicted.is_empty() {
            delta.insert("removedDocuments".into(), Value::Array(evicted));
        }
        delta.insert("addedDocuments".into(), json!([added]));
        svc.call_detached(
            "ExtHostDocumentsAndEditors",
            "$acceptDocumentsAndEditorsDelta",
            vec![Value::Object(delta)],
            cx,
        );
    });

    Routed::Now(Ok(Reply::Json(canonical)))
}

fn handle_try_create_document(req: &Request, cx: &mut Context<Workbench>) -> Routed {
    let opts = req.args.first();
    let lang = opts
        .and_then(|o| o.get("language"))
        .and_then(Value::as_str)
        .unwrap_or("plaintext")
        .to_owned();
    let content = opts
        .and_then(|o| o.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let buf = Buffer::from_bytes(content.as_bytes()).unwrap_or_else(|_| Buffer::new());
    let eol = buf.eol();
    let lines = lines_from_buffer(&buf);
    let text = content.to_owned();

    let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) else {
        return Routed::Now(Err("exthost unavailable".into()));
    };
    let uri = eh.update(cx, |svc, cx| {
        let uri = svc.documents_mut().next_untitled_uri();
        let added = model_added_data(&uri, 1, lines, eol, &lang, true);
        let mut delta = Map::new();
        if let Some(key) = uri_key(&uri) {
            let evicted = svc.documents_mut().insert_background(
                key.clone(),
                BackgroundDoc {
                    uri: uri.clone(),
                    text,
                    lang,
                },
            );
            svc.documents_mut().synced_docs.insert(key, uri.clone());
            if !evicted.is_empty() {
                delta.insert("removedDocuments".into(), Value::Array(evicted));
            }
        }
        delta.insert("addedDocuments".into(), json!([added]));
        svc.call_detached(
            "ExtHostDocumentsAndEditors",
            "$acceptDocumentsAndEditorsDelta",
            vec![Value::Object(delta)],
            cx,
        );
        uri
    });

    Routed::Now(Ok(Reply::Json(uri)))
}

fn language_id_for_path(path: &Path, first_line: &str, cx: &App) -> String {
    cx.try_global::<SyntaxGlobal>()
        .map(|s| s.0.detect_language(path, first_line))
        .unwrap_or_else(|| "plaintext".to_owned())
}

/// Expands a VS Code snippet template into plain text and the byte offset of `$0` if present.
// shortcut: expands tabstops/placeholders to default text without an interactive tabstop session; upgrade when snippet tabstop navigation is added.
fn expand_snippet(template: &str) -> (String, Option<usize>) {
    let mut out = String::with_capacity(template.len());
    let mut cursor = None;
    expand_snippet_into(template.as_bytes(), 0, template.len(), false, &mut out, &mut cursor);
    (out, cursor)
}

fn expand_snippet_into(
    bytes: &[u8],
    mut i: usize,
    end: usize,
    stop_at_brace: bool,
    out: &mut String,
    cursor: &mut Option<usize>,
) -> usize {
    while i < end {
        let b = bytes[i];
        if stop_at_brace && b == b'}' {
            return i + 1;
        }
        if b == b'\\' && i + 1 < end && matches!(bytes[i + 1], b'$' | b'\\' | b'}') {
            out.push(bytes[i + 1] as char);
            i += 2;
            continue;
        }
        if b == b'$' && i + 1 < end {
            if bytes[i + 1].is_ascii_digit() {
                let start = i + 1;
                let mut j = start;
                while j < end && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if &bytes[start..j] == b"0" && cursor.is_none() {
                    *cursor = Some(out.len());
                }
                i = j;
                continue;
            }
            if bytes[i + 1] == b'{' {
                let mut j = i + 2;
                let num_start = j;
                while j < end && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j > num_start && j < end {
                    let is_zero = &bytes[num_start..j] == b"0";
                    match bytes[j] {
                        b'}' => {
                            if is_zero && cursor.is_none() {
                                *cursor = Some(out.len());
                            }
                            i = j + 1;
                            continue;
                        }
                        b':' => {
                            i = expand_snippet_into(bytes, j + 1, end, true, out, cursor);
                            continue;
                        }
                        b'|' => {
                            let choice_start = j + 1;
                            let mut k = choice_start;
                            let mut first_end = None;
                            while k < end && !(bytes[k] == b'|' && k + 1 < end && bytes[k + 1] == b'}') {
                                if bytes[k] == b',' && first_end.is_none() {
                                    first_end = Some(k);
                                }
                                k += 1;
                            }
                            if k + 1 < end && bytes[k] == b'|' && bytes[k + 1] == b'}' {
                                let slice_end = first_end.unwrap_or(k);
                                if let Ok(s) = std::str::from_utf8(&bytes[choice_start..slice_end]) {
                                    out.push_str(s);
                                }
                                i = k + 2;
                                continue;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        let ch = std::str::from_utf8(&bytes[i..end])
            .ok()
            .and_then(|s| s.chars().next())
            .unwrap_or('\u{FFFD}');
        out.push(ch);
        i += ch.len_utf8();
    }
    i
}

fn advance_position(pos: Position, text: &str) -> Position {
    let mut line = pos.line;
    let mut column = pos.column;
    for (idx, part) in text.split('\n').enumerate() {
        let clean = part.strip_suffix('\r').unwrap_or(part);
        let len = clean.encode_utf16().count() as u32;
        if idx == 0 {
            column += len;
        } else {
            line += 1;
            column = len;
        }
    }
    Position { line, column }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ThemeGlobal;
    use crate::editor_view::{EditorFont, Syntax, SyntaxGlobal};
    use crate::exthost::{ExtHostService, ExtensionsGlobal, OutputChannels, OutputChannelsGlobal};
    use crate::scale::UiScale;
    use edoctsur_editor::Command;
    use edoctsur_exthost::host::{FakeHost, FakeHostCmd, HostEvent, HostHandle, Reply, Request};
    use edoctsur_extensions::Extension;
    use edoctsur_theme::Theme;
    use gpui::{AppContext, TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::Arc;

    type FakeHosts = Rc<RefCell<Vec<FakeHost>>>;

    fn setup_running_host(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ExtHostService>,
        Entity<Workbench>,
        FakeHosts,
        &mut VisualTestContext,
    ) {
        let res = crate::resources::resources_dir();
        let theme = Theme::load(
            &res.join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap();
        let (mut exts, _) = edoctsur_extensions::scan(&[(res.join("extensions"), true)]);
        let syntax = Syntax::new(&edoctsur_extensions::contributions(&exts), &theme);
        exts.push(Extension {
            id: "acme.eager".to_owned(),
            dir: PathBuf::from("C:/fixture/ext/acme.eager"),
            builtin: false,
            manifest: json!({
                "name": "eager",
                "publisher": "acme",
                "version": "1.0.0",
                "main": "./out/ext.js",
                "activationEvents": ["*"],
            }),
        });

        let fakes: Rc<RefCell<Vec<FakeHost>>> = Rc::new(RefCell::new(Vec::new()));
        let fakes_c = fakes.clone();
        let svc = ExtHostService::with_starter(move |_| {
            let (h, rx, fake) = HostHandle::fake();
            fakes_c.borrow_mut().push(fake);
            Ok((h, rx))
        });

        let oc = cx.new(|_| OutputChannels::new());
        let eh = cx.new(|_| svc);
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(theme));
            cx.set_global(SyntaxGlobal(Arc::new(syntax)));
            cx.set_global(EditorFont::default());
            cx.set_global(UiScale(1.0));
            cx.set_global(ExtensionsGlobal(exts));
            cx.set_global(OutputChannelsGlobal(oc));
            cx.set_global(ExtHostGlobal(eh.clone()));
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        eh.update(vcx, |s, cx| s.fire("*", cx));
        vcx.run_until_parked();
        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        let _ = drain_calls(&mut fakes.borrow_mut()[0]);
        (eh, wb, fakes, vcx)
    }

    fn drain_calls(host: &mut FakeHost) -> Vec<(String, String, Vec<Value>)> {
        let mut out = Vec::new();
        while let Some(cmd) = host.try_recv() {
            if let FakeHostCmd::Call {
                actor,
                method,
                args,
                reply,
                ..
            } = cmd
            {
                reply.send(Ok(Reply::Empty));
                out.push((actor, method, args));
            }
        }
        out
    }

    fn send_req_and_reply(
        fakes: &Rc<RefCell<Vec<FakeHost>>>,
        vcx: &mut VisualTestContext,
        req_id: u32,
        actor: &'static str,
        method: &str,
        args: Vec<Value>,
    ) -> Result<Reply, String> {
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: req_id,
            actor,
            method: method.to_owned(),
            args,
            buffers: vec![],
        }));
        vcx.run_until_parked();
        let mut host = fakes.borrow_mut();
        while let Some(cmd) = host[0].try_recv() {
            match cmd {
                FakeHostCmd::Reply { req, res } if req == req_id => return res,
                FakeHostCmd::Call { reply, .. } => reply.send(Ok(Reply::Empty)),
                _ => {}
            }
        }
        panic!("no reply for req {req_id} ({actor}.{method})");
    }

    #[gpui::test]
    fn open_edit_close_deltas(cx: &mut TestAppContext) {
        let (_eh, wb, fakes, vcx) = setup_running_host(cx);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.rs");
        std::fs::write(&path, "fn main() {}\n").unwrap();

        wb.update_in(vcx, |wb, window, cx| {
            wb.open_path(path.clone(), false, window, cx);
        });
        vcx.run_until_parked();

        let calls = drain_calls(&mut fakes.borrow_mut()[0]);
        let delta = calls
            .iter()
            .find(|(a, m, _)| {
                a == "ExtHostDocumentsAndEditors" && m == "$acceptDocumentsAndEditorsDelta"
            })
            .expect("open delta");
        let d = &delta.2[0];
        let docs = d["addedDocuments"].as_array().expect("addedDocuments");
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0]["uri"], file_uri(&path));
        assert_eq!(docs[0]["versionId"], 1);
        assert_eq!(docs[0]["lines"], json!(["fn main() {}", ""]));
        assert_eq!(docs[0]["EOL"], "\n");
        assert_eq!(docs[0]["languageId"], "rust");
        assert_eq!(docs[0]["isDirty"], false);

        let editors = d["addedEditors"].as_array().expect("addedEditors");
        assert_eq!(editors.len(), 1);
        let ed_id = editors[0]["id"].as_str().unwrap().to_owned();
        assert_eq!(editors[0]["options"]["tabSize"], 4);
        assert_eq!(editors[0]["options"]["insertSpaces"], true);
        assert!(editors[0]["selections"].as_array().is_some_and(|a| !a.is_empty()));
        assert!(editors[0]["visibleRanges"].as_array().is_some_and(|a| !a.is_empty()));
        assert_eq!(d["newActiveEditor"], ed_id);

        // Type "ế" at (0, 0).
        let view = wb.read_with(vcx, |wb, _| wb.area.active_view().cloned().unwrap());
        view.update(vcx, |v, cx| {
            v.run(Command::Type("\u{1EBF}".into()), cx);
        });
        vcx.run_until_parked();

        let calls = drain_calls(&mut fakes.borrow_mut()[0]);
        let changed = calls
            .iter()
            .find(|(a, m, _)| a == "ExtHostDocuments" && m == "$acceptModelChanged")
            .expect("model changed");
        assert_eq!(changed.2[0], file_uri(&path));
        assert_eq!(changed.2[1]["versionId"], 2);
        assert_eq!(changed.2[2], true);
        let changes = changed.2[1]["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(
            changes[0]["range"],
            json!({
                "startLineNumber": 1,
                "startColumn": 1,
                "endLineNumber": 1,
                "endColumn": 1
            })
        );
        assert_eq!(changes[0]["rangeOffset"], 0);
        assert_eq!(changes[0]["rangeLength"], 0);
        assert_eq!(changes[0]["text"], "\u{1EBF}");

        // Save sends $acceptModelSaved.
        let saved = send_req_and_reply(
            &fakes,
            vcx,
            10,
            "MainThreadDocuments",
            "$trySaveDocument",
            vec![file_uri(&path)],
        );
        assert_eq!(saved, Ok(Reply::Json(json!(true))));
        // Re-check via direct save hook to verify $acceptModelSaved is emitted.
        view.update(vcx, |v, cx| v.on_saved(path.clone(), cx));
        vcx.run_until_parked();
        let calls = drain_calls(&mut fakes.borrow_mut()[0]);
        assert!(
            calls
                .iter()
                .any(|(a, m, args)| a == "ExtHostDocuments" && m == "$acceptModelSaved" && args[0] == file_uri(&path)),
            "expected $acceptModelSaved in {calls:?}"
        );

        // Close sends removedEditors and removedDocuments.
        wb.update_in(vcx, |wb, window, cx| {
            let tab_id = wb.area.model.active().unwrap();
            wb.close_tab(tab_id, window, cx);
        });
        vcx.run_until_parked();
        let calls = drain_calls(&mut fakes.borrow_mut()[0]);
        let close_delta = calls
            .iter()
            .find(|(a, m, _)| {
                a == "ExtHostDocumentsAndEditors" && m == "$acceptDocumentsAndEditorsDelta"
            })
            .expect("close delta");
        assert_eq!(close_delta.2[0]["removedEditors"], json!([ed_id]));
        assert_eq!(close_delta.2[0]["removedDocuments"], json!([file_uri(&path)]));
    }

    #[gpui::test]
    fn stale_apply_edits_rejected(cx: &mut TestAppContext) {
        let (_eh, wb, fakes, vcx) = setup_running_host(cx);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("edit.rs");
        std::fs::write(&path, "let a = 1;\nlet b = 2;\n").unwrap();

        wb.update_in(vcx, |wb, window, cx| {
            wb.open_path(path.clone(), false, window, cx);
        });
        vcx.run_until_parked();
        let _ = drain_calls(&mut fakes.borrow_mut()[0]);

        let view = wb.read_with(vcx, |wb, _| wb.area.active_view().cloned().unwrap());
        let ed_id = editor_id(&view);

        // Advance document to version 2 via a user edit.
        view.update(vcx, |v, cx| v.run(Command::Type("// ".into()), cx));
        vcx.run_until_parked();
        let _ = drain_calls(&mut fakes.borrow_mut()[0]);
        let text_v2 = view.read_with(vcx, |v, _| v.full_text());
        assert_eq!(view.read_with(vcx, |v, _| v.ext_doc().version), 2);

        let edits = json!([
            {
                "range": { "startLineNumber": 1, "startColumn": 1, "endLineNumber": 1, "endColumn": 4 },
                "text": "/* */"
            },
            {
                "range": { "startLineNumber": 2, "startColumn": 9, "endLineNumber": 2, "endColumn": 10 },
                "text": "99"
            }
        ]);
        let opts = json!({ "undoStopBefore": true, "undoStopAfter": true });

        // Stale version 1 must be rejected and leave buffer unchanged.
        let stale = send_req_and_reply(
            &fakes,
            vcx,
            20,
            "MainThreadTextEditors",
            "$tryApplyEdits",
            vec![json!(ed_id), json!(1), edits.clone(), opts.clone()],
        );
        assert_eq!(stale, Ok(Reply::Json(json!(false))));
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), text_v2);

        // Current version 2 succeeds, applies as one undo step, and notifies the host.
        let ok = send_req_and_reply(
            &fakes,
            vcx,
            21,
            "MainThreadTextEditors",
            "$tryApplyEdits",
            vec![json!(ed_id), json!(2), edits, opts],
        );
        assert_eq!(ok, Ok(Reply::Json(json!(true))));
        assert_eq!(
            view.read_with(vcx, |v, _| v.full_text()),
            "/* */let a = 1;\nlet b = 99;\n"
        );
        assert_eq!(view.read_with(vcx, |v, _| v.ext_doc().version), 3);

        // One undo step reverts both edits back to text_v2.
        view.update(vcx, |v, cx| v.run(Command::Undo, cx));
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), text_v2);
    }

    #[gpui::test]
    fn workspace_edit_on_closed_file(cx: &mut TestAppContext) {
        let (_eh, wb, fakes, vcx) = setup_running_host(cx);
        let dir = tempfile::tempdir().unwrap();
        let closed = dir.path().join("closed.rs");
        std::fs::write(&closed, "let x = 1;\n").unwrap();

        let dto = json!({
            "edits": [
                {
                    "resource": file_uri(&closed),
                    "textEdit": {
                        "range": { "startLineNumber": 1, "startColumn": 9, "endLineNumber": 1, "endColumn": 10 },
                        "text": "42"
                    }
                }
            ]
        });

        let res = send_req_and_reply(
            &fakes,
            vcx,
            30,
            "MainThreadBulkEdits",
            "$tryApplyWorkspaceEdit",
            vec![dto],
        );
        assert_eq!(res, Ok(Reply::Json(json!(true))));

        let view = wb.read_with(vcx, |wb, _| wb.area.active_view().cloned().unwrap());
        assert_eq!(view.read_with(vcx, |v, _| v.path.clone()), Some(closed));
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "let x = 42;\n");
        assert!(view.read_with(vcx, |v, _| v.state.buffer.is_dirty()));
    }

    #[gpui::test]
    fn selection_change_sends_properties(cx: &mut TestAppContext) {
        let (_eh, wb, fakes, vcx) = setup_running_host(cx);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sel.rs");
        std::fs::write(&path, "abcdef\n").unwrap();

        wb.update_in(vcx, |wb, window, cx| {
            wb.open_path(path.clone(), false, window, cx);
        });
        vcx.run_until_parked();
        let _ = drain_calls(&mut fakes.borrow_mut()[0]);

        let view = wb.read_with(vcx, |wb, _| wb.area.active_view().cloned().unwrap());
        let ed_id = editor_id(&view);

        // Move the cursor 3 times in the same frame; host must get at most one properties call.
        view.update(vcx, |v, cx| {
            v.run(Command::CursorRight { select: false }, cx);
            v.run(Command::CursorRight { select: false }, cx);
            v.run(Command::CursorRight { select: false }, cx);
        });
        vcx.run_until_parked();

        let calls = drain_calls(&mut fakes.borrow_mut()[0]);
        let prop_calls: Vec<_> = calls
            .iter()
            .filter(|(a, m, _)| a == "ExtHostEditors" && m == "$acceptEditorPropertiesChanged")
            .collect();
        assert_eq!(prop_calls.len(), 1, "expected 1 coalesced properties call, got {prop_calls:?}");
        assert_eq!(prop_calls[0].2[0], ed_id);
        let sels = prop_calls[0].2[1]["selections"]["selections"]
            .as_array()
            .expect("selections array");
        assert_eq!(sels.len(), 1);
        assert_eq!(sels[0]["positionLineNumber"], 1);
        assert_eq!(sels[0]["positionColumn"], 4);
    }

    #[gpui::test]
    fn mainthread_editor_and_document_ops(cx: &mut TestAppContext) {
        let (_eh, wb, fakes, vcx) = setup_running_host(cx);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ops.rs");
        std::fs::write(&path, "hello world\n").unwrap();

        // $tryOpenDocument loads a background model without opening a tab.
        let open_res = send_req_and_reply(
            &fakes,
            vcx,
            40,
            "MainThreadDocuments",
            "$tryOpenDocument",
            vec![file_uri(&path)],
        );
        assert_eq!(open_res, Ok(Reply::Json(file_uri(&path))));
        assert!(wb.read_with(vcx, |wb, _| wb.area.active_view().is_none()));

        // $tryShowTextDocument opens the tab and returns the editor id.
        let show_res = send_req_and_reply(
            &fakes,
            vcx,
            41,
            "MainThreadTextEditors",
            "$tryShowTextDocument",
            vec![file_uri(&path), json!({})],
        );
        let Ok(Reply::Json(Value::String(ed_id))) = show_res else {
            panic!("expected editor id string, got {show_res:?}");
        };
        let view = wb.read_with(vcx, |wb, _| wb.area.active_view().cloned().unwrap());
        assert_eq!(ed_id, editor_id(&view));

        // $trySetSelections and $trySetOptions.
        let _ = send_req_and_reply(
            &fakes,
            vcx,
            42,
            "MainThreadTextEditors",
            "$trySetSelections",
            vec![
                json!(ed_id),
                json!([{
                    "selectionStartLineNumber": 1,
                    "selectionStartColumn": 1,
                    "positionLineNumber": 1,
                    "positionColumn": 6
                }]),
            ],
        );
        assert_eq!(
            view.read_with(vcx, |v, _| v.state.primary()),
            Selection {
                anchor: Position { line: 0, column: 0 },
                head: Position { line: 0, column: 5 },
            }
        );

        let _ = send_req_and_reply(
            &fakes,
            vcx,
            43,
            "MainThreadTextEditors",
            "$trySetOptions",
            vec![json!(ed_id), json!({ "tabSize": 2, "insertSpaces": false })],
        );
        assert_eq!(view.read_with(vcx, |v, _| (v.state.options.tab_size, v.state.options.insert_spaces)), (2, false));

        // $tryInsertSnippet replaces selection and expands placeholder.
        let ver = view.read_with(vcx, |v, _| v.ext_doc().version);
        let snip_res = send_req_and_reply(
            &fakes,
            vcx,
            44,
            "MainThreadTextEditors",
            "$tryInsertSnippet",
            vec![
                json!(ed_id),
                json!(ver),
                json!("${1:hi}$0!"),
                json!([{ "startLineNumber": 1, "startColumn": 1, "endLineNumber": 1, "endColumn": 6 }]),
                json!({ "undoStopBefore": true, "undoStopAfter": true }),
            ],
        );
        assert_eq!(snip_res, Ok(Reply::Json(json!(true))));
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "hi! world\n");
        assert_eq!(view.read_with(vcx, |v, _| v.state.primary().head), Position { line: 0, column: 2 });

        // $tryCreateDocument creates an untitled background document.
        let create_res = send_req_and_reply(
            &fakes,
            vcx,
            45,
            "MainThreadDocuments",
            "$tryCreateDocument",
            vec![json!({ "language": "rust", "content": "fn f() {}\n" })],
        );
        let Ok(Reply::Json(uri)) = create_res else {
            panic!("expected untitled uri, got {create_res:?}");
        };
        assert_eq!(uri["scheme"], "untitled");
    }
}
