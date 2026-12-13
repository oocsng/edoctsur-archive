//! Language feature provider registry (`MainThreadLanguageFeatures`, `MainThreadLanguages`),
//! selector scoring, hover, and code actions.

use std::collections::HashMap;
use std::future::poll_fn;
use std::path::Path;
use std::pin::Pin;
use std::task::Poll;

use edoctsur_exthost::host::{Call, Reply, Request, RpcError};
use edoctsur_exthost::uri::uri_path;
use edoctsur_text::{Position, Range, StandardTokenType};
use globset::GlobBuilder;
use gpui::{App, Context, Task};
use lsp_types::{
    CodeActionContext, CodeActionOrCommand, CodeActionTriggerKind, Command, Hover,
    SemanticTokensLegend, WorkspaceEdit,
};
use serde_json::{Map, Value, json};

use crate::app::Workbench;
use crate::exthost::documents::{self, DocMirror};
use crate::exthost::router::Routed;
use crate::exthost::{ExtHostGlobal, convert};
use crate::word_highlight::HighlightKind;

/// Kind of language feature provider registered by an extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProviderKind {
    Hover,
    CodeAction,
    DocumentSemanticTokens,
    DocumentRangeSemanticTokens,
    Completion,
    SignatureHelp,
    Definition,
    Implementation,
    References,
    Rename,
    DocumentFormatting,
    RangeFormatting,
    DocumentHighlight,
}

/// Extra registration metadata (display name, resolve support, provided kinds, legends, triggers).
#[derive(Clone, Debug, Default)]
pub struct ProviderExtra {
    pub display_name: Option<String>,
    pub supports_resolve: bool,
    pub provided_kinds: Vec<String>,
    pub semantic_legend: Option<SemanticTokensLegend>,
    pub metadata: Value,
}

/// One registered language feature provider.
#[derive(Clone, Debug)]
pub struct ProviderEntry {
    pub handle: u32,
    pub kind: ProviderKind,
    pub selector: Value,
    pub extension_id: Option<String>,
    pub extra: ProviderExtra,
}

/// Registry of extension language feature providers keyed by handle.
#[derive(Default)]
pub struct Providers {
    by_handle: HashMap<u32, ProviderEntry>,
    semantic_rev: u64,
}

impl Providers {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, entry: ProviderEntry) {
        if matches!(
            entry.kind,
            ProviderKind::DocumentSemanticTokens | ProviderKind::DocumentRangeSemanticTokens
        ) {
            self.semantic_rev = self.semantic_rev.wrapping_add(1);
        }
        self.by_handle.insert(entry.handle, entry);
    }

    pub fn unregister(&mut self, handle: u32) {
        if let Some(removed) = self.by_handle.remove(&handle)
            && matches!(
                removed.kind,
                ProviderKind::DocumentSemanticTokens | ProviderKind::DocumentRangeSemanticTokens
            )
        {
            self.semantic_rev = self.semantic_rev.wrapping_add(1);
        }
    }

    pub fn clear(&mut self) {
        if !self.by_handle.is_empty() {
            self.semantic_rev = self.semantic_rev.wrapping_add(1);
        }
        self.by_handle.clear();
    }

    pub fn semantic_rev(&self) -> u64 {
        self.semantic_rev
    }

    pub fn bump_semantic_rev(&mut self) {
        self.semantic_rev = self.semantic_rev.wrapping_add(1);
    }

    pub fn matching(
        &self,
        kind: ProviderKind,
        scheme: &str,
        path: Option<&Path>,
        lang: &str,
    ) -> Vec<ProviderEntry> {
        let mut hits: Vec<(u32, ProviderEntry)> = self
            .by_handle
            .values()
            .filter(|e| e.kind == kind)
            .filter_map(|e| {
                let s = score_for(&e.selector, scheme, path, lang);
                (s > 0).then(|| (s, e.clone()))
            })
            .collect();
        hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.handle.cmp(&b.1.handle)));
        hits.into_iter().map(|(_, e)| e).collect()
    }
}

/// Scores a Code-OSS `LanguageSelector` against a file URI path and language id,
/// matching `editor/common/languageSelector.ts` (`0`, `5`, or `10`).
pub fn score(selector: &Value, uri: &Path, lang: &str) -> u32 {
    score_for(selector, "file", Some(uri), lang)
}

/// Scores a Code-OSS `LanguageSelector` against a candidate scheme, optional filesystem path, and language id.
pub fn score_for(selector: &Value, scheme: &str, path: Option<&Path>, lang: &str) -> u32 {
    match selector {
        Value::Array(items) => {
            let mut best = 0;
            for item in items {
                let s = score_for(item, scheme, path, lang);
                if s == 10 {
                    return 10;
                }
                if s > best {
                    best = s;
                }
            }
            best
        }
        Value::String(s) => {
            if s == "*" {
                5
            } else if s == lang {
                10
            } else {
                0
            }
        }
        Value::Object(obj) => {
            let mut ret = 0u32;

            if let Some(sel_scheme) = obj.get("scheme").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                if sel_scheme == scheme {
                    ret = 10;
                } else if sel_scheme == "*" {
                    ret = 5;
                } else {
                    return 0;
                }
            }

            if let Some(sel_lang) = obj.get("language").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                if sel_lang == lang {
                    ret = 10;
                } else if sel_lang == "*" {
                    ret = ret.max(5);
                } else {
                    return 0;
                }
            }

            if obj
                .get("notebookType")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
            {
                // Notebooks are not supported, so candidateNotebookType is always undefined.
                return 0;
            }

            if let Some(pat_val) = obj.get("pattern").filter(|v| !v.is_null()) {
                let Some(fs_path) = path else {
                    return 0;
                };
                if match_pattern(pat_val, fs_path) {
                    ret = 10;
                } else {
                    return 0;
                }
            }

            ret
        }
        _ => 0,
    }
}

fn normalize_slashes(p: &str) -> String {
    p.replace('\\', "/")
}

fn match_pattern(pat_val: &Value, fs_path: &Path) -> bool {
    let candidate = normalize_slashes(&fs_path.to_string_lossy());
    if let Some(pat) = pat_val.as_str() {
        let pat_norm = normalize_slashes(pat);
        if candidate == pat_norm {
            return true;
        }
        return match_glob(&pat_norm, &candidate);
    }
    if let Some(obj) = pat_val.as_object() {
        let Some(pat) = obj.get("pattern").and_then(Value::as_str) else {
            return false;
        };
        let base = obj
            .get("base")
            .and_then(Value::as_str)
            .map(normalize_slashes)
            .or_else(|| {
                obj.get("baseUri")
                    .and_then(uri_path)
                    .map(|p| normalize_slashes(&p.to_string_lossy()))
            });
        let target = if let Some(base) = base {
            let prefix = base.trim_end_matches('/');
            if cfg!(windows) {
                let c_low = candidate.to_lowercase();
                let p_low = prefix.to_lowercase();
                if c_low == p_low {
                    ""
                } else if c_low.starts_with(&format!("{p_low}/")) {
                    &candidate[prefix.len() + 1..]
                } else {
                    return false;
                }
            } else if candidate == prefix {
                ""
            } else if let Some(rest) = candidate.strip_prefix(&format!("{prefix}/")) {
                rest
            } else {
                return false;
            }
        } else {
            candidate.as_str()
        };
        let pat_norm = normalize_slashes(pat);
        if target == pat_norm {
            return true;
        }
        return match_glob(&pat_norm, target);
    }
    false
}

fn match_glob(pattern: &str, candidate: &str) -> bool {
    let Ok(glob) = GlobBuilder::new(pattern)
        .case_insensitive(cfg!(windows))
        .literal_separator(false)
        .build()
    else {
        return false;
    };
    glob.compile_matcher().is_match(candidate)
}

async fn join_calls(calls: Vec<Call>) -> Vec<Result<Reply, RpcError>> {
    let total = calls.len();
    let mut pending: Vec<Option<Call>> = calls.into_iter().map(Some).collect();
    let mut results: Vec<Option<Result<Reply, RpcError>>> = (0..total).map(|_| None).collect();

    poll_fn(|cx| {
        let mut all_done = true;
        for i in 0..total {
            if let Some(call) = pending[i].as_mut() {
                match Pin::new(call).poll(cx) {
                    Poll::Ready(res) => {
                        pending[i] = None;
                        results[i] = Some(res);
                    }
                    Poll::Pending => {
                        all_done = false;
                    }
                }
            }
        }
        if all_done {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;

    results.into_iter().flatten().collect()
}

fn doc_scheme_and_path(doc: &DocMirror) -> (&str, Option<std::path::PathBuf>) {
    let scheme = doc
        .uri
        .get("scheme")
        .and_then(Value::as_str)
        .unwrap_or("file");
    let path = uri_path(&doc.uri);
    (scheme, path)
}

/// Queries all matching extension hover providers for `doc` at `pos`.
/// Dropping the returned `Task` cancels all in-flight RPC calls.
pub fn hover(doc: &DocMirror, pos: Position, cx: &App) -> Task<Vec<Hover>> {
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return Task::ready(Vec::new());
    };
    let svc = eh.0.read(cx);
    if !svc.is_running() {
        return Task::ready(Vec::new());
    }
    let (scheme, path) = doc_scheme_and_path(doc);
    let providers = svc
        .providers()
        .matching(ProviderKind::Hover, scheme, path.as_deref(), &doc.lang);
    if providers.is_empty() {
        return Task::ready(Vec::new());
    }
    let ipos = convert::to_iposition(pos);
    let calls: Vec<Call> = providers
        .into_iter()
        .filter_map(|p| {
            svc.call_cancellable(
                "ExtHostLanguageFeatures",
                "$provideHover",
                vec![json!(p.handle), doc.uri.clone(), ipos.clone(), Value::Null],
            )
        })
        .collect();
    if calls.is_empty() {
        return Task::ready(Vec::new());
    }
    cx.background_executor().spawn(async move {
        let replies = join_calls(calls).await;
        let mut out = Vec::new();
        for reply in replies {
            if let Ok(Reply::Json(val)) = reply
                && !val.is_null()
                && let Some(h) = convert::hover(&val)
            {
                out.push(h);
            }
        }
        out
    })
}

/// The highlights of the first matching extension provider that answers, `None` if none does.
pub(crate) fn document_highlights(doc: &DocMirror, pos: Position, cx: &App) -> Task<Option<Vec<(Range, HighlightKind)>>> {
    let providers = matching_providers(ProviderKind::DocumentHighlight, doc, cx);
    let Some(eh) = cx.try_global::<ExtHostGlobal>().filter(|_| !providers.is_empty()) else {
        return Task::ready(None);
    };
    let svc = eh.0.read(cx);
    let ipos = convert::to_iposition(pos);
    let calls: Vec<Call> = providers
        .into_iter()
        .filter_map(|p| {
            let args = vec![json!(p.handle), doc.uri.clone(), ipos.clone(), Value::Null];
            svc.call_cancellable("ExtHostLanguageFeatures", "$provideDocumentHighlights", args)
        })
        .collect();
    cx.background_executor().spawn(async move {
        join_calls(calls).await.into_iter().find_map(|reply| {
            let Ok(Reply::Json(val)) = reply else { return None };
            let highlights = val.as_array()?.iter().filter_map(|h| {
                let kind = match h.get("kind").and_then(Value::as_u64) {
                    Some(0) => HighlightKind::Text,
                    Some(2) => HighlightKind::Write,
                    _ => HighlightKind::Read,
                };
                Some((convert::from_irange(h.get("range")?)?, kind))
            });
            Some(highlights.collect())
        })
    })
}

/// Queries all matching extension code-action providers for `doc` at `range`.
/// Dropping the returned `Task` cancels all in-flight RPC calls.
pub fn code_actions(
    doc: &DocMirror,
    range: Range,
    ctx: &CodeActionContext,
    cx: &App,
) -> Task<Vec<CodeActionOrCommand>> {
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return Task::ready(Vec::new());
    };
    let svc = eh.0.read(cx);
    if !svc.is_running() {
        return Task::ready(Vec::new());
    }
    let (scheme, path) = doc_scheme_and_path(doc);
    let providers = svc
        .providers()
        .matching(ProviderKind::CodeAction, scheme, path.as_deref(), &doc.lang);
    if providers.is_empty() {
        return Task::ready(Vec::new());
    }
    let irange = convert::to_irange(range);
    let trigger: u32 = match ctx.trigger_kind {
        Some(CodeActionTriggerKind::AUTOMATIC) => 2,
        _ => 1,
    };
    let mut ctx_obj = Map::new();
    ctx_obj.insert("trigger".into(), json!(trigger));
    if let Some(only) = ctx.only.as_ref().and_then(|list| list.first()) {
        ctx_obj.insert("only".into(), json!(only.as_str()));
    }
    let ctx_val = Value::Object(ctx_obj);

    let mut meta: Vec<(u32, bool)> = Vec::new();
    let mut calls: Vec<Call> = Vec::new();
    for p in providers {
        if let Some(call) = svc.call_cancellable(
            "ExtHostLanguageFeatures",
            "$provideCodeActions",
            vec![
                json!(p.handle),
                doc.uri.clone(),
                irange.clone(),
                ctx_val.clone(),
            ],
        ) {
            meta.push((p.handle, p.extra.supports_resolve));
            calls.push(call);
        }
    }
    if calls.is_empty() {
        return Task::ready(Vec::new());
    }

    cx.background_executor().spawn(async move {
        let replies = join_calls(calls).await;
        let mut out = Vec::new();
        for ((handle, supports_resolve), reply) in meta.into_iter().zip(replies) {
            let Ok(Reply::Json(val)) = reply else {
                continue;
            };
            let Some(actions) = val.get("actions").and_then(Value::as_array) else {
                continue;
            };
            for action in actions {
                if let Some(converted) = convert::code_action(action, handle, supports_resolve) {
                    out.push(converted);
                }
            }
        }
        out
    })
}

/// Resolves a deferred extension code action via `ExtHostLanguageFeatures.$resolveCodeAction`.
pub fn resolve_code_action(
    handle: u32,
    cache_id: [u32; 2],
    cx: &App,
) -> Task<Option<(Option<WorkspaceEdit>, Option<Command>)>> {
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return Task::ready(None);
    };
    let svc = eh.0.read(cx);
    let Some(call) = svc.call_cancellable(
        "ExtHostLanguageFeatures",
        "$resolveCodeAction",
        vec![json!(handle), json!(cache_id)],
    ) else {
        return Task::ready(None);
    };
    cx.background_executor().spawn(async move {
        let Ok(Reply::Json(val)) = call.await else {
            return None;
        };
        let edit = val.get("edit").and_then(convert::workspace_edit);
        let cmd = val.get("command").and_then(convert::command);
        Some((edit, cmd))
    })
}

