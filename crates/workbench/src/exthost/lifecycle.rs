//! Lifecycle MainThread actors: Window, ExtensionService, Console, Errors, Logger, Telemetry, FileSystem, Commands activation.

use edoctsur_exthost::host::{Reply, Request};
use edoctsur_exthost::uri::uri_path;
use gpui::{App, Window};
use serde_json::{Value, json};

use crate::exthost::{Activation, ExtHostGlobal};
use crate::exthost::output::{
    EXTENSION_HOST_CHANNEL, LOG_LEVEL_INFO, Logger, OutputChannelsGlobal, append_exthost,
};
use crate::exthost::router::Routed;
use crate::output_view::{default_log_level, set_log_level};

pub fn window_get_initial_state(window: &Window) -> Routed {
    Routed::Now(Ok(Reply::Json(json!({
        "isFocused": window.is_window_active(),
        "isActive": true,
    }))))
}

/// Code-OSS `mainThreadLogService.ts`.
pub fn handle_logger(req: &Request, cx: &mut App) -> Routed {
    let Some(channels) = cx.try_global::<OutputChannelsGlobal>().map(|g| g.0.clone()) else {
        return Routed::Now(Ok(Reply::Empty));
    };
    let first = req.args.first().unwrap_or(&Value::Null);
    let second = req.args.get(1).unwrap_or(&Value::Null);
    let logger = match req.method.as_str() {
        "$registerLogger" => logger_dto(first.get("resource"), first),
        "$createLogger" => logger_dto(Some(first), second),
        _ => None,
    };
    // "Set As Default" levels apply as the logger appears.
    let default = logger.as_ref().and_then(|l| {
        let level = default_log_level(l.extension_id.as_deref().unwrap_or_default())?;
        (level != l.level).then(|| (l.path.clone(), level))
    });
    let ext_ctx = cx
        .try_global::<ExtHostGlobal>()
        .map(|g| g.0.read(cx).commands().context().clone());
    channels.update(cx, |channels, cx| {
        if let Some(ctx) = ext_ctx.as_ref() {
            channels.sync_when(ctx);
        }
        if let Some(logger) = logger {
            channels.register_logger(logger);
            return cx.notify();
        }
        match (req.method.as_str(), uri_path(first)) {
            ("$deregisterLogger", Some(path)) => channels.deregister_logger(&path),
            ("$setVisibility", Some(path)) => channels.set_visibility(&path, second.as_bool() == Some(true)),
            ("$log", path) => {
                let messages: Vec<(u64, &str)> = second
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| Some((e.get(0)?.as_u64()?, e.get(1)?.as_str()?)))
                    .collect();
                if !path.is_some_and(|p| channels.log(&p, &messages)) {
                    for (_, message) in messages {
                        channels.append(EXTENSION_HOST_CHANNEL, message);
                    }
                }
            }
            _ => {}
        }
        cx.notify();
    });
    if let Some((path, level)) = default {
        set_log_level(&path, level, cx);
    }
    Routed::Now(Ok(Reply::Empty))
}

/// An `ILoggerResource` (or `ILoggerOptions`) for the file at `resource`.
fn logger_dto(resource: Option<&Value>, dto: &Value) -> Option<Logger> {
    let path = uri_path(resource?)?;
    let text = |key: &str| dto.get(key).and_then(Value::as_str).map(str::to_owned);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    Some(Logger {
        id: text("id").unwrap_or_else(|| path.to_string_lossy().into_owned()),
        name: text("name").unwrap_or_else(|| text("id").unwrap_or(stem)),
        hidden: dto["hidden"].as_bool() == Some(true),
        when: text("when"),
        donot_use_formatters: dto["donotUseFormatters"].as_bool() == Some(true),
        extension_id: text("extensionId"),
        group: dto["group"]["id"].as_str().map(|id| (id.to_owned(), dto["group"]["name"].as_str().unwrap_or(id).to_owned())),
        level: dto["logLevel"].as_u64().unwrap_or(LOG_LEVEL_INFO),
        path,
    })
}

