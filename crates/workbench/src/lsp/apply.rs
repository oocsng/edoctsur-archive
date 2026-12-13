use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use edoctsur_lsp::edits::to_buffer_edits;
use edoctsur_lsp::uri::{normalize, path_to_uri, uri_to_path};
use edoctsur_text::{Buffer, Edit, Position, Range};
use gpui::{App, Entity, Task, WindowHandle};
use lsp_types::request::{Formatting, RangeFormatting};
use lsp_types::{
    DocumentChangeOperation, DocumentChanges, DocumentFormattingParams, DocumentRangeFormattingParams,
    FormattingOptions, OneOf, ServerCapabilities, TextDocumentEdit, TextDocumentIdentifier, TextEdit, Uri,
    WorkspaceEdit,
};

use crate::app::Workbench;
use crate::editor_area::TabContent;
use crate::editor_view::EditorView;
use crate::exthost::languages::ProviderKind;
use crate::lsp::{LanguageServersGlobal, race};

fn extract_text_edits(tde: TextDocumentEdit) -> Vec<TextEdit> {
    tde.edits
        .into_iter()
        .map(|item| match item {
            OneOf::Left(te) => te,
            OneOf::Right(annotated) => annotated.text_edit,
        })
        .collect()
}

struct FileSteps {
    path: PathBuf,
    uri: Uri,
    steps: Vec<(Option<i32>, Vec<TextEdit>)>,
}

fn collect_file_steps(edit: WorkspaceEdit) -> Result<Vec<FileSteps>, String> {
    let mut order: Vec<String> = Vec::new();
    let mut by_uri: HashMap<String, FileSteps> = HashMap::new();

    let mut push_doc = |raw_uri: Uri, version: Option<i32>, edits: Vec<TextEdit>| -> Result<(), String> {
        if edits.is_empty() {
            return Ok(());
        }
        let path = uri_to_path(&raw_uri)
            .ok_or_else(|| format!("unsupported file URI: {}", raw_uri.as_str()))?;
        let norm = normalize(&raw_uri);
        let key = norm.as_str().to_string();
        if !by_uri.contains_key(&key) {
            order.push(key.clone());
            by_uri.insert(
                key.clone(),
                FileSteps {
                    path,
                    uri: norm,
                    steps: Vec::new(),
                },
            );
        }
        by_uri.get_mut(&key).unwrap().steps.push((version, edits));
        Ok(())
    };

    if let Some(doc_changes) = edit.document_changes {
        match doc_changes {
            DocumentChanges::Edits(doc_edits) => {
                for tde in doc_edits {
                    let uri = tde.text_document.uri.clone();
                    let version = tde.text_document.version;
                    push_doc(uri, version, extract_text_edits(tde))?;
                }
            }
            DocumentChanges::Operations(ops) => {
                // shortcut: resource operations (create/rename/delete) are not supported yet; implement when file-system refactorings are added.
                if ops
                    .iter()
                    .any(|op| matches!(op, DocumentChangeOperation::Op(_)))
                {
                    return Err(
                        "workspace edit contains an unsupported resource operation (create/rename/delete)"
                            .to_string(),
                    );
                }
                for op in ops {
                    if let DocumentChangeOperation::Edit(tde) = op {
                        let uri = tde.text_document.uri.clone();
                        let version = tde.text_document.version;
                        push_doc(uri, version, extract_text_edits(tde))?;
                    }
                }
            }
        }
    } else if let Some(changes) = edit.changes {
        for (uri, edits) in changes {
            push_doc(uri, None, edits)?;
        }
    }

    Ok(order
        .into_iter()
        .filter_map(|u| by_uri.remove(&u))
        .collect())
}

fn find_open_views(cx: &App) -> (Option<WindowHandle<Workbench>>, HashMap<String, Entity<EditorView>>) {
    let mut workbench = None;
    let mut open = HashMap::new();

    for handle in cx.windows() {
        if let Some(wb_handle) = handle.downcast::<Workbench>() {
            if workbench.is_none() {
                workbench = Some(wb_handle);
            }
            if let Ok(wb) = wb_handle.read(cx) {
                for content in wb.area.content.values() {
                    if let TabContent::Text(view) = content
                        && let Some(path) = view.read(cx).path.as_deref()
                    {
                        open.entry(normalize(&path_to_uri(path)).as_str().to_string())
                            .or_insert_with(|| view.clone());
                    }
                }
            }
        } else if let Some(view_handle) = handle.downcast::<EditorView>()
            && let Ok(view) = view_handle.entity(cx)
            && let Some(path) = view.read(cx).path.as_deref()
        {
            open.entry(normalize(&path_to_uri(path)).as_str().to_string())
                .or_insert(view);
        }
    }

    (workbench, open)
}

fn validate_steps(buffer: &Buffer, steps: &[(Option<i32>, Vec<TextEdit>)]) -> Result<Vec<Vec<Edit>>, String> {
    if steps.len() == 1 {
        let edits = to_buffer_edits(buffer, &steps[0].1).map_err(|e| e.to_string())?;
        return Ok(vec![edits]);
    }
    let mut scratch =
        Buffer::from_bytes(&buffer.to_bytes()).map_err(|_| "failed to clone buffer".to_string())?;
    let mut out = Vec::with_capacity(steps.len());
    for (_, raw) in steps {
        let edits = to_buffer_edits(&scratch, raw).map_err(|e| e.to_string())?;
        scratch.apply(&edits, false);
        out.push(edits);
    }
    Ok(out)
}