/// Releases a cached extension code-action list via `ExtHostLanguageFeatures.$releaseCodeActions`.
pub fn release_code_actions(handle: u32, cache_id: u32, cx: &App) {
    if let Some(eh) = cx.try_global::<ExtHostGlobal>() {
        eh.0.read(cx).call_detached(
            "ExtHostLanguageFeatures",
            "$releaseCodeActions",
            vec![json!(handle), json!(cache_id)],
            cx,
        );
    }
}

/// Decoded Code-OSS `ISemanticTokensDto` (`editor/common/services/semanticTokensDto.ts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemanticTokensDto {
    pub id: u32,
    pub kind: SemanticTokensDtoKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SemanticTokensDtoKind {
    Full(Vec<u32>),
    Delta(Vec<SemanticTokensDelta>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemanticTokensDelta {
    pub start: u32,
    pub delete_count: u32,
    pub data: Vec<u32>,
}

/// Decodes a little-endian `semanticTokensDto` binary buffer.
pub fn decode_semantic_tokens_dto(bytes: &[u8]) -> Option<SemanticTokensDto> {
    if !bytes.len().is_multiple_of(4) || bytes.len() < 12 {
        return None;
    }
    let words: Vec<u32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&c| u32::from_le_bytes(c))
        .collect();
    let id = words[0];
    let ty = words[1];
    let mut off = 2usize;
    match ty {
        1 => {
            let len = *words.get(off)? as usize;
            off += 1;
            let end = off.checked_add(len)?;
            if end > words.len() {
                return None;
            }
            Some(SemanticTokensDto {
                id,
                kind: SemanticTokensDtoKind::Full(words[off..end].to_vec()),
            })
        }
        2 => {
            let delta_count = *words.get(off)? as usize;
            off += 1;
            let mut deltas = Vec::with_capacity(delta_count.min(1024));
            for _ in 0..delta_count {
                let start = *words.get(off)?;
                let delete_count = *words.get(off + 1)?;
                let len = *words.get(off + 2)? as usize;
                off += 3;
                let end = off.checked_add(len)?;
                if end > words.len() {
                    return None;
                }
                deltas.push(SemanticTokensDelta {
                    start,
                    delete_count,
                    data: words[off..end].to_vec(),
                });
                off = end;
            }
            Some(SemanticTokensDto {
                id,
                kind: SemanticTokensDtoKind::Delta(deltas),
            })
        }
        _ => None,
    }
}

fn parse_semantic_legend(val: &Value) -> Option<SemanticTokensLegend> {
    serde_json::from_value(val.clone()).ok()
}

/// Reports whether a running extension host has a matching full or range semantic-tokens provider for `doc`.
pub fn has_semantic_tokens_provider(doc: &DocMirror, cx: &App) -> (bool, bool) {
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return (false, false);
    };
    let svc = eh.0.read(cx);
    if !svc.is_running() {
        return (false, false);
    }
    let (scheme, path) = doc_scheme_and_path(doc);
    let full = !svc
        .providers()
        .matching(ProviderKind::DocumentSemanticTokens, scheme, path.as_deref(), &doc.lang)
        .is_empty();
    let range = !svc
        .providers()
        .matching(ProviderKind::DocumentRangeSemanticTokens, scheme, path.as_deref(), &doc.lang)
        .is_empty();
    (full, range)
}

/// Queries matching extension semantic-tokens providers for `doc` (range provider when `range` is `Some`,
/// full document provider when `range` is `None`). Dropping the `Task` cancels in-flight calls.
pub fn semantic_tokens(
    doc: &DocMirror,
    range: Option<Range>,
    cx: &App,
) -> Task<Option<(SemanticTokensLegend, Vec<u32>)>> {
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return Task::ready(None);
    };
    let svc = eh.0.read(cx);
    if !svc.is_running() {
        return Task::ready(None);
    }
    let (scheme, path) = doc_scheme_and_path(doc);
    let kind = if range.is_some() {
        ProviderKind::DocumentRangeSemanticTokens
    } else {
        ProviderKind::DocumentSemanticTokens
    };
    let providers = svc
        .providers()
        .matching(kind, scheme, path.as_deref(), &doc.lang);
    if providers.is_empty() {
        return Task::ready(None);
    }

    let mut legends: Vec<SemanticTokensLegend> = Vec::new();
    let mut calls: Vec<Call> = Vec::new();
    for p in providers {
        let Some(legend) = p.extra.semantic_legend.clone() else {
            continue;
        };
        let call = match range {
            Some(r) => svc.call_cancellable(
                "ExtHostLanguageFeatures",
                "$provideDocumentRangeSemanticTokens",
                vec![json!(p.handle), doc.uri.clone(), convert::to_irange(r)],
            ),
            None => svc.call_cancellable(
                "ExtHostLanguageFeatures",
                "$provideDocumentSemanticTokens",
                vec![json!(p.handle), doc.uri.clone(), json!(0)],
            ),
        };
        if let Some(call) = call {
            legends.push(legend);
            calls.push(call);
        }
    }
    if calls.is_empty() {
        return Task::ready(None);
    }

    cx.background_executor().spawn(async move {
        let replies = join_calls(calls).await;
        for (legend, reply) in legends.into_iter().zip(replies) {
            let Ok(Reply::Buffer(bytes)) = reply else {
                continue;
            };
            if let Some(SemanticTokensDto {
                kind: SemanticTokensDtoKind::Full(data),
                ..
            }) = decode_semantic_tokens_dto(&bytes)
            {
                return Some((legend, data));
            }
        }
        None
    })
}

fn register_semantic_tokens_provider(
    req: &Request,
    kind: ProviderKind,
    cx: &mut Context<Workbench>,
) -> Routed {
    let Some(handle) = req.args.first().and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) else {
        return Routed::Now(Err(format!("{}.{}: missing handle", req.actor, req.method)));
    };
    let selector = req.args.get(1).cloned().unwrap_or(Value::Null);
    let legend = req.args.get(2).and_then(parse_semantic_legend);
    if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
        eh.update(cx, |svc, cx| {
            svc.providers_mut().register(ProviderEntry {
                handle,
                kind,
                selector,
                extension_id: None,
                extra: ProviderExtra {
                    semantic_legend: legend,
                    ..ProviderExtra::default()
                },
            });
            cx.notify();
        });
    }
    Routed::Now(Ok(Reply::Empty))
}

/// Handles `MainThreadLanguageFeatures` requests wired in Task 9.
pub fn handle_language_features(req: &Request, cx: &mut Context<Workbench>) -> Routed {
    match req.method.as_str() {
        "$registerHoverProvider" => {
            let Some(handle) = req.args.first().and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) else {
                return Routed::Now(Err("MainThreadLanguageFeatures.$registerHoverProvider: missing handle".into()));
            };
            let selector = req.args.get(1).cloned().unwrap_or(Value::Null);
            if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
                eh.update(cx, |svc, _| {
                    svc.providers_mut().register(ProviderEntry {
                        handle,
                        kind: ProviderKind::Hover,
                        selector,
                        extension_id: None,
                        extra: ProviderExtra::default(),
                    });
                });
            }
            Routed::Now(Ok(Reply::Empty))
        }
        "$registerCodeActionSupport" => {
            let Some(handle) = req.args.first().and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) else {
                return Routed::Now(Err("MainThreadLanguageFeatures.$registerCodeActionSupport: missing handle".into()));
            };
            let selector = req.args.get(1).cloned().unwrap_or(Value::Null);
            let metadata = req.args.get(2).cloned().unwrap_or(Value::Null);
            let display_name = req.args.get(3).and_then(Value::as_str).map(str::to_owned);
            let extension_id = req.args.get(4).and_then(Value::as_str).map(str::to_owned);
            let supports_resolve = req.args.get(5).and_then(Value::as_bool).unwrap_or(false);
            let provided_kinds = metadata
                .get("providedKinds")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
                eh.update(cx, |svc, _| {
                    svc.providers_mut().register(ProviderEntry {
                        handle,
                        kind: ProviderKind::CodeAction,
                        selector,
                        extension_id,
                        extra: ProviderExtra {
                            display_name,
                            supports_resolve,
                            provided_kinds,
                            metadata,
                            ..ProviderExtra::default()
                        },
                    });
                });
            }
            Routed::Now(Ok(Reply::Empty))
        }
        "$registerDocumentHighlightProvider" => {
            let Some(handle) = req.args.first().and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) else {
                return Routed::Now(Err("MainThreadLanguageFeatures.$registerDocumentHighlightProvider: missing handle".into()));
            };
            let selector = req.args.get(1).cloned().unwrap_or(Value::Null);
            if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
                eh.update(cx, |svc, _| {
                    svc.providers_mut().register(ProviderEntry {
                        handle,
                        kind: ProviderKind::DocumentHighlight,
                        selector,
                        extension_id: None,
                        extra: ProviderExtra::default(),
                    });
                });
            }
            Routed::Now(Ok(Reply::Empty))
        }
        // Only asked about other visible editors, and there is one editor group.
        "$registerMultiDocumentHighlightProvider" => Routed::Now(Ok(Reply::Empty)),
        "$registerDocumentSemanticTokensProvider" => {
            register_semantic_tokens_provider(req, ProviderKind::DocumentSemanticTokens, cx)
        }
        "$registerDocumentRangeSemanticTokensProvider" => {
            register_semantic_tokens_provider(req, ProviderKind::DocumentRangeSemanticTokens, cx)
        }
        "$emitDocumentSemanticTokensEvent" | "$emitDocumentRangeSemanticTokensEvent" => {
            if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
                eh.update(cx, |svc, cx| {
                    svc.providers_mut().bump_semantic_rev();
                    cx.notify();
                });
            }
            Routed::Now(Ok(Reply::Empty))
        }
        "$unregister" => {
            let Some(handle) = req.args.first().and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) else {
                return Routed::Now(Err("MainThreadLanguageFeatures.$unregister: missing handle".into()));
            };
            if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
                eh.update(cx, |svc, cx| {
                    svc.providers_mut().unregister(handle);
                    cx.notify();
                });
            }
            Routed::Now(Ok(Reply::Empty))
        }
        _ => {
            if let Some(routed) = handle_language_features_t11(req, cx) {
                return routed;
            }
            Routed::Now(Err(format!("not implemented: {}.{}", req.actor, req.method)))
        }
    }
}

