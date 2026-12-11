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

/// Kind of language feature provider registered by an extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProviderKind {
    Hover,
    CodeAction,
    DocumentSemanticTokens,
    DocumentRangeSemanticTokens,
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
        _ => Routed::Now(Err(format!("not implemented: {}.{}", req.actor, req.method))),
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
    use edoctsur_editor::EditorState;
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
}
