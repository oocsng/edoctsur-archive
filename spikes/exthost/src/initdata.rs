//! Builds the IExtensionHostInitData JSON the renderer sends after the Ready message.
use crate::uri::file_uri;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::Path;

/// Reads the extension's package.json and wraps it as an IExtensionDescription.
fn describe(ext_dir: &Path) -> Result<(String, Value, Vec<Value>)> {
    let text = std::fs::read_to_string(ext_dir.join("package.json")).context("read extension package.json")?;
    let mut desc: Value = serde_json::from_str(&text)?;
    let field = |k: &str| desc[k].as_str().map(str::to_owned);
    let id = format!(
        "{}.{}",
        field("publisher").context("package.json has no publisher")?,
        field("name").context("package.json has no name")?
    );
    let events = desc["activationEvents"].as_array().cloned().unwrap_or_default();
    desc["identifier"] = json!({ "value": id, "_lower": id.to_lowercase() });
    desc["extensionLocation"] = file_uri(ext_dir);
    desc["isBuiltin"] = json!(false);
    desc["isUserBuiltin"] = json!(false);
    desc["isUnderDevelopment"] = json!(false);
    desc["targetPlatform"] = json!("undefined");
    desc["preRelease"] = json!(false);
    Ok((id, desc, events))
}

pub fn build(ext_dir: &Path, storage_root: &Path, logs: &Path) -> Result<Value> {
    let (id, desc, events) = describe(ext_dir)?;
    Ok(json!({
        "version": "1.143.1",
        "parentPid": std::process::id(),
        "autoStart": true,
        "uiKind": 1,
        "logLevel": 2,
        "loggers": [],
        "logsLocation": file_uri(logs),
        "environment": {
            "appName": "edoctsur",
            "appHost": "desktop",
            "appLanguage": "en",
            "appUriScheme": "edoctsur",
            "isExtensionDevelopmentDebug": false,
            "isExtensionTelemetryLoggingOnly": false,
            "globalStorageHome": file_uri(&storage_root.join("global")),
            "workspaceStorageHome": file_uri(&storage_root.join("workspace")),
        },
        "workspace": null,
        "remote": { "isRemote": false, "authority": null, "connectionData": null },
        "consoleForward": { "includeStack": false, "logNative": false },
        "telemetryInfo": {
            "sessionId": "spike", "machineId": "spike", "sqmId": "spike",
            "devDeviceId": "spike", "firstSessionDate": "spike",
        },
        "extensions": {
            "versionId": 1,
            "allExtensions": [desc],
            "activationEvents": { id.clone(): events },
            "myExtensions": [{ "value": id, "_lower": id.to_lowercase() }],
        },
    }))
}