/// Handles `MainThreadLanguages` requests owned by Task 9 (`$changeLanguage`, `$tokensAtPosition`).
pub fn handle_languages(req: &Request, _wb: &mut Workbench, cx: &mut Context<Workbench>) -> Routed {
    match req.method.as_str() {
        "$changeLanguage" => {
            let Some(uri) = req.args.first() else {
                return Routed::Now(Err("MainThreadLanguages.$changeLanguage: missing uri".into()));
            };
            let Some(lang_id) = req.args.get(1).and_then(Value::as_str) else {
                return Routed::Now(Err("MainThreadLanguages.$changeLanguage: missing languageId".into()));
            };
            if let Some(view) = documents::view_for_uri(uri, cx) {
                view.update(cx, |v, cx| v.set_language_id(lang_id, cx));
            }
            Routed::Now(Ok(Reply::Empty))
        }
        "$tokensAtPosition" => {
            let Some(uri) = req.args.first() else {
                return Routed::Now(Err("MainThreadLanguages.$tokensAtPosition: missing uri".into()));
            };
            let Some(pos) = req.args.get(1).and_then(convert::from_iposition) else {
                return Routed::Now(Err("MainThreadLanguages.$tokensAtPosition: missing position".into()));
            };
            let Some(view) = documents::view_for_uri(uri, cx) else {
                return Routed::Now(Ok(Reply::Empty));
            };
            let token = view.update(cx, |v, _| v.token_at_position(pos));
            let Some((kind, range)) = token else {
                return Routed::Now(Ok(Reply::Empty));
            };
            let wire_type: u32 = match kind {
                StandardTokenType::Other => 0,
                StandardTokenType::Comment => 1,
                StandardTokenType::String => 2,
                StandardTokenType::RegEx => 3,
            };
            Routed::Now(Ok(Reply::Json(json!({
                "type": wire_type,
                "range": convert::to_irange(range),
            }))))
        }
        _ => Routed::Now(Err(format!("not implemented: {}.{}", req.actor, req.method))),
    }
}

// --- Task 11 providers: completion, signature help, locations, rename, formatting ---

/// A completion list returned by one extension completion provider.
pub struct ExtCompletionList {
    pub handle: u32,
    pub cache_id: Option<u32>,
    pub items: Vec<lsp_types::CompletionItem>,
    pub is_incomplete: bool,
}

/// A signature help reply returned by one extension signature-help provider.
pub struct ExtSignatureHelp {
    pub handle: u32,
    pub cache_id: u32,
    pub help: lsp_types::SignatureHelp,
}

/// Kind of location provider query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocationKind {
    Definition,
    Implementation,
    References,
}

/// Result of preparing a rename via extension rename providers.
pub enum ExtPrepareRename {
    Prepared {
        handle: u32,
        range: lsp_types::Range,
        text: String,
    },
    DefaultBehavior {
        handle: u32,
    },
    Rejected(String),
}

fn ext_id_str(v: Option<&Value>) -> Option<String> {
    let v = v?;
    v.as_str()
        .or_else(|| v.get("value").and_then(Value::as_str))
        .map(str::to_owned)
}

fn handle_language_features_t11(req: &Request, cx: &mut Context<Workbench>) -> Option<Routed> {
    let parse_handle = || {
        req.args
            .first()
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
    };
    let register = |cx: &mut Context<Workbench>, entry: ProviderEntry| {
        if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
            eh.update(cx, |svc, _| svc.providers_mut().register(entry));
        }
        Routed::Now(Ok(Reply::Empty))
    };

    match req.method.as_str() {
        "$registerCompletionsProvider" => {
            let Some(handle) = parse_handle() else {
                return Some(Routed::Now(Err("MainThreadLanguageFeatures.$registerCompletionsProvider: missing handle".into())));
            };
            let selector = req.args.get(1).cloned().unwrap_or(Value::Null);
            let triggers = req.args.get(2).cloned().unwrap_or(json!([]));
            let supports_resolve = req.args.get(3).and_then(Value::as_bool).unwrap_or(false);
            let extension_id = ext_id_str(req.args.get(4));
            Some(register(
                cx,
                ProviderEntry {
                    handle,
                    kind: ProviderKind::Completion,
                    selector,
                    extension_id,
                    extra: ProviderExtra {
                        supports_resolve,
                        metadata: json!({ "triggerCharacters": triggers }),
                        ..Default::default()
                    },
                },
            ))
        }
        "$registerSignatureHelpProvider" => {
            let Some(handle) = parse_handle() else {
                return Some(Routed::Now(Err("MainThreadLanguageFeatures.$registerSignatureHelpProvider: missing handle".into())));
            };
            let selector = req.args.get(1).cloned().unwrap_or(Value::Null);
            let metadata = req.args.get(2).cloned().unwrap_or(Value::Null);
            Some(register(
                cx,
                ProviderEntry {
                    handle,
                    kind: ProviderKind::SignatureHelp,
                    selector,
                    extension_id: None,
                    extra: ProviderExtra {
                        metadata,
                        ..Default::default()
                    },
                },
            ))
        }
        "$registerDefinitionSupport" => {
            let Some(handle) = parse_handle() else {
                return Some(Routed::Now(Err("MainThreadLanguageFeatures.$registerDefinitionSupport: missing handle".into())));
            };
            let selector = req.args.get(1).cloned().unwrap_or(Value::Null);
            Some(register(
                cx,
                ProviderEntry {
                    handle,
                    kind: ProviderKind::Definition,
                    selector,
                    extension_id: None,
                    extra: ProviderExtra::default(),
                },
            ))
        }
        "$registerImplementationSupport" => {
            let Some(handle) = parse_handle() else {
                return Some(Routed::Now(Err("MainThreadLanguageFeatures.$registerImplementationSupport: missing handle".into())));
            };
            let selector = req.args.get(1).cloned().unwrap_or(Value::Null);
            Some(register(
                cx,
                ProviderEntry {
                    handle,
                    kind: ProviderKind::Implementation,
                    selector,
                    extension_id: None,
                    extra: ProviderExtra::default(),
                },
            ))
        }
        "$registerReferenceSupport" => {
            let Some(handle) = parse_handle() else {
                return Some(Routed::Now(Err("MainThreadLanguageFeatures.$registerReferenceSupport: missing handle".into())));
            };
            let selector = req.args.get(1).cloned().unwrap_or(Value::Null);
            Some(register(
                cx,
                ProviderEntry {
                    handle,
                    kind: ProviderKind::References,
                    selector,
                    extension_id: None,
                    extra: ProviderExtra::default(),
                },
            ))
        }
        "$registerRenameSupport" => {
            let Some(handle) = parse_handle() else {
                return Some(Routed::Now(Err("MainThreadLanguageFeatures.$registerRenameSupport: missing handle".into())));
            };
            let selector = req.args.get(1).cloned().unwrap_or(Value::Null);
            let supports_resolve = req.args.get(2).and_then(Value::as_bool).unwrap_or(false);
            Some(register(
                cx,
                ProviderEntry {
                    handle,
                    kind: ProviderKind::Rename,
                    selector,
                    extension_id: None,
                    extra: ProviderExtra {
                        supports_resolve,
                        ..Default::default()
                    },
                },
            ))
        }
        "$registerDocumentFormattingSupport" => {
            let Some(handle) = parse_handle() else {
                return Some(Routed::Now(Err("MainThreadLanguageFeatures.$registerDocumentFormattingSupport: missing handle".into())));
            };
            let selector = req.args.get(1).cloned().unwrap_or(Value::Null);
            let extension_id = ext_id_str(req.args.get(2));
            let display_name = req.args.get(3).and_then(Value::as_str).map(str::to_owned);
            Some(register(
                cx,
                ProviderEntry {
                    handle,
                    kind: ProviderKind::DocumentFormatting,
                    selector,
                    extension_id,
                    extra: ProviderExtra {
                        display_name,
                        ..Default::default()
                    },
                },
            ))
        }
        "$registerRangeFormattingSupport" => {
            let Some(handle) = parse_handle() else {
                return Some(Routed::Now(Err("MainThreadLanguageFeatures.$registerRangeFormattingSupport: missing handle".into())));
            };
            let selector = req.args.get(1).cloned().unwrap_or(Value::Null);
            let extension_id = ext_id_str(req.args.get(2));
            let display_name = req.args.get(3).and_then(Value::as_str).map(str::to_owned);
            let supports_ranges = req.args.get(4).and_then(Value::as_bool).unwrap_or(false);
            Some(register(
                cx,
                ProviderEntry {
                    handle,
                    kind: ProviderKind::RangeFormatting,
                    selector,
                    extension_id,
                    extra: ProviderExtra {
                        display_name,
                        metadata: json!({ "supportsRanges": supports_ranges }),
                        ..Default::default()
                    },
                },
            ))
        }
        _ => None,
    }
}

fn matching_providers(kind: ProviderKind, doc: &DocMirror, cx: &App) -> Vec<ProviderEntry> {
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return Vec::new();
    };
    let svc = eh.0.read(cx);
    if !svc.is_running() {
        return Vec::new();
    }
    let (scheme, path) = doc_scheme_and_path(doc);
    svc.providers().matching(kind, scheme, path.as_deref(), &doc.lang)
}

/// Whether any extension completion provider matches `doc`.
pub fn has_completion_providers(doc: &DocMirror, cx: &App) -> bool {
    !matching_providers(ProviderKind::Completion, doc, cx).is_empty()
}

/// Returns trigger characters registered by extension completion providers matching `doc`.
pub fn completion_trigger_characters(doc: &DocMirror, cx: &App) -> Vec<String> {
    let mut out = Vec::new();
    for p in matching_providers(ProviderKind::Completion, doc, cx) {
        if let Some(arr) = p.extra.metadata.get("triggerCharacters").and_then(Value::as_array) {
            for s in arr.iter().filter_map(Value::as_str) {
                if !out.iter().any(|existing| existing == s) {
                    out.push(s.to_owned());
                }
            }
        }
    }
    out
}

/// Queries all matching extension completion providers for `doc` at `pos`.
pub fn completion(
    doc: &DocMirror,
    pos: Position,
    ctx: &lsp_types::CompletionContext,
    cx: &App,
) -> Task<Vec<ExtCompletionList>> {
    let providers = matching_providers(ProviderKind::Completion, doc, cx);
    if providers.is_empty() {
        return Task::ready(Vec::new());
    }
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return Task::ready(Vec::new());
    };
    let svc = eh.0.read(cx);
    let ipos = convert::to_iposition(pos);
    let trigger_kind: u32 = match ctx.trigger_kind {
        lsp_types::CompletionTriggerKind::TRIGGER_CHARACTER => 1,
        lsp_types::CompletionTriggerKind::TRIGGER_FOR_INCOMPLETE_COMPLETIONS => 2,
        _ => 0,
    };
    let mut ctx_obj = Map::new();
    ctx_obj.insert("triggerKind".into(), json!(trigger_kind));
    if let Some(ch) = &ctx.trigger_character {
        ctx_obj.insert("triggerCharacter".into(), json!(ch));
    }
    let ctx_val = Value::Object(ctx_obj);

    let mut meta: Vec<(u32, bool)> = Vec::new();
    let mut calls: Vec<Call> = Vec::new();
    for p in providers {
        if let Some(call) = svc.call_cancellable(
            "ExtHostLanguageFeatures",
            "$provideCompletionItems",
            vec![json!(p.handle), doc.uri.clone(), ipos.clone(), ctx_val.clone()],
        ) {
            meta.push((p.handle, p.extra.supports_resolve));
            calls.push(call);
        }
    }
    if calls.is_empty() {
        return Task::ready(Vec::new());
    }

    cx.background_executor().spawn(async move {
        let replies = join_calls(calls).await;
        let mut out = Vec::new();
        for ((handle, supports_resolve), reply) in meta.into_iter().zip(replies) {
            let Ok(Reply::Json(val)) = reply else {
                continue;
            };
            if val.is_null() {
                continue;
            }
            let default_range = val.get("a").filter(|v| !v.is_null());
            let Some(completions) = val.get("b").and_then(Value::as_array) else {
                continue;
            };
            let items: Vec<lsp_types::CompletionItem> = completions
                .iter()
                .filter_map(|d| convert::completion_item(d, default_range, handle, supports_resolve))
                .collect();
            let is_incomplete = val.get("c").and_then(Value::as_bool).unwrap_or(false);
            let cache_id = val
                .get("x")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok());
            out.push(ExtCompletionList {
                handle,
                cache_id,
                items,
                is_incomplete,
            });
        }
        out
    })
}

/// Resolves a deferred extension completion item via `ExtHostLanguageFeatures.$resolveCompletionItem`.
pub fn resolve_completion(
    handle: u32,
    cache_id: [u32; 2],
    cx: &App,
) -> Task<Option<lsp_types::CompletionItem>> {
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return Task::ready(None);
    };
    let svc = eh.0.read(cx);
    let Some(call) = svc.call_cancellable(
        "ExtHostLanguageFeatures",
        "$resolveCompletionItem",
        vec![json!(handle), json!(cache_id)],
    ) else {
        return Task::ready(None);
    };
    cx.background_executor().spawn(async move {
        let Ok(Reply::Json(val)) = call.await else {
            return None;
        };
        if val.is_null() {
            return None;
        }
        convert::completion_item(&val, None, handle, false)
    })
}

/// Releases a cached extension completion list via `ExtHostLanguageFeatures.$releaseCompletionItems`.
pub fn release_completion(handle: u32, cache_id: u32, cx: &App) {
    if let Some(eh) = cx.try_global::<ExtHostGlobal>() {
        eh.0.read(cx).call_detached(
            "ExtHostLanguageFeatures",
            "$releaseCompletionItems",
            vec![json!(handle), json!(cache_id)],
            cx,
        );
    }
}

