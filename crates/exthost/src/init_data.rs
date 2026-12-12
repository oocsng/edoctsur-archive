//! Builds the `IExtensionHostInitData` and `IWorkspaceData` payloads sent to Code-OSS.

use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::activation::activation_events;
use crate::uri::file_uri;

#[derive(Debug, Clone)]
pub struct ExtDesc {
    pub id: String,
    pub dir: PathBuf,
    pub manifest: Value,
    pub builtin: bool,
}

#[derive(Debug, Clone)]
pub struct WorkspaceDesc {
    pub id: String,
    pub name: String,
    pub folder: PathBuf,
}

#[derive(Debug, Clone)]
pub struct InitParams {
    pub extensions: Vec<ExtDesc>,
    pub workspace: Option<WorkspaceDesc>,
    pub global_storage: PathBuf,
    pub workspace_storage: Option<PathBuf>,
    pub logs: PathBuf,
    pub parent_pid: u32,
}

/// `ExtensionIdentifier`.
fn identifier(id: &str) -> Value {
    json!({ "value": id, "_lower": id.to_lowercase() })
}

/// The identifier and `IExtensionDescription` of `ext`.
fn description(ext: &ExtDesc) -> (Value, Value) {
    let identifier = identifier(&ext.id);
    let mut desc = match ext.manifest.clone() {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    desc.insert("identifier".into(), identifier.clone());
    desc.insert("extensionLocation".into(), file_uri(&ext.dir));
    desc.insert("isBuiltin".into(), json!(ext.builtin));
    desc.insert("isUserBuiltin".into(), json!(false));
    desc.insert("isUnderDevelopment".into(), json!(false));
    desc.insert("targetPlatform".into(), json!("undefined"));
    desc.insert("preRelease".into(), json!(false));
    (identifier, Value::Object(desc))
}

/// Code-OSS `IExtensionDescriptionDelta`, the argument of `$deltaExtensions`. `version_id` counts up
/// from the 1 of `init_data`.
pub fn extensions_delta(version_id: u64, added: &[ExtDesc], removed: &[String]) -> Value {
    let to_remove: Vec<Value> = removed.iter().map(|id| identifier(id)).collect();
    let (ids, descriptions): (Vec<Value>, Vec<Value>) = added.iter().map(description).unzip();
    let events: Map<String, Value> = added
        .iter()
        .map(|e| (e.id.clone(), json!(activation_events(&e.manifest))))
        .collect();
    json!({
        "versionId": version_id,
        "toRemove": to_remove.clone(),
        "toAdd": descriptions,
        "addActivationEvents": events,
        "myToRemove": to_remove,
        "myToAdd": ids,
    })
}

/// Builds the `IWorkspaceData` payload for `init_data` and `ExtHostWorkspace.$initializeWorkspace`.
pub fn workspace_dto(w: &WorkspaceDesc) -> Value {
    json!({
        "id": w.id,
        "name": w.name,
        "folders": [{
            "uri": file_uri(&w.folder),
            "name": w.name,
            "index": 0,
        }],
    })
}

/// Builds `IExtensionHostInitData` JSON sent after the extension host's `Ready` message.
pub fn init_data(p: &InitParams) -> Value {
    let mut all_extensions = Vec::with_capacity(p.extensions.len());
    let mut activation_map = Map::with_capacity(p.extensions.len());
    let mut my_extensions = Vec::with_capacity(p.extensions.len());

    for ext in &p.extensions {
        let (identifier, desc) = description(ext);
        all_extensions.push(desc);
        activation_map.insert(ext.id.clone(), json!(activation_events(&ext.manifest)));
        my_extensions.push(identifier);
    }

    let workspace_storage = p
        .workspace_storage
        .as_deref()
        .unwrap_or(&p.global_storage);

    json!({
        "version": edoctsur_extensions::CODE_OSS_VERSION,
        "parentPid": p.parent_pid,
        "autoStart": true,
        "uiKind": 1,
        "logLevel": 2,
        "loggers": [],
        "logsLocation": file_uri(&p.logs),
        "environment": {
            "appName": "edoctsur",
            "appHost": "desktop",
            "appLanguage": "en",
            "appUriScheme": "edoctsur",
            "isExtensionDevelopmentDebug": false,
            "isExtensionTelemetryLoggingOnly": false,
            "globalStorageHome": file_uri(&p.global_storage),
            "workspaceStorageHome": file_uri(workspace_storage),
        },
        "workspace": p.workspace.as_ref().map(workspace_dto),
        "remote": { "isRemote": false, "authority": null, "connectionData": null },
        "consoleForward": { "includeStack": false, "logNative": false },
        "telemetryInfo": {
            "sessionId": "edoctsur",
            "machineId": "edoctsur",
            "sqmId": "edoctsur",
            "devDeviceId": "edoctsur",
            "firstSessionDate": "",
        },
        "extensions": {
            "versionId": 1,
            "allExtensions": all_extensions,
            "activationEvents": activation_map,
            "myExtensions": my_extensions,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_delta_has_code_oss_fields() {
        let added = ExtDesc {
            id: "acme.new".into(),
            dir: PathBuf::from("C:/fixture/new"),
            manifest: json!({"name": "new", "publisher": "acme", "activationEvents": ["onStartupFinished"]}),
            builtin: false,
        };
        let delta = extensions_delta(2, &[added], &["Acme.Old".to_string()]);
        assert_eq!(delta["versionId"], 2);
        let old = json!({"value": "Acme.Old", "_lower": "acme.old"});
        assert_eq!(delta["toRemove"], json!([old]));
        assert_eq!(delta["myToRemove"], delta["toRemove"]);
        assert_eq!(delta["toAdd"][0]["identifier"]["value"], "acme.new");
        assert_eq!(delta["myToAdd"][0]["_lower"], "acme.new");
        assert_eq!(delta["addActivationEvents"]["acme.new"], json!(["onStartupFinished"]));
    }

    #[test]
    fn init_data_has_spike_fields() {
        let params = InitParams {
            extensions: vec![ExtDesc {
                id: "Acme.SampleExt".into(),
                dir: PathBuf::from("C:/fixture/my ext/sample"),
                manifest: json!({
                    "name": "sample",
                    "publisher": "Acme",
                    "version": "1.0.0",
                    "main": "./out/ext.js",
                    "activationEvents": ["onStartupFinished"]
                }),
                builtin: false,
            }],
            workspace: Some(WorkspaceDesc {
                id: "ws1".into(),
                name: "demo".into(),
                folder: PathBuf::from("C:/fixture/demo folder"),
            }),
            global_storage: PathBuf::from("C:/fixture/globalStorage"),
            workspace_storage: Some(PathBuf::from("C:/fixture/workspaceStorage/ws1")),
            logs: PathBuf::from("C:/fixture/logs/exthost"),
            parent_pid: 4242,
        };

        let v = init_data(&params);
        assert_eq!(v["autoStart"], true);
        assert!(v.get("commit").is_none());
        assert_eq!(v["parentPid"], 4242);
        assert_eq!(v["environment"]["appName"], "edoctsur");
        assert_eq!(
            v["extensions"]["allExtensions"][0]["identifier"]["_lower"],
            "acme.sampleext"
        );
        let loc = &v["extensions"]["allExtensions"][0]["extensionLocation"];
        assert_eq!(loc["scheme"], "file");
        assert_eq!(loc["path"], "/c:/fixture/my ext/sample");
        assert!(
            loc["external"]
                .as_str()
                .unwrap()
                .contains("%20")
        );
        assert_eq!(v["workspace"]["id"], "ws1");
        assert_eq!(v["workspace"]["folders"][0]["index"], 0);
    }
}