/// Applies a `WorkspaceEdit` atomically: rejects resource ops or overlapping edits before changing any file.
/// Unopened files open as non-preview tabs and stay dirty. Each document's edits are one undo step.
pub fn apply_workspace_edit(edit: WorkspaceEdit, cx: &mut App) -> Result<(), String> {
    let file_steps = collect_file_steps(edit)?;
    if file_steps.is_empty() {
        return Ok(());
    }

    // Check optional document versions against tracked LSP documents before modifying anything.
    if let Some(lsp) = cx.try_global::<LanguageServersGlobal>() {
        let servers = lsp.0.read(cx);
        for file in &file_steps {
            for (expected, _) in &file.steps {
                if let Some(expected_ver) = expected
                    && let Some(actual_ver) = servers.version_for_uri(&file.uri)
                    && actual_ver != *expected_ver
                {
                    return Err(format!(
                        "stale document version for {} (expected {}, actual {})",
                        file.path.display(),
                        expected_ver,
                        actual_ver
                    ));
                }
            }
        }
    }

    let (workbench, mut open_views) = find_open_views(cx);

    // Phase 1: validate every file's edits before opening any tab or mutating any buffer.
    let mut validated: Vec<(PathBuf, Uri, Vec<Vec<Edit>>)> = Vec::with_capacity(file_steps.len());
    for file in file_steps {
        let batches = if let Some(view) = open_views.get(file.uri.as_str()) {
            validate_steps(&view.read(cx).state.buffer, &file.steps)?
        } else {
            if workbench.is_none() {
                return Err(format!(
                    "cannot open {} without a workbench window",
                    file.path.display()
                ));
            }
            let buf = edoctsur_text::load(&file.path)
                .map_err(|e| format!("unable to load {}: {e:?}", file.path.display()))?;
            validate_steps(&buf, &file.steps)?
        };
        validated.push((file.path, file.uri, batches));
    }

    // Phase 2: open any unopened files as non-preview tabs, apply edits as one undo step per document.
    for (path, uri, batches) in validated {
        let view = if let Some(existing) = open_views.get(uri.as_str()).cloned() {
            existing
        } else {
            let wb_handle = workbench
                .ok_or_else(|| format!("cannot open {} without a workbench window", path.display()))?;
            let opened = wb_handle
                .update(cx, |wb, window, cx| {
                    wb.open_path(path.clone(), false, window, cx);
                    wb.area
                        .content
                        .values()
                        .find_map(|c| match c {
                            TabContent::Text(v)
                                if v.read(cx)
                                    .path
                                    .as_deref()
                                    .is_some_and(|p| normalize(&path_to_uri(p)) == uri) =>
                            {
                                Some(v.clone())
                            }
                            _ => None,
                        })
                })
                .map_err(|e| format!("failed to open {}: {e}", path.display()))?
                .ok_or_else(|| format!("failed to open {} as a text tab", path.display()))?;
            open_views.insert(uri.as_str().to_string(), opened.clone());
            opened
        };

        view.update(cx, |v, cx| {
            for (i, edits) in batches.iter().enumerate() {
                v.apply_server_edits(edits, i > 0, cx);
            }
        });
    }

    for handle in cx.windows() {
        if let Some(wb_handle) = handle.downcast::<Workbench>() {
            let _ = wb_handle.update(cx, |wb, _, cx| {
                wb.sync_dirty(cx);
                cx.notify();
            });
        }
    }

    Ok(())
}

fn supports_formatting(caps: &ServerCapabilities) -> bool {
    matches!(
        caps.document_formatting_provider,
        Some(OneOf::Left(true) | OneOf::Right(_))
    )
}

fn supports_range_formatting(caps: &ServerCapabilities) -> bool {
    matches!(
        caps.document_range_formatting_provider,
        Some(OneOf::Left(true) | OneOf::Right(_))
    )
}