/// Whether any extension signature-help provider matches `doc`.
pub fn has_signature_help_providers(doc: &DocMirror, cx: &App) -> bool {
    !matching_providers(ProviderKind::SignatureHelp, doc, cx).is_empty()
}

/// Returns `(trigger_characters, retrigger_characters)` from matching extension signature-help providers.
pub fn signature_help_triggers(doc: &DocMirror, cx: &App) -> (Vec<String>, Vec<String>) {
    let mut triggers = Vec::new();
    let mut retriggers = Vec::new();
    for p in matching_providers(ProviderKind::SignatureHelp, doc, cx) {
        if let Some(arr) = p.extra.metadata.get("triggerCharacters").and_then(Value::as_array) {
            for s in arr.iter().filter_map(Value::as_str) {
                if !triggers.iter().any(|e| e == s) {
                    triggers.push(s.to_owned());
                }
            }
        }
        if let Some(arr) = p.extra.metadata.get("retriggerCharacters").and_then(Value::as_array) {
            for s in arr.iter().filter_map(Value::as_str) {
                if !retriggers.iter().any(|e| e == s) {
                    retriggers.push(s.to_owned());
                }
            }
        }
    }
    (triggers, retriggers)
}

/// Queries matching extension signature-help providers for `doc` at `pos`.
pub fn signature_help(
    doc: &DocMirror,
    pos: Position,
    ctx: &lsp_types::SignatureHelpContext,
    cx: &App,
) -> Task<Option<ExtSignatureHelp>> {
    let providers = matching_providers(ProviderKind::SignatureHelp, doc, cx);
    if providers.is_empty() {
        return Task::ready(None);
    }
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return Task::ready(None);
    };
    let svc = eh.0.read(cx);
    let ipos = convert::to_iposition(pos);
    let trigger_kind: u32 = match ctx.trigger_kind {
        lsp_types::SignatureHelpTriggerKind::TRIGGER_CHARACTER => 2,
        lsp_types::SignatureHelpTriggerKind::CONTENT_CHANGE => 3,
        _ => 1,
    };
    let mut ctx_obj = Map::new();
    ctx_obj.insert("triggerKind".into(), json!(trigger_kind));
    if let Some(ch) = &ctx.trigger_character {
        ctx_obj.insert("triggerCharacter".into(), json!(ch));
    }
    ctx_obj.insert("isRetrigger".into(), json!(ctx.is_retrigger));
    let ctx_val = Value::Object(ctx_obj);

    let mut handles = Vec::new();
    let mut calls = Vec::new();
    for p in providers {
        if let Some(call) = svc.call_cancellable(
            "ExtHostLanguageFeatures",
            "$provideSignatureHelp",
            vec![json!(p.handle), doc.uri.clone(), ipos.clone(), ctx_val.clone()],
        ) {
            handles.push(p.handle);
            calls.push(call);
        }
    }
    if calls.is_empty() {
        return Task::ready(None);
    }

    cx.background_executor().spawn(async move {
        let replies = join_calls(calls).await;
        for (handle, reply) in handles.into_iter().zip(replies) {
            if let Ok(Reply::Json(val)) = reply
                && !val.is_null()
                && let Some((cache_id, help)) = convert::signature_help(&val)
                && !help.signatures.is_empty()
            {
                return Some(ExtSignatureHelp {
                    handle,
                    cache_id,
                    help,
                });
            }
        }
        None
    })
}

/// Releases a cached extension signature-help result via `ExtHostLanguageFeatures.$releaseSignatureHelp`.
pub fn release_signature_help(handle: u32, cache_id: u32, cx: &App) {
    if let Some(eh) = cx.try_global::<ExtHostGlobal>() {
        eh.0.read(cx).call_detached(
            "ExtHostLanguageFeatures",
            "$releaseSignatureHelp",
            vec![json!(handle), json!(cache_id)],
            cx,
        );
    }
}

fn location_provider_kind(kind: LocationKind) -> ProviderKind {
    match kind {
        LocationKind::Definition => ProviderKind::Definition,
        LocationKind::Implementation => ProviderKind::Implementation,
        LocationKind::References => ProviderKind::References,
    }
}

/// Whether any extension location provider of `kind` matches `doc`.
pub fn has_location_providers(kind: LocationKind, doc: &DocMirror, cx: &App) -> bool {
    !matching_providers(location_provider_kind(kind), doc, cx).is_empty()
}

/// Queries all matching extension definition/implementation/reference providers for `doc` at `pos`.
pub fn locations(
    kind: LocationKind,
    doc: &DocMirror,
    pos: Position,
    include_declaration: bool,
    cx: &App,
) -> Task<Vec<lsp_types::Location>> {
    let providers = matching_providers(location_provider_kind(kind), doc, cx);
    if providers.is_empty() {
        return Task::ready(Vec::new());
    }
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return Task::ready(Vec::new());
    };
    let svc = eh.0.read(cx);
    let ipos = convert::to_iposition(pos);
    let method = match kind {
        LocationKind::Definition => "$provideDefinition",
        LocationKind::Implementation => "$provideImplementation",
        LocationKind::References => "$provideReferences",
    };

    let calls: Vec<Call> = providers
        .into_iter()
        .filter_map(|p| {
            let args = match kind {
                LocationKind::References => vec![
                    json!(p.handle),
                    doc.uri.clone(),
                    ipos.clone(),
                    json!({ "includeDeclaration": include_declaration }),
                ],
                _ => vec![json!(p.handle), doc.uri.clone(), ipos.clone()],
            };
            svc.call_cancellable("ExtHostLanguageFeatures", method, args)
        })
        .collect();
    if calls.is_empty() {
        return Task::ready(Vec::new());
    }

    cx.background_executor().spawn(async move {
        let replies = join_calls(calls).await;
        let mut out = Vec::new();
        for reply in replies {
            if let Ok(Reply::Json(val)) = reply
                && !val.is_null()
            {
                out.extend(convert::locations(&val));
            }
        }
        out
    })
}

/// Whether any extension rename provider matches `doc`.
pub fn has_rename_providers(doc: &DocMirror, cx: &App) -> bool {
    !matching_providers(ProviderKind::Rename, doc, cx).is_empty()
}

/// Prepares a rename at `pos` via matching extension rename providers.
pub fn prepare_rename(doc: &DocMirror, pos: Position, cx: &App) -> Task<Option<ExtPrepareRename>> {
    let providers = matching_providers(ProviderKind::Rename, doc, cx);
    let Some(first) = providers.into_iter().next() else {
        return Task::ready(None);
    };
    if !first.extra.supports_resolve {
        return Task::ready(Some(ExtPrepareRename::DefaultBehavior {
            handle: first.handle,
        }));
    }
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return Task::ready(None);
    };
    let svc = eh.0.read(cx);
    let ipos = convert::to_iposition(pos);
    let handle = first.handle;
    let Some(call) = svc.call_cancellable(
        "ExtHostLanguageFeatures",
        "$resolveRenameLocation",
        vec![json!(handle), doc.uri.clone(), ipos],
    ) else {
        return Task::ready(None);
    };
    cx.background_executor().spawn(async move {
        match call.await {
            Ok(Reply::Json(val)) if !val.is_null() => match convert::rename_location(&val)? {
                Ok((range, text)) => Some(ExtPrepareRename::Prepared { handle, range, text }),
                Err(reason) => Some(ExtPrepareRename::Rejected(reason)),
            },
            // the provider names no range: VS Code takes the word under the cursor
            Ok(_) => Some(ExtPrepareRename::DefaultBehavior { handle }),
            Err(_) => None,
        }
    })
}

/// Computes rename edits at `pos` via an extension rename provider.
pub fn rename(
    doc: &DocMirror,
    pos: Position,
    new_name: String,
    handle: Option<u32>,
    cx: &App,
) -> Task<Option<Result<WorkspaceEdit, String>>> {
    let target_handle = match handle {
        Some(h) => h,
        None => match matching_providers(ProviderKind::Rename, doc, cx).into_iter().next() {
            Some(p) => p.handle,
            None => return Task::ready(None),
        },
    };
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return Task::ready(None);
    };
    let svc = eh.0.read(cx);
    let ipos = convert::to_iposition(pos);
    let Some(call) = svc.call_cancellable(
        "ExtHostLanguageFeatures",
        "$provideRenameEdits",
        vec![json!(target_handle), doc.uri.clone(), ipos, json!(new_name)],
    ) else {
        return Task::ready(None);
    };
    cx.background_executor().spawn(async move {
        match call.await {
            Ok(Reply::Json(val)) if !val.is_null() => {
                if let Some(reason) = val
                    .get("rejectReason")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    return Some(Err(reason.to_owned()));
                }
                convert::workspace_edit(&val).map(Ok)
            }
            Ok(_) => None,
            Err(err) => Some(Err(err.to_string())),
        }
    })
}

/// Extension formatters that can format the whole of `doc`: document formatters, then range formatters of
/// extensions that have no document formatter.
pub fn format_providers(doc: &DocMirror, cx: &App) -> Vec<ProviderEntry> {
    let mut out = matching_providers(ProviderKind::DocumentFormatting, doc, cx);
    for p in matching_providers(ProviderKind::RangeFormatting, doc, cx) {
        let already = p.extension_id.as_deref().is_some_and(|id| {
            out.iter()
                .any(|d| d.extension_id.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(id)))
        });
        if !already {
            out.push(p);
        }
    }
    out
}

/// Extension formatters that can format a part of `doc`.
pub fn range_format_providers(doc: &DocMirror, cx: &App) -> Vec<ProviderEntry> {
    matching_providers(ProviderKind::RangeFormatting, doc, cx)
}

