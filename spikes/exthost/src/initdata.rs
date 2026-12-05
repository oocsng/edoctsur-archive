//! Builds the IExtensionHostInitData JSON the renderer sends after the Ready message.
use crate::uri::file_uri;
use anyhow::Result;
use serde_json::{json, Value};
use std::path::Path;

pub fn build(_ext_dir: &Path, storage_root: &Path, logs: &Path) -> Result<Value> {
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
            "allExtensions": [],
            "activationEvents": {},
            "myExtensions": [],
        },
    }))
}