fn default_formatter_setting(lang_id: &str, cx: &App) -> Option<String> {
    let map = &cx.try_global::<crate::app::UserSettingsJson>()?.0;
    let override_key = format!("[{lang_id}]");
    map.get(&override_key)
        .and_then(|v| v.get("editor.defaultFormatter"))
        .and_then(serde_json::Value::as_str)
        .or_else(|| map.get("editor.defaultFormatter").and_then(serde_json::Value::as_str))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn builtin_formatter_id(server_id: &str) -> String {
    edoctsur_extensions::BUILTIN_COVERED
        .iter()
        .find(|(_, srv)| srv.eq_ignore_ascii_case(server_id))
        .map(|(ext_id, _)| (*ext_id).to_owned())
        .unwrap_or_else(|| server_id.to_owned())
}

fn is_builtin_formatter(id: &str, server_id: &str) -> bool {
    server_id.eq_ignore_ascii_case(id) || builtin_formatter_id(server_id).eq_ignore_ascii_case(id)
}

fn maybe_quotes(s: &str) -> String {
    if s.chars().any(char::is_whitespace) {
        format!("'{s}'")
    } else {
        s.to_owned()
    }
}

fn format_with_extension(
    view: Entity<EditorView>,
    handle: u32,
    ranges: Vec<Option<Range>>,
    fmt_opts: FormattingOptions,
    timeout: Option<Duration>,
    cx: &mut App,
) -> Task<()> {
    let (ext_doc, req_buf_version) = {
        let v = view.read(cx);
        (v.ext_doc().clone(), v.state.buffer.version())
    };
    let pending: Vec<_> = ranges
        .into_iter()
        .map(|range| crate::exthost::languages::format_with_handle(handle, &ext_doc, range, &fmt_opts, cx))
        .collect();
    let weak_view = view.downgrade();
    cx.spawn(async move |cx| {
        // shortcut: edits of different ranges that overlap are rejected as a whole; VS Code would join those ranges and ask again.
        let replies = async {
            let mut edits = Vec::new();
            for reply in pending {
                edits.extend(reply.await.unwrap_or_default());
            }
            edits
        };
        let text_edits = match timeout {
            Some(dur) => {
                let timer = cx.background_executor().timer(dur);
                match race(replies, timer).await {
                    Ok(res) => res,
                    Err(()) => return,
                }
            }
            None => replies.await,
        };
        if text_edits.is_empty() {
            return;
        }
        cx.update(|cx| {
            let Some(view) = weak_view.upgrade() else {
                return;
            };
            if view.read(cx).state.buffer.version() != req_buf_version {
                return;
            }
            let Ok(buf_edits) = to_buffer_edits(&view.read(cx).state.buffer, &text_edits) else {
                return;
            };
            view.update(cx, |v, cx| v.apply_server_edits(&buf_edits, false, cx));
        });
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatKind {
    File,
    Selection,
}

pub(crate) const CONFIGURE_DEFAULT_FORMATTER_CMD: &str = "formatter.configureDefault";

fn full_document_range(buffer: &edoctsur_text::Buffer) -> Range {
    let last = buffer.line_count().saturating_sub(1);
    Range {
        start: Position { line: 0, column: 0 },
        end: Position { line: last, column: buffer.line_len(last) },
    }
}

/// The selections as ranges to format: an empty one stands for its line, and touching ones are joined.
fn selection_ranges(view: &EditorView) -> Vec<Range> {
    let buffer = &view.state.buffer;
    let mut ranges: Vec<Range> = view
        .state
        .selections()
        .iter()
        .map(|s| {
            if !s.is_empty() {
                return s.range();
            }
            let line = s.head.line;
            Range { start: Position { line, column: 0 }, end: Position { line, column: buffer.line_len(line) } }
        })
        .collect();
    ranges.sort_by_key(|r| r.start);
    ranges.dedup_by(|next, prev| {
        let touching = next.start <= prev.end;
        if touching {
            prev.end = prev.end.max(next.end);
        }
        touching
    });
    ranges
}

/// The name of the installed extension, or of the running built-in server standing for one, that `id` names.
fn installed_formatter_name(id: &str, server_id: Option<&str>, cx: &App) -> Option<String> {
    cx.try_global::<crate::exthost::ExtensionsGlobal>()
        .and_then(|g| g.0.iter().find(|e| e.id.eq_ignore_ascii_case(id)))
        .and_then(|e| e.manifest["displayName"].as_str().or_else(|| e.manifest["name"].as_str()))
        .or_else(|| server_id.filter(|s| is_builtin_formatter(id, s)))
        .map(str::to_owned)
}

/// Code-OSS `formatActionsNone.ts`.
fn offer_to_install_formatter(lang_id: String, cx: &mut App) -> Task<()> {
    let Some(wb_handle) = find_open_views(cx).0 else {
        return Task::ready(());
    };
    cx.spawn(async move |cx| {
        let Ok(answer) = wb_handle.update(cx, |wb, window, cx| {
            crate::dialog::show_dialog(
                wb,
                crate::notifications::Severity::Info,
                format!("There is no formatter for '{lang_id}' files installed."),
                None,
                vec!["&&Install Formatter...".to_owned(), "Cancel".to_owned()],
                window,
                cx,
            )
        }) else {
            return;
        };
        if answer.await != Some(0) {
            return;
        }
        let _ = wb_handle.update(cx, |wb, window, cx| {
            wb.show_extensions_view(window, cx);
            wb.set_extensions_query(&format!("category:formatters {lang_id}"), cx);
        });
    })
}

struct FormatterConflict {
    message: String,
    placeholder: String,
    items: Vec<crate::quick_input::QuickItem>,
}

fn build_formatter_conflict(
    kind: FormatKind,
    (lang_id, lang_name): (&str, &str),
    configured: Option<&str>,
    (server_name, lsp_server_id): (Option<&str>, Option<&str>),
    ext_cands: &[crate::exthost::languages::ProviderEntry],
    then_format: Option<FormatKind>,
    cx: &App,
) -> FormatterConflict {
    let display_lang = if lang_name.is_empty() { lang_id } else { lang_name };
    let quoted = maybe_quotes(display_lang);
    let message = match configured {
        Some(id) => match installed_formatter_name(id, server_name, cx) {
            Some(name) if kind == FormatKind::File => format!(
                "Extension '{name}' is configured as formatter but it cannot format '{display_lang}'-files"
            ),
            Some(name) => format!(
                "Extension '{name}' is configured as formatter but it can only format '{display_lang}'-files as a whole, not selections or parts of it."
            ),
            None => format!(
                "Extension '{id}' is configured as formatter but not available. Select a different default formatter to continue."
            ),
        },
        None => format!(
            "There are multiple formatters for '{quoted}' files. One of them should be configured as default formatter."
        ),
    };
    let placeholder = format!("Select a default formatter for '{quoted}' files");
    let mut items: Vec<crate::quick_input::QuickItem> = Vec::new();
    if let Some(srv) = lsp_server_id {
        let fid = builtin_formatter_id(srv);
        items.push(crate::quick_input::QuickItem {
            label: srv.to_string(),
            label_hits: Vec::new(),
            description: Some(fid.clone()),
            description_hits: Vec::new(),
            keybinding: None,
            icon: None,
            action: crate::quick_input::QuickAction::SetDefaultFormatter {
                lang_id: lang_id.to_owned(),
                formatter_id: fid,
                then_format,
            },
            separator: None,
        });
    }
    for p in ext_cands {
        let fid = p.extension_id.clone().unwrap_or_else(|| format!("ext:{}", p.handle));
        let label = p.extra.display_name.clone().unwrap_or_else(|| fid.clone());
        items.push(crate::quick_input::QuickItem {
            label,
            label_hits: Vec::new(),
            description: Some(fid.clone()),
            description_hits: Vec::new(),
            keybinding: None,
            icon: None,
            action: crate::quick_input::QuickAction::SetDefaultFormatter {
                lang_id: lang_id.to_owned(),
                formatter_id: fid,
                then_format,
            },
            separator: None,
        });
    }
    FormatterConflict { message, placeholder, items }
}

fn active_file_formatter_conflict(view: &Entity<EditorView>, cx: &App) -> Option<FormatterConflict> {
    let v = view.read(cx);
    let (doc, ext_doc, lang_id, lang_name) = (v.lsp_doc(), v.ext_doc().clone(), v.language_id(), v.language_name());
    let lsp_info = (|| {
        let doc = doc?;
        let lsp = cx.try_global::<LanguageServersGlobal>()?.0.read(cx);
        let ((_, caps, _), server_id) = (lsp.server_for(doc)?, lsp.server_id_for(doc)?);
        Some((server_id, caps))
    })();
    let server_name = lsp_info.as_ref().map(|(s, _)| *s);
    let lsp_cand = lsp_info
        .as_ref()
        .filter(|(_, caps)| supports_formatting(caps) || supports_range_formatting(caps))
        .map(|(s, _)| *s);
    let ext_cands = crate::exthost::languages::format_providers(&ext_doc, cx);
    let total = usize::from(lsp_cand.is_some()) + ext_cands.len();
    if total == 0 {
        return None;
    }
    let configured = default_formatter_setting(lang_id, cx);
    let has_conflict = match configured.as_deref() {
        Some(wanted) => {
            !ext_cands
                .iter()
                .any(|p| p.extension_id.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(wanted)))
                && !lsp_cand.is_some_and(|srv| is_builtin_formatter(wanted, srv))
        }
        None => total > 1,
    };
    has_conflict.then(|| {
        build_formatter_conflict(
            FormatKind::File,
            (lang_id, lang_name),
            configured.as_deref(),
            (server_name, lsp_cand),
            &ext_cands,
            None,
            cx,
        )
    })
}

/// Code-OSS `formatActionsMultiple.ts` `DefaultFormatter._updateStatus`: "Formatting" language status item.
pub(crate) fn formatter_language_status(
    view: &Entity<EditorView>,
    cx: &App,
) -> Option<crate::exthost::status::LanguageStatusItem> {
    let conflict = active_file_formatter_conflict(view, cx)?;
    Some(crate::exthost::status::LanguageStatusItem {
        handle: u32::MAX,
        id: "formatter.conflict".to_owned(),
        name: "Formatter Conflicts".to_owned(),
        source: String::new(),
        selector: serde_json::Value::Null,
        label: "Formatting".to_owned(),
        short_label: "Formatting".to_owned(),
        detail: conflict.message,
        severity: crate::notifications::Severity::Error,
        busy: false,
        command: Some((
            "Configure...".to_owned(),
            CONFIGURE_DEFAULT_FORMATTER_CMD.to_owned(),
            Vec::new(),
        )),
        command_tooltip: None,
    })
}

pub(crate) fn configure_default_formatter_for_active(
    wb: &mut crate::app::Workbench,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<crate::app::Workbench>,
) {
    let Some(view) = wb.area.active_view() else {
        return;
    };
    if let Some(conflict) = active_file_formatter_conflict(view, cx) {
        wb.open_quick_pick_owned(conflict.placeholder, conflict.items, window, cx);
    }
}

/// Formats `view` through its configured language server or extension formatter using `FormattingOptions` from `EditOptions`.
pub fn format_document(view: Entity<EditorView>, cx: &mut App) -> Task<()> {
    format(view, FormatKind::File, None, cx)
}

/// Format on save: `timeout` also makes it silent about a missing formatter.
pub(crate) fn format_document_with_timeout(
    view: Entity<EditorView>,
    timeout: Option<Duration>,
    cx: &mut App,
) -> Task<()> {
    format(view, FormatKind::File, timeout, cx)
}

/// Formats every selection (an empty one: its line) with a formatter that can format ranges.
pub fn format_selection(view: Entity<EditorView>, cx: &mut App) -> Task<()> {
    format(view, FormatKind::Selection, None, cx)
}

fn format(view: Entity<EditorView>, kind: FormatKind, timeout: Option<Duration>, cx: &mut App) -> Task<()> {
    let selected = match kind {
        FormatKind::File => Vec::new(),
        FormatKind::Selection => selection_ranges(view.read(cx)),
    };
    let (doc, path, ext_doc, lang_id, lang_name, options, req_buf_version) = {
        let v = view.read(cx);
        (
            v.lsp_doc(),
            v.path.clone(),
            v.ext_doc().clone(),
            v.language_id().to_owned(),
            v.language_name().to_owned(),
            v.state.options.clone(),
            v.state.buffer.version(),
        )
    };
    let fmt_opts = FormattingOptions {
        tab_size: options.tab_size,
        insert_spaces: options.insert_spaces,
        ..Default::default()
    };

    let lsp_server = (|| {
        let (doc, path) = (doc?, path.as_deref()?);
        let lsp_entity = cx.try_global::<LanguageServersGlobal>()?.0.clone();
        let (server, server_id) = lsp_entity.update(cx, |s, _| {
            s.flush(doc);
            (s.server_for(doc), s.server_id_for(doc))
        });
        let (Some((client, caps, req_lsp_version)), Some(server_id)) = (server, server_id) else {
            return None;
        };
        Some((lsp_entity, doc, path.to_path_buf(), client, req_lsp_version, server_id, caps))
    })();
    let server_name = lsp_server.as_ref().map(|s| s.5);
    let lsp_cand = lsp_server.and_then(|(lsp_entity, doc, path, client, version, server_id, caps)| {
        let use_range = match kind {
            FormatKind::File if supports_formatting(&caps) => false,
            FormatKind::File | FormatKind::Selection if supports_range_formatting(&caps) => true,
            _ => return None,
        };
        Some((lsp_entity, doc, path, client, version, server_id, use_range))
    });

    let ext_cands = match kind {
        FormatKind::File => crate::exthost::languages::format_providers(&ext_doc, cx),
        FormatKind::Selection => crate::exthost::languages::range_format_providers(&ext_doc, cx),
    };
    let configured = default_formatter_setting(&lang_id, cx);

    enum Chosen {
        Lsp,
        Ext(u32, ProviderKind),
        Multiple,
        None,
    }

    let total = usize::from(lsp_cand.is_some()) + ext_cands.len();
    let chosen = if total == 0 {
        Chosen::None
    } else if let Some(ref wanted) = configured {
        if let Some(p) = ext_cands
            .iter()
            .find(|p| p.extension_id.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(wanted)))
        {
            Chosen::Ext(p.handle, p.kind)
        } else if lsp_cand
            .as_ref()
            .is_some_and(|(_, _, _, _, _, srv, _)| is_builtin_formatter(wanted, srv))
        {
            Chosen::Lsp
        } else {
            Chosen::Multiple
        }
    } else if total > 1 {
        Chosen::Multiple
    } else if lsp_cand.is_some() {
        Chosen::Lsp
    } else {
        Chosen::Ext(ext_cands[0].handle, ext_cands[0].kind)
    };

    match chosen {
        Chosen::None if kind == FormatKind::File && timeout.is_none() => {
            return offer_to_install_formatter(lang_id, cx);
        }
        Chosen::None => return Task::ready(()),
        Chosen::Ext(handle, provider) => {
            let ranges = match kind {
                FormatKind::Selection => selected.into_iter().map(Some).collect(),
                // a range formatter formats the document by being given all of it
                FormatKind::File => vec![(provider == ProviderKind::RangeFormatting)
                    .then(|| full_document_range(&view.read(cx).state.buffer))],
            };
            return format_with_extension(view, handle, ranges, fmt_opts, timeout, cx);
        }
        Chosen::Multiple => {
            let explicit = timeout.is_none();
            let conflict = build_formatter_conflict(
                kind,
                (&lang_id, &lang_name),
                configured.as_deref(),
                (server_name, lsp_cand.as_ref().map(|(_, _, _, _, _, srv, _)| *srv)),
                &ext_cands,
                explicit.then_some(kind),
                cx,
            );
            if let Some(wb_handle) = find_open_views(cx).0 {
                if explicit {
                    return cx.spawn(async move |cx| {
                        let Ok(answer) = wb_handle.update(cx, |wb, window, cx| {
                            crate::dialog::show_dialog(
                                wb,
                                crate::notifications::Severity::Info,
                                "Configure Default Formatter".to_owned(),
                                Some(conflict.message),
                                vec!["&&Configure...".to_owned(), "Cancel".to_owned()],
                                window,
                                cx,
                            )
                        }) else {
                            return;
                        };
                        if answer.await == Some(0) {
                            let _ = wb_handle.update(cx, |wb, window, cx| {
                                wb.open_quick_pick_owned(conflict.placeholder, conflict.items, window, cx);
                            });
                        }
                    });
                }
                return cx.spawn(async move |cx| {
                    cx.update(|cx| {
                        let _ = wb_handle.update(cx, |wb, window, cx| {
                            let placeholder = conflict.placeholder;
                            let items = conflict.items;
                            wb.notify(
                                crate::notifications::Severity::Info,
                                conflict.message,
                                vec![crate::notifications::NotificationAction {
                                    id: "format.configure",
                                    label: "Configure...".to_owned(),
                                    run: std::rc::Rc::new(move |wb, window, cx| {
                                        wb.open_quick_pick_owned(placeholder.clone(), items.clone(), window, cx);
                                    }),
                                }],
                                window,
                                cx,
                            );
                        });
                    });
                });
            }
            return Task::ready(());
        }
        Chosen::Lsp => {}
    }

    let Some((lsp_entity, doc, path, client, req_lsp_version, server_id, use_range)) = lsp_cand else {
        return Task::ready(());
    };

    let text_document = TextDocumentIdentifier { uri: path_to_uri(&path) };
    let pending: Vec<_> = if !use_range {
        vec![client.request::<Formatting>(DocumentFormattingParams {
            text_document,
            options: fmt_opts,
            work_done_progress_params: Default::default(),
        })]
    } else {
        let ranges = match kind {
            FormatKind::Selection => selected,
            FormatKind::File => vec![full_document_range(&view.read(cx).state.buffer)],
        };
        ranges
            .into_iter()
            .map(|r| {
                client.request::<RangeFormatting>(DocumentRangeFormattingParams {
                    text_document: text_document.clone(),
                    range: lsp_types::Range {
                        start: lsp_types::Position::new(r.start.line, r.start.column),
                        end: lsp_types::Position::new(r.end.line, r.end.column),
                    },
                    options: fmt_opts.clone(),
                    work_done_progress_params: Default::default(),
                })
            })
            .collect()
    };
    let weak_view = view.downgrade();

    cx.spawn(async move |cx| {
        // shortcut: same limit as `format_with_extension`: overlapping edits of different ranges are rejected as a whole.
        let replies = async {
            let mut edits = Vec::new();
            for reply in pending {
                edits.extend(reply.await?.unwrap_or_default());
            }
            Ok::<_, edoctsur_lsp::client::RpcError>(edits)
        };
        let reply = match timeout {
            Some(dur) => {
                let timer = cx.background_executor().timer(dur);
                match race(replies, timer).await {
                    Ok(res) => res,
                    Err(()) => {
                        lsp_entity.update(cx, |s, cx| {
                            s.log_output(
                                server_id,
                                format!("formatting timed out after {}ms", dur.as_millis()),
                                cx,
                            );
                        });
                        return;
                    }
                }
            }
            None => replies.await,
        };

        let text_edits = match reply {
            Ok(edits) if !edits.is_empty() => edits,
            Ok(_) => return,
            Err(err) => {
                lsp_entity.update(cx, |s, cx| {
                    s.log_output(server_id, format!("formatting failed: {err}"), cx);
                });
                return;
            }
        };

        cx.update(|cx| {
            let Some(view) = weak_view.upgrade() else {
                return;
            };
            let current_lsp_version = lsp_entity.update(cx, |s, _| {
                s.flush(doc);
                s.server_for(doc).map(|(_, _, v)| v)
            });
            if current_lsp_version != Some(req_lsp_version) {
                return;
            }
            if view.read(cx).state.buffer.version() != req_buf_version {
                return;
            }
            let buf_edits = match to_buffer_edits(&view.read(cx).state.buffer, &text_edits) {
                Ok(edits) => edits,
                Err(err) => {
                    lsp_entity.update(cx, |s, cx| {
                        s.log_output(server_id, format!("formatting edits rejected: {err}"), cx);
                    });
                    return;
                }
            };
            view.update(cx, |v, cx| v.apply_server_edits(&buf_edits, false, cx));
        });
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::time::Duration;

    use edoctsur_editor::{Command, EditorState};
    use edoctsur_lsp::uri::path_to_uri;
    use gpui::{AppContext, TestAppContext};
    use lsp_types::{
        CreateFile, DocumentChangeOperation, DocumentChanges, OneOf,
        OptionalVersionedTextDocumentIdentifier, Position as LspPos, Range as LspRange, ResourceOp,
        TextDocumentEdit, TextEdit, WorkspaceEdit,
    };
    use serde_json::json;

    use super::*;
    use crate::app::Workbench;
    use crate::editor_view::EditorView;
    use crate::lsp::test_support::{count_method, read_log, wait_until_vcx, with_syntax, write_script};
    use crate::lsp::{LanguageServers, LanguageServersGlobal};
    use crate::settings::FormatSettings;

    fn lsp_edit(sl: u32, sc: u32, el: u32, ec: u32, text: &str) -> TextEdit {
        TextEdit {
            range: LspRange {
                start: LspPos { line: sl, character: sc },
                end: LspPos { line: el, character: ec },
            },
            new_text: text.to_string(),
        }
    }

    #[gpui::test]
    fn format_applies_as_one_undo_step(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "fn main(){\nlet x=1;\n}\n").unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "fmt.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"documentFormattingProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/formatting"},
                {"reply": [
                    {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 10}}, "newText": "fn main() {"},
                    {"range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 8}}, "newText": "  let x = 1;"}
                ]},
                {"expect": "textDocument/didChange"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| cx.set_global(LanguageServersGlobal(servers.clone())));

        let buffer = edoctsur_text::load(&file).unwrap();
        let mut state = EditorState::new(buffer);
        state.options.tab_size = 2;
        state.options.insert_spaces = true;
        let (view, vcx) = cx.add_window_view(|_, cx| EditorView::new(state, Some(file.clone()), cx));

        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        let task = vcx.update(|_, cx| format_document(view.clone(), cx));
        wait_until_vcx(vcx, |vcx| {
            view.read_with(vcx, |v, _| v.full_text() == "fn main() {\n  let x = 1;\n}\n")
        });
        drop(task);

        let msgs = read_log(&log);
        let fmt_req = msgs
            .iter()
            .find(|m| m["method"] == "textDocument/formatting")
            .expect("formatting request sent");
        assert_eq!(fmt_req["params"]["options"]["tabSize"], 2);
        assert_eq!(fmt_req["params"]["options"]["insertSpaces"], true);

        view.update(vcx, |v, cx| v.run(Command::Undo, cx));
        assert_eq!(
            view.read_with(vcx, |v, _| v.full_text()),
            "fn main(){\nlet x=1;\n}\n",
            "one undo must revert all formatting edits"
        );

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn format_result_for_an_older_version_is_dropped(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "fn main(){}\n").unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "stale.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"documentFormattingProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/formatting"},
                {"expect": "textDocument/didChange"},
                {"reply": [
                    {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 11}}, "newText": "STALE"}
                ]},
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

        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let done_c = done.clone();
        let task = vcx.update(|_, cx| {
            let fmt = format_document(view.clone(), cx);
            cx.spawn(async move |_| {
                fmt.await;
                done_c.set(true);
            })
        });

        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/formatting") == 1);

        // Edit while formatting is in flight; this sends didChange and unblocks the stale reply.
        view.update(vcx, |v, cx| v.run(Command::Type("// newer\n".into()), cx));

        wait_until_vcx(vcx, |_| done.get());
        drop(task);

        assert_eq!(
            view.read_with(vcx, |v, _| v.full_text()),
            "// newer\nfn main(){}\n",
            "stale formatting result must be dropped"
        );

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn format_on_save_formats_then_saves(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "fn main(){}\n").unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "fos.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"documentFormattingProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/formatting"},
                {"reply": [
                    {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 11}}, "newText": "fn main() {}"}
                ]},
                {"expect": "textDocument/didChange"},
                {"expect": "textDocument/didSave"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| {
            cx.set_global(LanguageServersGlobal(servers.clone()));
            cx.set_global(FormatSettings { format_on_save: true, participants_timeout_ms: 200 });
        });

        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
            wb.open_path(file.clone(), false, window, cx);
            wb
        });

        wait_until_vcx(vcx, |vcx| {
            let doc = wb.read_with(vcx, |wb, cx| wb.area.active_view().unwrap().read(cx).lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        wb.update_in(vcx, |wb, window, cx| wb.save_active(false, window, cx));

        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/didSave") == 1);

        assert_eq!(fs::read_to_string(&file).unwrap(), "fn main() {}\n");
        let (text, dirty) = wb.read_with(vcx, |wb, cx| {
            let v = wb.area.active_view().unwrap().read(cx);
            (v.full_text(), v.state.buffer.is_dirty())
        });
        assert_eq!(text, "fn main() {}\n");
        assert!(!dirty);

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn format_on_save_still_saves_when_the_server_errors_or_times_out(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "let x=1;\n").unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "fos_err_timeout.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"documentFormattingProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/didChange"},
                {"expect": "textDocument/formatting"},
                {"reply_error": {"code": -32603, "message": "formatter error"}},
                {"expect": "textDocument/didSave"},
                {"expect": "textDocument/didChange"},
                {"expect": "textDocument/formatting"},
                {"expect": "$/cancelRequest"},
                {"expect": "textDocument/didSave"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| {
            cx.set_global(LanguageServersGlobal(servers.clone()));
            cx.set_global(FormatSettings { format_on_save: true, participants_timeout_ms: 200 });
        });

        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
            wb.open_path(file.clone(), false, window, cx);
            wb
        });

        wait_until_vcx(vcx, |vcx| {
            let doc = wb.read_with(vcx, |wb, cx| wb.area.active_view().unwrap().read(cx).lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        // 1. Server returns an error -> file is still saved.
        let view = wb.read_with(vcx, |wb, _| wb.area.active_view().unwrap().clone());
        view.update(vcx, |v, cx| v.run(Command::Type("// err\n".into()), cx));
        wb.update_in(vcx, |wb, window, cx| wb.save_active(false, window, cx));

        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/didSave") == 1);
        assert_eq!(fs::read_to_string(&file).unwrap(), "// err\nlet x=1;\n");
        assert!(!view.read_with(vcx, |v, _| v.state.buffer.is_dirty()));

        // 2. Server never replies -> times out after 200 ms, cancels, and still saves.
        view.update(vcx, |v, cx| v.run(Command::Type("// slow\n".into()), cx));
        wb.update_in(vcx, |wb, window, cx| wb.save_active(false, window, cx));

        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/formatting") == 2);
        vcx.background_executor.advance_clock(Duration::from_millis(200));

        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/didSave") == 2);
        assert_eq!(fs::read_to_string(&file).unwrap(), "// err\n// slow\nlet x=1;\n");
        assert!(!view.read_with(vcx, |v, _| v.state.buffer.is_dirty()));
        assert_eq!(count_method(&log, "$/cancelRequest"), 1);

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn format_on_save_with_a_keystroke_in_between_saves_without_formatting(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(&file, "fn main(){}\n").unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "fos_race.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"documentFormattingProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/formatting"},
                {"expect": "textDocument/didChange"},
                {"reply": [
                    {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 11}}, "newText": "STALE_FORMAT"}
                ]},
                {"expect": "textDocument/didSave"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        cx.update(|cx| {
            cx.set_global(LanguageServersGlobal(servers.clone()));
            cx.set_global(FormatSettings { format_on_save: true, participants_timeout_ms: 200 });
        });

        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
            wb.open_path(file.clone(), false, window, cx);
            wb
        });

        wait_until_vcx(vcx, |vcx| {
            let doc = wb.read_with(vcx, |wb, cx| wb.area.active_view().unwrap().read(cx).lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        wb.update_in(vcx, |wb, window, cx| wb.save_active(false, window, cx));
        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/formatting") == 1);

        // User types while format-on-save is waiting for the server.
        let view = wb.read_with(vcx, |wb, _| wb.area.active_view().unwrap().clone());
        view.update(vcx, |v, cx| v.run(Command::Type("X".into()), cx));

        wait_until_vcx(vcx, |_| count_method(&log, "textDocument/didSave") == 1);

        assert_eq!(fs::read_to_string(&file).unwrap(), "Xfn main(){}\n");
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "Xfn main(){}\n");
        assert!(!view.read_with(vcx, |v, _| v.state.buffer.is_dirty()));

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn workspace_edit_with_a_resource_operation_changes_nothing(cx: &mut TestAppContext) {
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.rs");
        let b = dir.path().join("b.rs");
        let c = dir.path().join("c.rs");
        fs::write(&a, "let a = 1;\n").unwrap();
        fs::write(&b, "let b = 2;\n").unwrap();

        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(Some(dir.path().to_path_buf()), window, cx);
            wb.open_path(a.clone(), false, window, cx);
            wb
        });

        let edit = WorkspaceEdit {
            document_changes: Some(DocumentChanges::Operations(vec![
                DocumentChangeOperation::Edit(TextDocumentEdit {
                    text_document: OptionalVersionedTextDocumentIdentifier {
                        uri: path_to_uri(&a),
                        version: None,
                    },
                    edits: vec![OneOf::Left(lsp_edit(0, 0, 0, 10, "let a = 99;"))],
                }),
                DocumentChangeOperation::Edit(TextDocumentEdit {
                    text_document: OptionalVersionedTextDocumentIdentifier {
                        uri: path_to_uri(&b),
                        version: None,
                    },
                    edits: vec![OneOf::Left(lsp_edit(0, 0, 0, 10, "let b = 99;"))],
                }),
                DocumentChangeOperation::Op(ResourceOp::Create(CreateFile {
                    uri: path_to_uri(&c),
                    options: None,
                    annotation_id: None,
                })),
            ])),
            ..Default::default()
        };

        let res = TestAppContext::update(vcx, |cx| apply_workspace_edit(edit, cx));
        let err = res.expect_err("resource operation must be rejected");
        assert!(err.contains("resource operation"), "unexpected error: {err}");

        let (a_text, a_dirty, tab_count) = wb.read_with(vcx, |wb, cx| {
            let v = wb.area.active_view().unwrap().read(cx);
            (v.full_text(), v.state.buffer.is_dirty(), wb.area.model.tabs().len())
        });
        assert_eq!(a_text, "let a = 1;\n");
        assert!(!a_dirty);
        assert_eq!(tab_count, 1, "unopened b.rs must not have been opened");
        assert!(!c.exists(), "c.rs must not have been created");
    }

    #[gpui::test]
    fn workspace_edit_applies_changes_and_document_changes_and_server_apply_edit(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        with_syntax(cx);
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.rs");
        let b = dir.path().join("b.rs");
        fs::write(&a, "let a = 1;\nlet x = 2;\n").unwrap();
        fs::write(&b, "let b = 3;\n").unwrap();

        let uri_a = path_to_uri(&a);
        let (cmd, log) = write_script(
            dir.path(),
            "apply_edit.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"send": {
                    "jsonrpc": "2.0",
                    "id": 99,
                    "method": "workspace/applyEdit",
                    "params": {
                        "label": "server edit",
                        "edit": {
                            "documentChanges": [{
                                "textDocument": {"uri": uri_a.as_str(), "version": null},
                                "edits": [
                                    {"range": {"start": {"line": 0, "character": 8}, "end": {"line": 0, "character": 9}}, "newText": "10"}
                                ]
                            }]
                        }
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
            wb
        });

        // Wait for server-initiated workspace/applyEdit (documentChanges) to apply and respond applied: true.
        wait_until_vcx(vcx, |vcx| {
            wb.read_with(vcx, |wb, cx| {
                wb.area.active_view().unwrap().read(cx).full_text() == "let a = 10;\nlet x = 2;\n"
            })
        });

        // Now apply a multi-file `changes` WorkspaceEdit touching open a.rs (2 edits) and unopened b.rs.
        #[allow(clippy::mutable_key_type)]
        let mut changes = HashMap::new();
        changes.insert(
            path_to_uri(&a),
            vec![lsp_edit(0, 8, 0, 10, "42"), lsp_edit(1, 8, 1, 9, "99")],
        );
        changes.insert(path_to_uri(&b), vec![lsp_edit(0, 8, 0, 9, "77")]);
        let res = TestAppContext::update(vcx, |cx| {
            apply_workspace_edit(
                WorkspaceEdit {
                    changes: Some(changes),
                    ..Default::default()
                },
                cx,
            )
        });
        assert_eq!(res, Ok(()));

        // Verify b.rs opened as a non-preview dirty tab (disk still unchanged).
        let (b_tab_preview, b_tab_dirty, b_text) = wb.read_with(vcx, |wb, cx| {
            let tab = wb.area.model.tabs().iter().find(|t| t.path.as_ref() == Some(&b)).expect("b.rs tab");
            let view = match wb.area.content.get(&tab.id) {
                Some(crate::editor_area::TabContent::Text(v)) => v,
                _ => panic!("b.rs must be a text tab"),
            };
            (tab.preview, tab.dirty, view.read(cx).full_text())
        });
        assert!(!b_tab_preview, "unopened file must open as non-preview tab");
        assert!(b_tab_dirty, "edited unopened file must stay dirty");
        assert_eq!(b_text, "let b = 77;\n");
        assert_eq!(fs::read_to_string(&b).unwrap(), "let b = 3;\n");

        // Verify a.rs edits revert in one undo step.
        let a_view = wb.read_with(vcx, |wb, _| {
            let tab = wb.area.model.tabs().iter().find(|t| t.path.as_ref() == Some(&a)).unwrap();
            match wb.area.content.get(&tab.id) {
                Some(crate::editor_area::TabContent::Text(v)) => v.clone(),
                _ => panic!("a.rs text tab"),
            }
        });
        assert_eq!(a_view.read_with(vcx, |v, _| v.full_text()), "let a = 42;\nlet x = 99;\n");
        a_view.update(vcx, |v, cx| v.run(Command::Undo, cx));
        assert_eq!(a_view.read_with(vcx, |v, _| v.full_text()), "let a = 10;\nlet x = 2;\n");

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);

        let msgs = read_log(&log);
        let apply_resp = msgs
            .iter()
            .find(|m| m.get("id") == Some(&json!(99)))
            .expect("applyEdit response logged");
        assert_eq!(apply_resp["result"]["applied"], true);
    }
}