/// Formats `doc` (or `range`) using a specific registered extension formatting provider `handle`.
pub fn format_with_handle(
    handle: u32,
    doc: &DocMirror,
    range: Option<Range>,
    opts: &lsp_types::FormattingOptions,
    cx: &App,
) -> Task<Option<Vec<lsp_types::TextEdit>>> {
    let Some(eh) = cx.try_global::<ExtHostGlobal>() else {
        return Task::ready(None);
    };
    let svc = eh.0.read(cx);
    if !svc.is_running() {
        return Task::ready(None);
    }
    let opts_val = json!({
        "tabSize": opts.tab_size,
        "insertSpaces": opts.insert_spaces,
    });
    let (method, args) = match range {
        Some(r) => (
            "$provideDocumentRangeFormattingEdits",
            vec![json!(handle), doc.uri.clone(), convert::to_irange(r), opts_val],
        ),
        None => (
            "$provideDocumentFormattingEdits",
            vec![json!(handle), doc.uri.clone(), opts_val],
        ),
    };
    let Some(call) = svc.call_cancellable("ExtHostLanguageFeatures", method, args) else {
        return Task::ready(None);
    };
    cx.background_executor().spawn(async move {
        let Ok(Reply::Json(val)) = call.await else {
            return None;
        };
        let arr = val.as_array()?;
        let edits: Vec<lsp_types::TextEdit> = arr.iter().filter_map(convert::text_edit).collect();
        Some(edits)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_view::EditorView;
    use crate::exthost::{
        ExtHostGlobal, ExtHostService, ExtensionsGlobal, OutputChannels, OutputChannelsGlobal,
        fixture_ext_dir,
    };
    use crate::hover::HoverContent;
    use crate::lsp::test_support::{count_method, wait_until_vcx, with_syntax, write_script};
    use crate::lsp::{LanguageServers, LanguageServersGlobal};
    use crate::scale::UiScale;
    use edoctsur_editor::{EditorState, Selection};
    use edoctsur_exthost::host::{FakeHost, FakeHostCmd, HostEvent, HostHandle};
    use edoctsur_exthost::uri::file_uri;
    use edoctsur_extensions::Extension;
    use gpui::{AppContext, Modifiers, Pixels, Point, TestAppContext, VisualTestContext, point, px};
    use std::cell::RefCell;
    use std::path::Path;
    use std::rc::Rc;
    use std::time::Duration;

    fn word_point(
        view: &gpui::Entity<EditorView>,
        vcx: &mut VisualTestContext,
        line: u32,
        col: u32,
    ) -> Point<Pixels> {
        view.read_with(vcx, |v, _| {
            let b = v.editor_bounds();
            let lh = v.font_line_height();
            let top = b.origin.y + px(line as f32 * lh);
            let center_y = top + px(lh * 0.5);
            let x = b.origin.x + px(v.editor_gutter() + col as f32 * 7.5 + 3.0);
            point(x, center_y)
        })
    }

    type FakeHosts = Rc<RefCell<Vec<FakeHost>>>;

    fn setup_exthost_with_lsp(
        cx: &mut TestAppContext,
        lsp_servers: gpui::Entity<LanguageServers>,
    ) -> (
        gpui::Entity<ExtHostService>,
        gpui::Entity<Workbench>,
        FakeHosts,
        &mut VisualTestContext,
    ) {
        let fakes: Rc<RefCell<Vec<FakeHost>>> = Rc::new(RefCell::new(Vec::new()));
        let fakes_c = fakes.clone();
        let svc = ExtHostService::with_starter(move |_| {
            let (h, rx, fake) = HostHandle::fake();
            fakes_c.borrow_mut().push(fake);
            Ok((h, rx))
        });
        let ext = Extension {
            id: "acme.lang".to_owned(),
            dir: fixture_ext_dir("acme.lang"),
            builtin: false,
            manifest: json!({
                "name": "lang",
                "publisher": "acme",
                "version": "1.0.0",
                "main": "./out/ext.js",
                "activationEvents": ["*"],
            }),
        };
        with_syntax(cx);
        let oc = cx.new(|_| OutputChannels::new());
        let eh = cx.new(|_| svc);
        cx.update(|cx| {
            cx.set_global(UiScale(1.0));
            cx.set_global(ExtensionsGlobal(vec![ext]));
            cx.set_global(OutputChannelsGlobal(oc));
            cx.set_global(LanguageServersGlobal(lsp_servers));
            cx.set_global(ExtHostGlobal(eh.clone()));
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| Workbench::new(None, window, cx));
        vcx.run_until_parked();

        eh.update(vcx, |s, cx| s.fire("*", cx));
        vcx.run_until_parked();
        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        (eh, wb, fakes, vcx)
    }

    #[test]
    fn selector_score() {
        let csv_path = Path::new("C:/fixture/dir/data.csv");
        let rs_path = Path::new("C:/fixture/src/main.rs");

        assert_eq!(score(&json!({"$serialized": true, "language": "*"}), csv_path, "csv"), 5);
        assert_eq!(score(&json!({"$serialized": true, "language": "csv"}), csv_path, "csv"), 10);
        assert_eq!(score(&json!({"$serialized": true, "language": "csv"}), rs_path, "rust"), 0);
        assert_eq!(score(&json!({"$serialized": true, "pattern": "**/*.csv"}), csv_path, "csv"), 10);
        assert_eq!(score(&json!({"$serialized": true, "pattern": "**/*.csv"}), rs_path, "rust"), 0);
        assert_eq!(
            score(&json!({"$serialized": true, "scheme": "chatSessionInput"}), csv_path, "csv"),
            0
        );
        assert_eq!(
            score(
                &json!([
                    {"$serialized": true, "scheme": "chatSessionInput"},
                    {"$serialized": true, "language": "*"},
                    {"$serialized": true, "language": "csv"}
                ]),
                csv_path,
                "csv"
            ),
            10
        );
    }

    #[gpui::test]
    fn hover_merges_ext_and_lsp(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        std::fs::write(&file, "\n\n\n\n\nfn greet() {}\n").unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "hover_merge.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"hoverProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/hover"},
                {"reply": {"contents": {"kind": "markdown", "value": "LSP hover info"}}},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        let (_eh, _wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers.clone());

        // Register extension hover provider matching all languages.
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 1,
            actor: "MainThreadLanguageFeatures",
            method: "$registerHoverProvider".into(),
            args: vec![json!(1), json!([{"$serialized": true, "language": "*"}])],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, view_vcx) =
            cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        wait_until_vcx(view_vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });
        view_vcx.run_until_parked();

        // Hover on "greet" (line 5, col 4).
        let pt = word_point(&view, view_vcx, 5, 4);
        view_vcx.simulate_mouse_move(pt, None, Modifiers::none());
        view_vcx.background_executor.advance_clock(Duration::from_millis(300));
        view_vcx.run_until_parked();

        // Reply to the extension's $provideHover call.
        wait_until_vcx(view_vcx, |_| {
            let mut replied = false;
            while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
                if let FakeHostCmd::Call {
                    actor,
                    method,
                    reply,
                    ..
                } = cmd
                    && actor == "ExtHostLanguageFeatures"
                    && method == "$provideHover"
                {
                    reply.send(Ok(Reply::Json(json!({
                        "id": 1,
                        "contents": [{ "value": "Ext hover info" }]
                    }))));
                    replied = true;
                }
            }
            replied
        });

        wait_until_vcx(view_vcx, |vcx| {
            view.read_with(vcx, |v, _| v.hover_contents().len() == 2)
        });

        let contents = view.read_with(view_vcx, |v, _| v.hover_contents());
        assert!(contents.contains(&HoverContent::Markdown("LSP hover info".into())));
        assert!(contents.contains(&HoverContent::Markdown("Ext hover info".into())));

        let fut = servers.update(view_vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn code_action_from_extension_runs_its_command(cx: &mut TestAppContext) {
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers);

        // Register extension code action provider.
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 1,
            actor: "MainThreadLanguageFeatures",
            method: "$registerCodeActionSupport".into(),
            args: vec![
                json!(2),
                json!([{"$serialized": true, "language": "*", "scheme": "file"}]),
                json!({"providedKinds": ["quickfix"]}),
                json!("cSpell"),
                json!("streetsidesoftware.code-spell-checker"),
                json!(false),
            ],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "helo world\n").unwrap();
        wb.update_in(vcx, |w, window, cx| w.open_path(file.clone(), false, window, cx));
        vcx.run_until_parked();
        let view = wb.read_with(vcx, |w, _| w.area.active_view().cloned().unwrap());
        // The extension registers its command before offering it in a code action.
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 1,
            actor: "MainThreadCommands",
            method: "$registerCommand".into(),
            args: vec![json!("cSpell.addWordToUserDictionary")],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        // Trigger code actions (ctrl-.).
        view.update(vcx, |v, cx| v.code_actions_open(cx));
        vcx.run_until_parked();

        // Reply with a Command action and an Edit action.
        let mut provided = false;
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Call {
                actor,
                method,
                reply,
                ..
            } = cmd
                && actor == "ExtHostLanguageFeatures"
                && method == "$provideCodeActions"
            {
                reply.send(Ok(Reply::Json(json!({
                    "cacheId": 42,
                    "actions": [
                        {
                            "_isSynthetic": true,
                            "title": "Add 'helo' to dictionary",
                            "command": {
                                "id": "cSpell.addWordToUserDictionary",
                                "title": "Add 'helo' to dictionary",
                                "arguments": ["helo"]
                            }
                        },
                        {
                            "cacheId": [42, 1],
                            "title": "Change to 'hello'",
                            "kind": "quickfix",
                            "edit": {
                                "edits": [{
                                    "resource": file_uri(&file),
                                    "textEdit": {
                                        "range": {
                                            "startLineNumber": 1,
                                            "startColumn": 1,
                                            "endLineNumber": 1,
                                            "endColumn": 5
                                        },
                                        "text": "hello"
                                    }
                                }]
                            }
                        }
                    ]
                }))));
                provided = true;
            }
        }
        assert!(provided, "expected $provideCodeActions call");
        vcx.run_until_parked();

        // Choose item 0 (the Command action) via Enter.
        let consumed = view.update(vcx, |v, cx| v.code_actions_key("enter", cx));
        assert!(consumed);
        vcx.run_until_parked();

        let mut executed = None;
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Call {
                actor,
                method,
                args,
                ..
            } = cmd
                && actor == "ExtHostCommands"
                && method == "$executeContributedCommand"
            {
                executed = Some(args);
            }
        }
        assert_eq!(
            executed,
            Some(vec![json!("cSpell.addWordToUserDictionary"), json!("helo")]),
            "Command code action must invoke ExtHostCommands.$executeContributedCommand"
        );

        // Re-open menu (from cache), move down to item 1 (Edit action), press Enter.
        view.update(vcx, |v, cx| v.code_actions_open(cx));
        vcx.run_until_parked();
        assert!(view.update(vcx, |v, cx| v.code_actions_key("down", cx)));
        assert!(view.update(vcx, |v, cx| v.code_actions_key("enter", cx)));
        vcx.run_until_parked();

        let text = view.read_with(vcx, |v, _| v.full_text());
        assert_eq!(text, "hello world\n", "Edit code action must apply workspace edit");
    }

    #[gpui::test]
    fn stale_provider_call_cancelled(cx: &mut TestAppContext) {
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, _wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers);

        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 1,
            actor: "MainThreadLanguageFeatures",
            method: "$registerHoverProvider".into(),
            args: vec![json!(7), json!([{"$serialized": true, "language": "*"}])],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hover.rs");
        std::fs::write(&file, "\n\n\nalpha beta\n").unwrap();
        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, view_vcx) =
            cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));
        view_vcx.run_until_parked();

        // 1. Hover on "alpha" — provider intentionally never replies.
        let p1 = word_point(&view, view_vcx, 3, 1);
        view_vcx.simulate_mouse_move(p1, None, Modifiers::none());
        view_vcx.background_executor.advance_clock(Duration::from_millis(300));
        view_vcx.run_until_parked();

        // Keep the first reply sender alive so the provider never answers.
        let mut first_req = None;
        let mut _held_reply = None;
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Call {
                req,
                actor,
                method,
                cancellable,
                reply,
                ..
            } = cmd
                && actor == "ExtHostLanguageFeatures"
                && method == "$provideHover"
            {
                assert!(cancellable, "$provideHover must be sent as cancellable");
                first_req = Some(req);
                _held_reply = Some(reply);
            }
        }
        let first_req = first_req.expect("first $provideHover call");

        // Editor remains responsive while first provider hasn't answered: trigger second hover on "beta".
        let p2 = word_point(&view, view_vcx, 3, 7);
        view_vcx.simulate_mouse_move(p2, None, Modifiers::none());
        view_vcx.run_until_parked();

        let mut cancelled = Vec::new();
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Cancel(req) = cmd {
                cancelled.push(req);
            }
        }
        assert!(
            cancelled.contains(&first_req),
            "second hover must drop first Call and send Cancel({first_req}); got {cancelled:?}"
        );
    }

    #[gpui::test]
    fn change_language_and_tokens_at_position(cx: &mut TestAppContext) {
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers);

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("doc.txt");
        std::fs::write(&file, "hello world\n").unwrap();
        wb.update_in(vcx, |w, window, cx| w.open_path(file.clone(), false, window, cx));
        vcx.run_until_parked();
        let view = wb.read_with(vcx, |w, _| w.area.active_view().cloned().unwrap());
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        // 1. $changeLanguage updates the editor language id.
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 20,
            actor: "MainThreadLanguages",
            method: "$changeLanguage".into(),
            args: vec![file_uri(&file), json!("markdown")],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();
        assert_eq!(view.read_with(vcx, |v, _| v.language_id().to_owned()), "markdown");

        // 2. $tokensAtPosition returns token type and 1-based range.
        while fakes.borrow_mut()[0].try_recv().is_some() {}
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 21,
            actor: "MainThreadLanguages",
            method: "$tokensAtPosition".into(),
            args: vec![file_uri(&file), json!({"lineNumber": 1, "column": 2})],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();

        let mut token_reply = None;
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Reply { req: 21, res } = cmd {
                token_reply = Some(res);
            }
        }
        let Ok(Reply::Json(val)) = token_reply.expect("reply for $tokensAtPosition") else {
            panic!("expected Json reply");
        };
        assert_eq!(val["type"], 0);
        assert_eq!(val["range"]["startLineNumber"], 1);
        assert_eq!(val["range"]["startColumn"], 1);

        // 3. Unwired $register* returns not implemented.
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 22,
            actor: "MainThreadLanguageFeatures",
            method: "$registerCodeLensSupport".into(),
            args: vec![json!(99), json!([]), Value::Null],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();
        let mut lens_reply = None;
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Reply { req: 22, res } = cmd {
                lens_reply = Some(res);
            }
        }
        assert_eq!(
            lens_reply,
            Some(Err(
                "not implemented: MainThreadLanguageFeatures.$registerCodeLensSupport".to_owned()
            ))
        );
    }

    #[gpui::test]
    fn range_semantic_tokens_decode(cx: &mut TestAppContext) {
        use crate::colors::{ThemeGlobal, hsla};
        use crate::editor_view::SyntaxGlobal;

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, _wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers);

        // Register a document range semantic tokens provider matching all languages.
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 30,
            actor: "MainThreadLanguageFeatures",
            method: "$registerDocumentRangeSemanticTokensProvider".into(),
            args: vec![
                json!(11),
                json!([{"$serialized": true, "language": "*"}]),
                json!({
                    "tokenTypes": ["macro", "string"],
                    "tokenModifiers": []
                }),
                Value::Null,
            ],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("data.csv");
        std::fs::write(&file, "alpha,beta\n").unwrap();
        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, view_vcx) =
            cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        view_vcx.background_executor.advance_clock(Duration::from_millis(300));
        view_vcx.run_until_parked();

        // Hand-encoded semanticTokensDto (little-endian u32 words):
        // id = 1, type = 1 (Full), length = 10,
        // token 0: line 0, col 0, len 5 ("alpha"), type 0 (macro), mods 0
        // token 1: delta_line 0, delta_col 6 (col 6), len 4 ("beta"), type 1 (string), mods 0
        let words: [u32; 13] = [1, 1, 10, 0, 0, 5, 0, 0, 0, 6, 4, 1, 0];
        let mut dto_bytes = Vec::with_capacity(words.len() * 4);
        for w in words {
            dto_bytes.extend_from_slice(&w.to_le_bytes());
        }

        let mut provided = false;
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Call {
                actor,
                method,
                reply,
                ..
            } = cmd
                && actor == "ExtHostLanguageFeatures"
                && method == "$provideDocumentRangeSemanticTokens"
            {
                reply.send(Ok(Reply::Buffer(dto_bytes.clone())));
                provided = true;
            }
        }
        assert!(provided, "expected $provideDocumentRangeSemanticTokens call");
        view_vcx.run_until_parked();

        let color_at = |vcx: &mut VisualTestContext, byte_off: usize| -> gpui::Hsla {
            view.read_with(vcx, |v, cx| {
                let runs = v.line_text_runs(0, cx);
                let mut pos = 0;
                for r in runs {
                    if byte_off >= pos && byte_off < pos + r.len {
                        return r.color;
                    }
                    pos += r.len;
                }
                panic!("no run at byte {byte_off}");
            })
        };

        let expected_macro = view.read_with(view_vcx, |_, cx| {
            let theme = &cx.global::<ThemeGlobal>().0;
            let syntax = &cx.global::<SyntaxGlobal>().0;
            hsla(edoctsur_syntax::semantic::style(theme, syntax.token_theme(), "macro", &[], "plaintext").unwrap().foreground)
        });
        let expected_string = view.read_with(view_vcx, |_, cx| {
            let theme = &cx.global::<ThemeGlobal>().0;
            let syntax = &cx.global::<SyntaxGlobal>().0;
            hsla(edoctsur_syntax::semantic::style(theme, syntax.token_theme(), "string", &[], "plaintext").unwrap().foreground)
        });
        assert_ne!(expected_macro, expected_string);
        assert_eq!(color_at(view_vcx, 0), expected_macro);
        assert_eq!(color_at(view_vcx, 6), expected_string);
    }

    #[gpui::test]
    fn completion_lists_merge(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        std::fs::write(&file, "fn main() {\n    pr\n}\n").unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "comp_merge.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"completionProvider": {}}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/completion"},
                {"reply": {"isIncomplete": false, "items": [{"label": "println_lsp", "kind": 3}]}},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        let (_eh, _wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers.clone());

        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 1,
            actor: "MainThreadLanguageFeatures",
            method: "$registerCompletionsProvider".into(),
            args: vec![
                json!(10),
                json!([{"$serialized": true, "language": "*"}]),
                json!(["."]),
                json!(false),
                json!({"value": "acme.lang", "_lower": "acme.lang"}),
            ],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, view_vcx) =
            cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        wait_until_vcx(view_vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });
        view.update(view_vcx, |v, cx| {
            v.reveal_position(Position { line: 1, column: 6 }, cx);
            v.suggest_request(crate::suggest::Trigger::Invoked, None, cx);
        });
        view_vcx.run_until_parked();

        // Reply to extension $provideCompletionItems if sent.
        let mut ext_called = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            view_vcx.run_until_parked();
            while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
                if let FakeHostCmd::Call { actor, method, reply, .. } = cmd
                    && actor == "ExtHostLanguageFeatures"
                    && method == "$provideCompletionItems"
                {
                    reply.send(Ok(Reply::Json(json!({
                        "a": {
                            "insert": {"startLineNumber": 2, "startColumn": 5, "endLineNumber": 2, "endColumn": 7},
                            "replace": {"startLineNumber": 2, "startColumn": 5, "endLineNumber": 2, "endColumn": 7}
                        },
                        "b": [
                            {"a": "prefix_ext", "b": 1, "h": "prefix_ext"}
                        ],
                        "c": false,
                        "d": 1,
                        "x": 1
                    }))));
                    ext_called = true;
                }
            }
            if ext_called && view.read_with(view_vcx, |v, _| v.suggest_labels().len() >= 2) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        let labels = view.read_with(view_vcx, |v, _| v.suggest_labels());
        assert!(ext_called, "extension $provideCompletionItems was not called");
        assert!(labels.contains(&"println_lsp".to_owned()), "missing LSP item: {labels:?}");
        assert!(labels.contains(&"prefix_ext".to_owned()), "missing extension item: {labels:?}");

        let fut = servers.update(view_vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn definition_merges_locations(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let target_lsp = dir.path().join("lsp_def.rs");
        let target_ext = dir.path().join("ext_def.rs");
        std::fs::write(&file, "fn main() { foo(); }\n").unwrap();
        std::fs::write(&target_lsp, "fn foo() {}\n").unwrap();
        std::fs::write(&target_ext, "fn foo() {}\n").unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "def_merge.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"definitionProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/definition"},
                {"reply": [{
                    "uri": edoctsur_lsp::uri::path_to_uri(&target_lsp).as_str(),
                    "range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 6}}
                }]},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        let (_eh, _wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers.clone());

        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 1,
            actor: "MainThreadLanguageFeatures",
            method: "$registerDefinitionSupport".into(),
            args: vec![json!(11), json!([{"$serialized": true, "language": "*"}])],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, view_vcx) =
            cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));

        wait_until_vcx(view_vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        let nav_places: Rc<RefCell<Vec<crate::references::Place>>> = Rc::new(RefCell::new(Vec::new()));
        let nav_c = nav_places.clone();
        view_vcx.update(|_, cx| {
            cx.subscribe(&view, move |_, ev: &crate::references::Navigate, _| {
                nav_c.borrow_mut().extend(ev.places.clone());
            })
            .detach();
        });

        view.update(view_vcx, |v, cx| {
            v.go_to(crate::references::GotoKind::Definition, Position { line: 0, column: 13 }, cx);
        });
        view_vcx.run_until_parked();

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            view_vcx.run_until_parked();
            while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
                if let FakeHostCmd::Call { actor, method, reply, .. } = cmd
                    && actor == "ExtHostLanguageFeatures"
                    && method == "$provideDefinition"
                {
                    reply.send(Ok(Reply::Json(json!([{
                        "uri": file_uri(&target_ext),
                        "range": {"startLineNumber": 1, "startColumn": 1, "endLineNumber": 1, "endColumn": 12},
                        "targetSelectionRange": {"startLineNumber": 1, "startColumn": 4, "endLineNumber": 1, "endColumn": 7}
                    }]))));
                }
            }
            if nav_places.borrow().len() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        let got = nav_places.borrow().clone();
        assert_eq!(got.len(), 2, "expected merged LSP + extension locations, got {got:?}");
        assert!(got.iter().any(|(p, _)| p.file_name() == target_lsp.file_name()));
        assert!(got.iter().any(|(p, _)| p.file_name() == target_ext.file_name()));

        let fut = servers.update(view_vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn default_formatter_choice(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let user_dir = dir.path().join("user");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::write(user_dir.join("settings.json"), "{}\n").unwrap();
        let file = dir.path().join("a.rs");
        std::fs::write(&file, "fn main(){}\n").unwrap();

        let (cmd, log) = write_script(
            dir.path(),
            "fmt_choice.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"documentFormattingProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/didChange"},
                {"expect": "textDocument/formatting"},
                {"reply": [{
                    "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 12}},
                    "newText": "fn lsp_fmt() {}"
                }]},
                {"expect": "textDocument/didChange"},
                {"expect": "textDocument/didChange"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );

        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        let (_eh, wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers.clone());
        wb.update(vcx, |w, _| w.user_dir_override = Some(user_dir.clone()));

        // Register extension formatter "acme.prettier".
        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 1,
            actor: "MainThreadLanguageFeatures",
            method: "$registerDocumentFormattingSupport".into(),
            args: vec![
                json!(12),
                json!([{"$serialized": true, "language": "rust"}]),
                json!({"value": "acme.prettier", "_lower": "acme.prettier"}),
                json!("Prettier"),
            ],
            buffers: Vec::new(),
        }));
        vcx.run_until_parked();
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        wb.update_in(vcx, |w, window, cx| w.open_path(file.clone(), false, window, cx));
        vcx.run_until_parked();
        let view = wb.read_with(vcx, |w, _| w.area.active_view().cloned().unwrap());

        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        // 1. editor.defaultFormatter naming an extension picks it.
        vcx.update(|_, cx| {
            let mut m = serde_json::Map::new();
            m.insert("editor.defaultFormatter".into(), json!("acme.prettier"));
            cx.set_global(crate::app::UserSettingsJson(m));
        });
        let fmt1 = vcx.update(|_, cx| crate::lsp::apply::format_document(view.clone(), cx));
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            vcx.run_until_parked();
            while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
                if let FakeHostCmd::Call { actor, method, reply, .. } = cmd
                    && actor == "ExtHostLanguageFeatures"
                    && method == "$provideDocumentFormattingEdits"
                {
                    reply.send(Ok(Reply::Json(json!([{
                        "range": {"startLineNumber": 1, "startColumn": 1, "endLineNumber": 1, "endColumn": 12},
                        "text": "fn ext_fmt()"
                    }]))));
                }
            }
            if view.read_with(vcx, |v, _| v.full_text() == "fn ext_fmt()\n") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(fmt1);
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "fn ext_fmt()\n");
        assert_eq!(count_method(&log, "textDocument/formatting"), 0);

        // 2. Naming a BUILTIN_COVERED id picks the built-in LSP server.
        vcx.update(|_, cx| {
            let mut m = serde_json::Map::new();
            m.insert("editor.defaultFormatter".into(), json!("rust-lang.rust-analyzer"));
            cx.set_global(crate::app::UserSettingsJson(m));
        });
        let fmt2 = vcx.update(|_, cx| crate::lsp::apply::format_document(view.clone(), cx));
        wait_until_vcx(vcx, |vcx| {
            view.read_with(vcx, |v, _| v.full_text() == "fn lsp_fmt() {}\n")
        });
        drop(fmt2);
        assert_eq!(count_method(&log, "textDocument/formatting"), 1);

        // 3. Explicit Format Document with two candidates and no setting shows modal dialog with "Configure...".
        vcx.update(|_, cx| {
            cx.set_global(crate::app::UserSettingsJson(serde_json::Map::new()));
        });
        let fmt3 = vcx.update(|_, cx| crate::lsp::apply::format_document(view.clone(), cx));
        vcx.run_until_parked();
        wb.read_with(vcx, |w, _| {
            assert!(w.notifications.items.is_empty(), "explicit format should not show a notification");
            let d = w.dialog.as_ref().expect("multiple formatters modal dialog");
            assert_eq!(d.message, "Configure Default Formatter");
            let detail = d.detail.as_deref().expect("dialog detail");
            assert!(
                detail.starts_with("There are multiple formatters for '")
                    && detail.ends_with("files. One of them should be configured as default formatter."),
                "unexpected dialog detail: {detail}"
            );
            assert_eq!(d.buttons, ["Configure...", "Cancel"]);
        });

        // Clicking Configure... opens the quick pick, and accepting Prettier writes [rust].editor.defaultFormatter
        // and immediately formats the document with Prettier.
        wb.update_in(vcx, |w, window, cx| w.close_dialog(Some(0), window, cx));
        vcx.run_until_parked();
        drop(fmt3);
        let prettier_idx = wb.read_with(vcx, |w, _| {
            let q = w.quick.as_ref().expect("quick pick should open");
            q.items
                .iter()
                .position(|it| it.label == "Prettier")
                .expect("Prettier should be in quick pick")
        });
        wb.update_in(vcx, |w, window, cx| {
            w.quick_accept(prettier_idx, window, cx);
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            vcx.run_until_parked();
            while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
                if let FakeHostCmd::Call { actor, method, reply, .. } = cmd
                    && actor == "ExtHostLanguageFeatures"
                    && method == "$provideDocumentFormattingEdits"
                {
                    reply.send(Ok(Reply::Json(json!([{
                        "range": {"startLineNumber": 1, "startColumn": 1, "endLineNumber": 1, "endColumn": 16},
                        "text": "fn configured_fmt()"
                    }]))));
                }
            }
            if view.read_with(vcx, |v, _| v.full_text() == "fn configured_fmt()\n") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        let saved = std::fs::read_to_string(user_dir.join("settings.json")).unwrap();
        let parsed = crate::settings::parse_settings_json(&saved);
        assert_eq!(parsed["[rust]"]["editor.defaultFormatter"], json!("acme.prettier"));
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "fn configured_fmt()\n");

        // 4. Another language's built-in id does not pick this server: explicit format reports it in the modal dialog.
        vcx.update(|_, cx| {
            let mut m = serde_json::Map::new();
            m.insert("editor.defaultFormatter".into(), json!("golang.go"));
            cx.set_global(crate::app::UserSettingsJson(m));
        });
        vcx.update(|_, cx| crate::lsp::apply::format_document(view.clone(), cx)).detach();
        vcx.run_until_parked();
        wb.read_with(vcx, |w, _| {
            let want = "Extension 'golang.go' is configured as formatter but not available. Select a different default formatter to continue.";
            let d = w.dialog.as_ref().expect("not available modal dialog");
            assert_eq!(d.message, "Configure Default Formatter");
            assert_eq!(d.detail.as_deref(), Some(want));
            assert_eq!(d.buttons, ["Configure...", "Cancel"]);
        });
        wb.update_in(vcx, |w, window, cx| w.close_dialog(None, window, cx));
        vcx.run_until_parked();

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    fn host_request(fake: &FakeHost, req: u32, actor: &'static str, method: &str, args: Vec<Value>) {
        fake.send_event(HostEvent::Request(Request { req, actor, method: method.into(), args, buffers: Vec::new() }));
    }

    /// The item's command may point at arguments the host cached with the list, so it must go out before the release.
    #[gpui::test]
    fn completion_command_runs_before_release(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "pr").unwrap();
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers);
        let selector = json!([{"$serialized": true, "language": "*"}]);
        host_request(&fakes.borrow()[0], 1, "MainThreadLanguageFeatures", "$registerCompletionsProvider", vec![
            json!(10), selector, json!([]), json!(false), json!({"value": "acme.lang"}),
        ]);
        host_request(&fakes.borrow()[0], 2, "MainThreadCommands", "$registerCommand", vec![json!("acme.after")]);
        vcx.run_until_parked();
        wb.update_in(vcx, |w, window, cx| w.open_path(file.clone(), false, window, cx));
        vcx.run_until_parked();
        let view = wb.read_with(vcx, |w, _| w.area.active_view().cloned().unwrap());
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        view.update(vcx, |v, cx| {
            v.reveal_position(Position { line: 0, column: 2 }, cx);
            v.suggest_request(crate::suggest::Trigger::Invoked, None, cx);
        });
        vcx.run_until_parked();
        let range = json!({"startLineNumber": 1, "startColumn": 1, "endLineNumber": 1, "endColumn": 3});
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Call { method, reply, .. } = cmd
                && method == "$provideCompletionItems"
            {
                reply.send(Ok(Reply::Json(json!({
                    "a": {"insert": range, "replace": range},
                    "b": [{"a": "prefix", "o": "acme.after", "x": [1, 0]}],
                    "x": 1
                }))));
            }
        }
        vcx.run_until_parked();
        assert_eq!(view.read_with(vcx, |v, _| v.suggest_labels()), ["prefix"]);

        // Accept from inside a window update, as a key press does.
        wb.update_in(vcx, |_, _, cx| view.update(cx, |v, cx| v.suggest_key("tab", cx)));
        vcx.run_until_parked();
        let mut sent = Vec::new();
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Call { method, .. } = cmd
                && (method == "$executeContributedCommand" || method == "$releaseCompletionItems")
            {
                sent.push(method.to_string());
            }
        }
        assert_eq!(sent, ["$executeContributedCommand", "$releaseCompletionItems"]);
    }

    /// As in VS Code, a range formatter also serves Format Document.
    #[gpui::test]
    fn range_formatter_formats_document(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "one\nti\u{1EBF}ng \u{1F980}").unwrap();
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers);
        host_request(&fakes.borrow()[0], 1, "MainThreadLanguageFeatures", "$registerRangeFormattingSupport", vec![
            json!(13),
            json!([{"$serialized": true, "language": "*"}]),
            json!({"value": "acme.range"}),
            json!("Range"),
            json!(false),
        ]);
        vcx.run_until_parked();
        wb.update_in(vcx, |w, window, cx| w.open_path(file.clone(), false, window, cx));
        vcx.run_until_parked();
        let view = wb.read_with(vcx, |w, _| w.area.active_view().cloned().unwrap());
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        vcx.update(|_, cx| crate::lsp::apply::format_document(view.clone(), cx)).detach();
        vcx.run_until_parked();
        let mut asked = None;
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Call { method, args, reply, .. } = cmd
                && method == "$provideDocumentRangeFormattingEdits"
            {
                asked = Some(args[2].clone());
                reply.send(Ok(Reply::Json(json!([{"range": args[2], "text": "done"}]))));
            }
        }
        vcx.run_until_parked();
        assert_eq!(
            asked.expect("range formatter was not asked"),
            json!({"startLineNumber": 1, "startColumn": 1, "endLineNumber": 2, "endColumn": 9})
        );
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "done");
    }

    /// A rename provider that has no range of its own falls back to the word under the cursor.
    #[gpui::test]
    fn rename_without_a_resolved_range_uses_the_word(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "word").unwrap();
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers);
        host_request(&fakes.borrow()[0], 1, "MainThreadLanguageFeatures", "$registerRenameSupport", vec![
            json!(14), json!([{"$serialized": true, "language": "*"}]), json!(true),
        ]);
        vcx.run_until_parked();
        wb.update_in(vcx, |w, window, cx| w.open_path(file.clone(), false, window, cx));
        vcx.run_until_parked();
        let view = wb.read_with(vcx, |w, _| w.area.active_view().cloned().unwrap());
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        view.update(vcx, |v, cx| v.rename_start(cx));
        vcx.run_until_parked();
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Call { method, reply, .. } = cmd
                && method == "$resolveRenameLocation"
            {
                reply.send(Ok(Reply::Empty));
            }
        }
        vcx.run_until_parked();
        assert!(view.update(vcx, |v, _| v.rename_input().is_some()), "rename box did not open");
    }

    fn asked_format(fakes: &FakeHosts, want: &str, text: &str) -> Vec<Value> {
        let mut ranges = Vec::new();
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Call { method, args, reply, .. } = cmd
                && method == want
            {
                ranges.push(args[2].clone());
                reply.send(Ok(Reply::Json(json!([{"range": args[2], "text": text}]))));
            }
        }
        ranges
    }

    fn register_formatter(fakes: &FakeHosts, req: u32, method: &str, handle: u32, extension: &str) {
        host_request(&fakes.borrow()[0], req, "MainThreadLanguageFeatures", method, vec![
            json!(handle),
            json!([{"$serialized": true, "language": "*"}]),
            json!({"value": extension}),
            json!(extension),
            json!(false),
        ]);
    }

    fn set_default_formatter(vcx: &mut VisualTestContext, id: &str) {
        vcx.update(|_, cx| {
            let mut m = serde_json::Map::new();
            m.insert("editor.defaultFormatter".into(), json!(id));
            cx.set_global(crate::app::UserSettingsJson(m));
        });
    }

    fn open_text(
        dir: &Path,
        name: &str,
        text: &str,
        wb: &gpui::Entity<Workbench>,
        vcx: &mut VisualTestContext,
    ) -> gpui::Entity<EditorView> {
        let file = dir.join(name);
        std::fs::write(&file, text).unwrap();
        wb.update_in(vcx, |w, window, cx| w.open_path(file, false, window, cx));
        vcx.run_until_parked();
        wb.read_with(vcx, |w, _| w.area.active_view().cloned().unwrap())
    }

    fn select(view: &gpui::Entity<EditorView>, vcx: &mut VisualTestContext, ranges: &[(u32, u32, u32, u32)]) {
        view.update(vcx, |v, cx| {
            let sels = ranges
                .iter()
                .map(|&(sl, sc, el, ec)| Selection {
                    anchor: Position { line: sl, column: sc },
                    head: Position { line: el, column: ec },
                })
                .collect();
            v.set_selections(sels, cx);
        });
    }

    fn format_selection_command(wb: &gpui::Entity<Workbench>, vcx: &mut VisualTestContext) {
        wb.update_in(vcx, |w, window, cx| {
            w.run_command("editor.action.formatSelection", window, cx);
        });
        vcx.run_until_parked();
    }

    fn irange(sl: u32, sc: u32, el: u32, ec: u32) -> Value {
        json!({"startLineNumber": sl, "startColumn": sc, "endLineNumber": el, "endColumn": ec})
    }

    #[gpui::test]
    fn format_selection_asks_the_range_formatter_for_the_selection(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers);
        register_formatter(&fakes, 1, "$registerRangeFormattingSupport", 13, "acme.range");
        vcx.run_until_parked();
        let view = open_text(dir.path(), "a.txt", "one\nti\u{1EBF}ng \u{1F980}\nthree", &wb, vcx);
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        select(&view, vcx, &[(0, 1, 0, 3)]);
        format_selection_command(&wb, vcx);
        assert_eq!(asked_format(&fakes, "$provideDocumentRangeFormattingEdits", "NE"), [irange(1, 2, 1, 4)]);
        vcx.run_until_parked();
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "oNE\nti\u{1EBF}ng \u{1F980}\nthree");

        // An empty selection formats its whole line.
        select(&view, vcx, &[(1, 2, 1, 2)]);
        format_selection_command(&wb, vcx);
        assert_eq!(asked_format(&fakes, "$provideDocumentRangeFormattingEdits", "line"), [irange(2, 1, 2, 9)]);
        vcx.run_until_parked();
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "oNE\nline\nthree");

        // The default chord reaches the command through the focused editor.
        select(&view, vcx, &[(2, 0, 2, 2)]);
        vcx.simulate_keystrokes("ctrl-k ctrl-f");
        vcx.run_until_parked();
        assert_eq!(asked_format(&fakes, "$provideDocumentRangeFormattingEdits", "th"), [irange(3, 1, 3, 3)]);
    }

    #[gpui::test]
    fn format_selection_formats_every_selection_in_one_undo_step(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers);
        register_formatter(&fakes, 1, "$registerRangeFormattingSupport", 13, "acme.range");
        vcx.run_until_parked();
        let view = open_text(dir.path(), "a.txt", "one\ntwo\nthree", &wb, vcx);
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        // Out of order, and the first two touch: they are asked for as one range.
        select(&view, vcx, &[(2, 0, 2, 5), (0, 0, 0, 1), (0, 1, 0, 3)]);
        format_selection_command(&wb, vcx);
        assert_eq!(
            asked_format(&fakes, "$provideDocumentRangeFormattingEdits", "x"),
            [irange(1, 1, 1, 4), irange(3, 1, 3, 6)]
        );
        vcx.run_until_parked();
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "x\ntwo\nx");
        view.update(vcx, |v, cx| v.run(edoctsur_editor::Command::Undo, cx));
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "one\ntwo\nthree");
    }

    #[gpui::test]
    fn format_selection_uses_lsp_range_formatting(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let (cmd, log) = write_script(
            dir.path(),
            "fmt_range.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"documentRangeFormattingProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/rangeFormatting"},
                {"reply": [{
                    "range": {"start": {"line": 0, "character": 6}, "end": {"line": 0, "character": 9}},
                    "newText": "x = 1"
                }]},
                {"expect": "textDocument/didChange"},
                {"expect": "textDocument/didChange"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        let (_eh, wb, _fakes, vcx) = setup_exthost_with_lsp(cx, servers.clone());
        let view = open_text(dir.path(), "a.rs", "\"\u{1F980}\"; x=1;\n", &wb, vcx);
        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        // Columns are UTF-16: the crab is two units.
        select(&view, vcx, &[(0, 6, 0, 9)]);
        format_selection_command(&wb, vcx);
        wait_until_vcx(vcx, |vcx| view.read_with(vcx, |v, _| v.full_text() == "\"\u{1F980}\"; x = 1;\n"));
        let msgs = crate::lsp::test_support::read_log(&log);
        let req = msgs.iter().find(|m| m["method"] == "textDocument/rangeFormatting").unwrap();
        assert_eq!(
            req["params"]["range"],
            json!({"start": {"line": 0, "character": 6}, "end": {"line": 0, "character": 9}})
        );
        assert_eq!(req["params"]["options"]["tabSize"], 4);

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    fn name_acme_lang(vcx: &mut VisualTestContext) {
        vcx.update(|_, cx| {
            cx.global_mut::<ExtensionsGlobal>().0[0].manifest["displayName"] = json!("Acme Lang");
        });
    }

    fn notification_messages(wb: &gpui::Entity<Workbench>, vcx: &mut VisualTestContext) -> Vec<String> {
        wb.read_with(vcx, |w, _| w.notifications.items.iter().map(|n| n.message.clone()).collect())
    }

    fn configure_dialog_choices(wb: &gpui::Entity<Workbench>, vcx: &mut VisualTestContext) -> Vec<String> {
        wb.update_in(vcx, |w, window, cx| w.close_dialog(Some(0), window, cx));
        vcx.run_until_parked();
        wb.read_with(vcx, |w, _| {
            w.quick.as_ref().expect("quick pick").items.iter().map(|i| i.label.clone()).collect()
        })
    }

    #[gpui::test]
    fn configured_formatter_that_cannot_format_the_file_says_miss_1(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers);
        name_acme_lang(vcx);
        register_formatter(&fakes, 1, "$registerDocumentFormattingSupport", 12, "acme.other");
        vcx.run_until_parked();
        let view = open_text(dir.path(), "a.txt", "one", &wb, vcx);
        let lang = view.read_with(vcx, |v, _| v.language_name().to_owned());
        set_default_formatter(vcx, "acme.lang");
        while fakes.borrow_mut()[0].try_recv().is_some() {}
        let want = format!("Extension 'Acme Lang' is configured as formatter but it cannot format '{lang}'-files");

        // Explicit command shows modal dialog and does not format.
        vcx.update(|_, cx| crate::lsp::apply::format_document(view.clone(), cx)).detach();
        vcx.run_until_parked();
        wb.read_with(vcx, |w, _| {
            assert!(w.notifications.items.is_empty());
            let d = w.dialog.as_ref().expect("miss.1 modal dialog");
            assert_eq!(d.message, "Configure Default Formatter");
            assert_eq!(d.detail.as_deref(), Some(want.as_str()));
            assert_eq!(d.buttons, ["Configure...", "Cancel"]);
        });
        assert!(asked_format(&fakes, "$provideDocumentFormattingEdits", "no").is_empty());
        assert_eq!(configure_dialog_choices(&wb, vcx), ["acme.other"]);

        // Format on save (silent) shows a notification instead of a modal dialog, and does not format.
        vcx.update(|_, cx| {
            crate::lsp::apply::format_document_with_timeout(view.clone(), Some(Duration::from_millis(200)), cx)
        })
        .detach();
        vcx.run_until_parked();
        assert!(wb.read_with(vcx, |w, _| w.dialog.is_none()));
        assert_eq!(notification_messages(&wb, vcx).first(), Some(&want));
        assert!(asked_format(&fakes, "$provideDocumentFormattingEdits", "no").is_empty());
    }

    #[gpui::test]
    fn configured_formatter_without_range_support_says_miss_2(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let user_dir = dir.path().join("user");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::write(user_dir.join("settings.json"), "{}\n").unwrap();
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers);
        wb.update(vcx, |w, _| w.user_dir_override = Some(user_dir.clone()));
        name_acme_lang(vcx);
        register_formatter(&fakes, 1, "$registerDocumentFormattingSupport", 12, "acme.lang");
        register_formatter(&fakes, 2, "$registerRangeFormattingSupport", 13, "acme.range");
        vcx.run_until_parked();
        let view = open_text(dir.path(), "a.txt", "one", &wb, vcx);
        let lang = view.read_with(vcx, |v, _| v.language_name().to_owned());
        set_default_formatter(vcx, "acme.lang");
        while fakes.borrow_mut()[0].try_recv().is_some() {}

        select(&view, vcx, &[(0, 0, 0, 3)]);
        format_selection_command(&wb, vcx);
        let want = format!(
            "Extension 'Acme Lang' is configured as formatter but it can only format '{lang}'-files as a whole, not selections or parts of it."
        );
        wb.read_with(vcx, |w, _| {
            assert!(w.notifications.items.is_empty());
            let d = w.dialog.as_ref().expect("miss.2 modal dialog");
            assert_eq!(d.message, "Configure Default Formatter");
            assert_eq!(d.detail.as_deref(), Some(want.as_str()));
            assert_eq!(d.buttons, ["Configure...", "Cancel"]);
        });
        assert!(asked_format(&fakes, "$provideDocumentRangeFormattingEdits", "no").is_empty());
        // Only formatters that can format a selection are offered; accepting one formats the selection.
        assert_eq!(configure_dialog_choices(&wb, vcx), ["acme.range"]);
        wb.update_in(vcx, |w, window, cx| w.quick_accept(0, window, cx));
        vcx.run_until_parked();
        assert_eq!(asked_format(&fakes, "$provideDocumentRangeFormattingEdits", "ONE"), [irange(1, 1, 1, 4)]);
        vcx.run_until_parked();
        assert_eq!(view.read_with(vcx, |v, _| v.full_text()), "ONE");
    }

    #[gpui::test]
    fn format_document_without_any_formatter_offers_to_install_one(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, wb, _fakes, vcx) = setup_exthost_with_lsp(cx, servers);
        let view = open_text(dir.path(), "a.txt", "one", &wb, vcx);

        // Format on save and Format Selection stay quiet.
        vcx.update(|_, cx| {
            crate::lsp::apply::format_document_with_timeout(view.clone(), Some(Duration::from_millis(200)), cx)
        })
        .detach();
        format_selection_command(&wb, vcx);
        assert!(wb.read_with(vcx, |w, _| w.dialog.is_none() && w.notifications.items.is_empty()));

        vcx.update(|_, cx| crate::lsp::apply::format_document(view.clone(), cx)).detach();
        vcx.run_until_parked();
        wb.read_with(vcx, |w, _| {
            let d = w.dialog.as_ref().expect("no-formatter dialog");
            assert_eq!(d.message, "There is no formatter for 'plaintext' files installed.");
            assert_eq!(d.buttons, ["Install Formatter...", "Cancel"]);
        });
        wb.update_in(vcx, |w, window, cx| {
            w.layout.sidebar_visible = false;
            w.close_dialog(Some(0), window, cx);
        });
        vcx.run_until_parked();
        wb.read_with(vcx, |w, cx| {
            assert_eq!(crate::activity_bar::ACTIVITY_VIEWS[w.activity].1, "Extensions");
            assert!(w.layout.sidebar_visible);
            assert_eq!(w.extensions.input.read(cx).text(), "category:formatters plaintext");
        });
        assert_eq!(
            crate::extensions_view::list::split_category("category:formatters plaintext"),
            ("plaintext".to_owned(), Some("Formatters".to_owned()))
        );
    }

    #[gpui::test]
    fn lsp_range_only_formatter_formats_whole_document(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let (cmd, log) = write_script(
            dir.path(),
            "fmt_range_only_doc.json",
            json!([
                {"expect": "initialize"},
                {"reply": {"capabilities": {"documentRangeFormattingProvider": true}}},
                {"expect": "initialized"},
                {"expect": "textDocument/didOpen"},
                {"expect": "textDocument/rangeFormatting"},
                {"reply": [{
                    "range": {"start": {"line": 0, "character": 0}, "end": {"line": 1, "character": 8}},
                    "newText": "formatted"
                }]},
                {"expect": "textDocument/didChange"},
                {"expect": "shutdown"},
                {"reply": null},
                {"expect": "exit"},
                {"exit": 0}
            ]),
        );
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(move |_| Some(cmd.clone())), json!({})));
        let (_eh, wb, _fakes, vcx) = setup_exthost_with_lsp(cx, servers.clone());
        let view = open_text(dir.path(), "a.rs", "one\nti\u{1EBF}ng \u{1F980}", &wb, vcx);
        wait_until_vcx(vcx, |vcx| {
            let doc = view.read_with(vcx, |v, _| v.lsp_doc().unwrap());
            servers.read_with(vcx, |s, _| s.server_for(doc).is_some())
                && count_method(&log, "textDocument/didOpen") == 1
        });

        vcx.update(|_, cx| crate::lsp::apply::format_document(view.clone(), cx)).detach();
        wait_until_vcx(vcx, |vcx| view.read_with(vcx, |v, _| v.full_text() == "formatted"));
        let msgs = crate::lsp::test_support::read_log(&log);
        let req = msgs.iter().find(|m| m["method"] == "textDocument/rangeFormatting").unwrap();
        assert_eq!(
            req["params"]["range"],
            json!({"start": {"line": 0, "character": 0}, "end": {"line": 1, "character": 8}})
        );

        let fut = servers.update(vcx, |s, _| s.shutdown());
        futures::executor::block_on(fut);
    }

    #[gpui::test]
    fn formatting_language_status_item_reports_conflict_and_configures_default(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let user_dir = dir.path().join("user");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::write(user_dir.join("settings.json"), "{}\n").unwrap();
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers);
        wb.update(vcx, |w, _| w.user_dir_override = Some(user_dir.clone()));

        register_formatter(&fakes, 1, "$registerDocumentFormattingSupport", 12, "acme.one");
        vcx.run_until_parked();
        let view = open_text(dir.path(), "a.txt", "one", &wb, vcx);

        // Single formatter: no conflict status item.
        let statuses = wb.read_with(vcx, |w, cx| w.active_language_statuses(cx));
        assert!(statuses.iter().all(|s| s.id != "formatter.conflict"));

        // Second formatter with no default: Formatting conflict status item appears.
        register_formatter(&fakes, 2, "$registerRangeFormattingSupport", 13, "acme.two");
        vcx.run_until_parked();
        while fakes.borrow_mut()[0].try_recv().is_some() {}
        let statuses = wb.read_with(vcx, |w, cx| w.active_language_statuses(cx));
        let item = statuses
            .iter()
            .find(|s| s.id == "formatter.conflict")
            .expect("Formatting language status item");
        assert_eq!(item.name, "Formatter Conflicts");
        assert_eq!(item.label, "Formatting");
        assert_eq!(item.severity, crate::notifications::Severity::Error);
        assert!(
            item.detail.starts_with("There are multiple formatters for '")
                && item.detail.ends_with("files. One of them should be configured as default formatter."),
            "unexpected detail: {}",
            item.detail
        );
        let (title, cmd_id, args) = item.command.clone().expect("Configure... command");
        assert_eq!(title, "Configure...");

        // Running its command opens the quick pick; accepting sets default, does not format, and clears the status item.
        wb.update_in(vcx, |w, window, cx| {
            crate::exthost::status::execute_status_command(&cmd_id, args.clone(), w, window, cx);
        });
        vcx.run_until_parked();
        let idx = wb.read_with(vcx, |w, _| {
            w.quick
                .as_ref()
                .expect("quick pick should open")
                .items
                .iter()
                .position(|i| i.label == "acme.one")
                .expect("acme.one in quick pick")
        });
        wb.update_in(vcx, |w, window, cx| w.quick_accept(idx, window, cx));
        vcx.run_until_parked();
        assert!(asked_format(&fakes, "$provideDocumentFormattingEdits", "no").is_empty());
        let saved = std::fs::read_to_string(user_dir.join("settings.json")).unwrap();
        let parsed = crate::settings::parse_settings_json(&saved);
        assert_eq!(parsed["[plaintext]"]["editor.defaultFormatter"], json!("acme.one"));
        let statuses = wb.read_with(vcx, |w, cx| w.active_language_statuses(cx));
        assert!(statuses.iter().all(|s| s.id != "formatter.conflict"));

        // Setting an unavailable default brings the conflict item back.
        set_default_formatter(vcx, "acme.missing");
        let statuses = wb.read_with(vcx, |w, cx| w.active_language_statuses(cx));
        let item = statuses
            .iter()
            .find(|s| s.id == "formatter.conflict")
            .expect("Formatting conflict status item for missing formatter");
        assert_eq!(
            item.detail,
            "Extension 'acme.missing' is configured as formatter but not available. Select a different default formatter to continue."
        );
        let _ = view;
    }

    #[gpui::test]
    fn ext_document_highlights_reach_the_editor(cx: &mut TestAppContext) {
        use crate::word_highlight::HighlightKind::{Read, Write};
        cx.background_executor.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        std::fs::write(&file, "let foo = foo;\n").unwrap();
        let servers = cx.new(|_| LanguageServers::new_with(Box::new(|_| None), json!({})));
        let (_eh, _wb, fakes, vcx) = setup_exthost_with_lsp(cx, servers);
        for (req, method) in [(1, "$registerDocumentHighlightProvider"), (2, "$registerMultiDocumentHighlightProvider")] {
            fakes.borrow()[0].send_event(HostEvent::Request(Request {
                req,
                actor: "MainThreadLanguageFeatures",
                method: method.into(),
                args: vec![json!(req), json!([{"$serialized": true, "language": "*"}])],
                buffers: Vec::new(),
            }));
        }
        vcx.run_until_parked();
        let mut failed = 0;
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Reply { res: Err(_), .. } = cmd {
                failed += 1;
            }
        }
        assert_eq!(failed, 0, "both registrations are accepted");

        let buffer = edoctsur_text::load(&file).unwrap();
        let (view, view_vcx) = cx.add_window_view(|_, cx| EditorView::new(EditorState::new(buffer), Some(file.clone()), cx));
        view_vcx.update(|window, cx| window.focus(&gpui::Focusable::focus_handle(view.read(cx), cx), cx));
        view_vcx.run_until_parked();
        view.update(view_vcx, |v, cx| v.set_selections(vec![edoctsur_editor::Selection::caret(Position { line: 0, column: 5 })], cx));
        wait_until_vcx(view_vcx, |vcx| {
            vcx.background_executor.advance_clock(Duration::from_millis(50));
            while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
                if let FakeHostCmd::Call { method, reply, args, .. } = cmd
                    && method == "$provideDocumentHighlights"
                {
                    assert_eq!(args[2], json!({"lineNumber": 1, "column": 6}));
                    let range = |a: u32, b: u32| json!({"startLineNumber": 1, "startColumn": a, "endLineNumber": 1, "endColumn": b});
                    reply.send(Ok(Reply::Json(json!([{"range": range(5, 8), "kind": 2}, {"range": range(11, 14), "kind": 1}]))));
                }
            }
            view.read_with(vcx, |v, _| !v.word_highlights().is_empty())
        });
        assert_eq!(view.read_with(view_vcx, |v, _| v.word_highlights()), [(0, 4, 7, Write), (0, 10, 13, Read)]);
    }
}
