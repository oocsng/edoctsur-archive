//! Routes incoming `MainThread*` RPC requests to their owning service module.

use edoctsur_exthost::host::{Reply, Request};
use gpui::{Context, Window};
use serde_json::json;

use crate::app::Workbench;
use crate::exthost::{
    commands, configuration, decorations, diagnostics, documents, languages, lifecycle, messages,
    output, quick_open, status, storage,
};

pub enum Routed {
    Now(Result<Reply, String>),
    Later,
}

pub fn route(
    req: Request,
    wb: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Routed {
    match (req.actor, req.method.as_str()) {
        ("MainThreadWindow", "$getInitialState") => lifecycle::window_get_initial_state(window),
        ("MainThreadChatSkills", "$getTools") => Routed::Now(Ok(Reply::Json(json!([])))),
        ("MainThreadLogger", _) => lifecycle::handle_logger(&req, cx),
        ("MainThreadTelemetry", _) => Routed::Now(Ok(Reply::Empty)),
        (
            "MainThreadExtensionService",
            "$onWillActivateExtension"
            | "$onDidActivateExtension"
            | "$onExtensionActivationError"
            | "$onExtensionRuntimeError"
            | "$setPerformanceMarks",
        ) => lifecycle::handle_extension_service(&req, cx),
        ("MainThreadConsole", "$logExtensionHostMessage") => lifecycle::handle_console(&req, cx),
        ("MainThreadErrors", "$onUnexpectedError") => lifecycle::handle_errors(&req, cx),
        ("MainThreadFileSystem", "$ensureActivation") => Routed::Now(Ok(Reply::Empty)),
        ("MainThreadCommands", "$fireCommandActivationEvent") => {
            lifecycle::handle_fire_command_activation(&req, cx)
        }
        (
            "MainThreadCommands",
            "$registerCommand" | "$unregisterCommand" | "$executeCommand" | "$getCommands",
        ) => commands::handle(&req, wb, window, cx),
        (
            "MainThreadStorage",
            "$initializeExtensionStorage" | "$setValue" | "$registerExtensionStorageKeysToSync",
        ) => storage::handle(&req, wb, cx),
        (
            "MainThreadOutputService",
            "$register" | "$update" | "$reveal" | "$close" | "$dispose",
        ) => output::handle(&req, wb, cx),
        (
            "MainThreadTextEditors",
            "$registerTextEditorDecorationType"
            | "$removeTextEditorDecorationType"
            | "$trySetDecorations"
            | "$trySetDecorationsFast",
        ) => decorations::handle(&req, wb, cx),
        (
            "MainThreadTextEditors",
            "$tryApplyEdits"
            | "$trySetSelections"
            | "$tryRevealRange"
            | "$trySetOptions"
            | "$tryShowTextDocument"
            | "$tryShowEditor"
            | "$tryHideEditor"
            | "$tryInsertSnippet",
        ) => documents::handle_text_editors(&req, wb, window, cx),
        ("MainThreadBulkEdits", "$tryApplyWorkspaceEdit") => {
            documents::handle_bulk_edits(&req, wb, cx)
        }
        (
            "MainThreadDocuments",
            "$trySaveDocument" | "$tryOpenDocument" | "$tryCreateDocument",
        ) => documents::handle_documents(&req, wb, cx),
        (
            "MainThreadConfiguration",
            "$updateConfigurationOption" | "$removeConfigurationOption",
        ) => configuration::handle(&req, wb, window, cx),
        ("MainThreadDiagnostics", "$changeMany" | "$clear") => diagnostics::handle(&req, wb, cx),
        (
            "MainThreadLanguageFeatures",
            "$registerHoverProvider"
            | "$registerCodeActionSupport"
            | "$registerDocumentSemanticTokensProvider"
            | "$registerDocumentRangeSemanticTokensProvider"
            | "$emitDocumentSemanticTokensEvent"
            | "$emitDocumentRangeSemanticTokensEvent"
            | "$registerCompletionsProvider"
            | "$registerSignatureHelpProvider"
            | "$registerDefinitionSupport"
            | "$registerImplementationSupport"
            | "$registerReferenceSupport"
            | "$registerRenameSupport"
            | "$registerDocumentFormattingSupport"
            | "$registerRangeFormattingSupport"
            | "$registerDocumentHighlightProvider"
            | "$registerMultiDocumentHighlightProvider"
            | "$unregister",
        ) => languages::handle_language_features(&req, cx),
        (
            "MainThreadLanguages",
            "$changeLanguage" | "$tokensAtPosition",
        ) => languages::handle_languages(&req, wb, cx),
        ("MainThreadStatusBar", "$setEntry" | "$disposeEntry") => {
            status::handle_status_bar(&req, cx)
        }
        ("MainThreadLanguages", "$setLanguageStatus" | "$removeLanguageStatus") => {
            status::handle_language_status(&req, cx)
        }
        ("MainThreadMessageService", "$showMessage") => messages::handle(&req, wb, window, cx),
        (
            "MainThreadQuickOpen",
            "$show" | "$setItems" | "$setError" | "$input" | "$createOrUpdate" | "$dispose",
        ) => quick_open::handle(&req, wb, window, cx),
        _ => {
            let msg = format!("not implemented: {}.{}", req.actor, req.method);
            output::append_exthost(cx, &msg);
            Routed::Now(Err(msg))
        }
    }
}
