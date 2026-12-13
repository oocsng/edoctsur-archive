//! Lifecycle MainThread actors: Window, ExtensionService, Console, Errors, Logger, Telemetry, FileSystem, Commands activation.

use edoctsur_exthost::host::{Reply, Request};
use gpui::{App, Window};
use serde_json::{Value, json};

use crate::exthost::{Activation, ExtHostGlobal};
use crate::exthost::output::append_exthost;
use crate::exthost::router::Routed;

pub fn window_get_initial_state(window: &Window) -> Routed {
    Routed::Now(Ok(Reply::Json(json!({
        "isFocused": window.is_window_active(),
        "isActive": true,
    }))))
}

pub fn handle_logger(req: &Request, cx: &mut App) -> Routed {
    if req.method == "$log"
        && let Some(entries) = req.args.get(1).and_then(Value::as_array)
    {
        for entry in entries {
            if let Some(arr) = entry.as_array()
                && let Some(msg) = arr.get(1).and_then(Value::as_str)
            {
                append_exthost(cx, msg);
            }
        }
    }
    Routed::Now(Ok(Reply::Empty))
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