pub fn handle_extension_service(req: &Request, cx: &mut App) -> Routed {
    match req.method.as_str() {
        "$onWillActivateExtension" => {
            let id = extract_ext_id(req.args.first());
            if let Some(g) = cx.try_global::<ExtHostGlobal>() {
                let svc = g.0.clone();
                svc.update(cx, |s, _| s.mark_activated(&id));
            }
            Routed::Now(Ok(Reply::Empty))
        }
        // `[id, codeLoadingTime, activateCallTime, activateResolvedTime, activationReason]`
        "$onDidActivateExtension" => {
            let id = extract_ext_id(req.args.first());
            let number = |i: usize| req.args.get(i).and_then(Value::as_f64).unwrap_or(0.0).round() as u64;
            let reason = req.args.get(4).cloned().unwrap_or_default();
            let activation = Activation {
                load: number(1),
                call: number(2),
                startup: reason["startup"] == true,
                event: reason["activationEvent"].as_str().unwrap_or_default().to_string(),
                by: extract_ext_id(reason.get("extensionId")),
            };
            if let Some(svc) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
                svc.update(cx, |s, _| s.set_activation(&id, activation));
                cx.refresh_windows();
            }
            Routed::Now(Ok(Reply::Empty))
        }
        "$setPerformanceMarks" => Routed::Now(Ok(Reply::Empty)),
        "$onExtensionActivationError" => {
            let id = extract_ext_id(req.args.first());
            let message = extract_error_message(req.args.get(1));
            append_exthost(cx, &format!("Activating extension '{id}' failed: {message}"));
            Routed::Now(Ok(Reply::Empty))
        }
        "$onExtensionRuntimeError" => {
            let id = extract_ext_id(req.args.first());
            let message = extract_error_message(req.args.get(1));
            append_exthost(cx, &format!("[{id}] {message}"));
            if let Some(svc) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
                svc.update(cx, |s, _| s.add_runtime_error(&id, message));
            }
            Routed::Now(Ok(Reply::Empty))
        }
        _ => {
            let msg = format!("not implemented: {}.{}", req.actor, req.method);
            append_exthost(cx, &msg);
            Routed::Now(Err(msg))
        }
    }
}

pub fn handle_console(req: &Request, cx: &mut App) -> Routed {
    if let Some(entry) = req.args.first() {
        let line = format_console_entry(entry);
        if !line.is_empty() {
            append_exthost(cx, &line);
        }
    }
    Routed::Now(Ok(Reply::Empty))
}

pub fn handle_errors(req: &Request, cx: &mut App) -> Routed {
    let msg = extract_error_message(req.args.first());
    if !msg.is_empty() {
        append_exthost(cx, &format!("Unexpected error: {msg}"));
    }
    Routed::Now(Ok(Reply::Empty))
}

pub fn handle_fire_command_activation(req: &Request, cx: &mut App) -> Routed {
    if let Some(cmd_id) = req.args.first().and_then(Value::as_str)
        && !cmd_id.is_empty()
        && let Some(g) = cx.try_global::<ExtHostGlobal>()
    {
        let svc = g.0.clone();
        let event = format!("onCommand:{cmd_id}");
        svc.update(cx, |s, cx| s.fire(&event, cx));
    }
    Routed::Now(Ok(Reply::Empty))
}

fn extract_ext_id(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(map)) => map
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned(),
        _ => "unknown".to_owned(),
    }
}

fn extract_error_message(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(map)) => map
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| Value::Object(map.clone()).to_string()),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn format_console_entry(entry: &Value) -> String {
    let Some(obj) = entry.as_object() else {
        return entry.to_string();
    };
    let severity = obj.get("severity").and_then(Value::as_str).unwrap_or("log");
    let raw_args = obj
        .get("arguments")
        .and_then(Value::as_str)
        .unwrap_or("");
    let formatted = match serde_json::from_str::<Vec<Value>>(raw_args) {
        Ok(vals) => vals
            .into_iter()
            .map(|v| match v {
                Value::String(s) => s,
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Err(_) => raw_args.to_owned(),
    };
    if formatted.is_empty() {
        String::new()
    } else {
        format!("[{severity}] {formatted}")
    }
}
