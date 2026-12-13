//! Persistent key-value storage for `MainThreadStorage`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use edoctsur_exthost::host::{Reply, Request};
use gpui::Context;
use serde_json::{Map, Value};

use crate::app::Workbench;
use crate::exthost::ExtHostGlobal;
use crate::exthost::router::Routed;

const WRITE_DEBOUNCE: Duration = Duration::from_millis(500);

pub struct ExtensionStorage {
    global_path: PathBuf,
    workspace_path: Option<PathBuf>,
    global: Map<String, Value>,
    workspace: Map<String, Value>,
    global_dirty: bool,
    workspace_dirty: bool,
    flush_task: Option<gpui::Task<()>>,
}

impl ExtensionStorage {
    pub fn new(global_dir: PathBuf, workspace_dir: Option<PathBuf>) -> Self {
        let global_path = global_dir.join("state.json");
        let workspace_path = workspace_dir.map(|d| d.join("state.json"));
        let global = load_state_map(&global_path);
        let workspace = workspace_path
            .as_deref()
            .map(load_state_map)
            .unwrap_or_default();
        Self {
            global_path,
            workspace_path,
            global,
            workspace,
            global_dirty: false,
            workspace_dirty: false,
            flush_task: None,
        }
    }

    pub fn set_workspace_dir(&mut self, workspace_dir: Option<PathBuf>) {
        self.flush_now();
        self.workspace_path = workspace_dir.map(|d| d.join("state.json"));
        self.workspace = self
            .workspace_path
            .as_deref()
            .map(load_state_map)
            .unwrap_or_default();
        self.workspace_dirty = false;
    }

    /// Returns the JSON-serialized string for `extension_id`, matching Code-OSS `getExtensionStateRaw`.
    pub fn initialize(&self, shared: bool, extension_id: &str) -> Option<String> {
        let map = if shared { &self.global } else { &self.workspace };
        map.get(extension_id)
            .and_then(|v| serde_json::to_string(v).ok())
    }

    pub fn set_value(&mut self, shared: bool, key: String, value: Value) {
        if shared {
            self.global.insert(key, value);
            self.global_dirty = true;
        } else {
            self.workspace.insert(key, value);
            self.workspace_dirty = true;
        }
    }

    pub fn remove_value(&mut self, shared: bool, key: &str) {
        if shared {
            self.global_dirty |= self.global.remove(key).is_some();
        } else {
            self.workspace_dirty |= self.workspace.remove(key).is_some();
        }
    }

    pub fn schedule_flush(&mut self, cx: &mut Context<super::ExtHostService>) {
        self.flush_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WRITE_DEBOUNCE).await;
            let _ = this.update(cx, |svc, _| {
                svc.storage_mut().flush_now();
            });
        }));
    }

    pub fn flush_now(&mut self) {
        self.flush_task = None;
        if self.global_dirty && write_state_atomic(&self.global_path, &self.global).is_ok() {
            self.global_dirty = false;
        }
        if self.workspace_dirty {
            if let Some(ref path) = self.workspace_path {
                if write_state_atomic(path, &self.workspace).is_ok() {
                    self.workspace_dirty = false;
                }
            } else {
                self.workspace_dirty = false;
            }
        }
    }
}

fn load_state_map(path: &Path) -> Map<String, Value> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn write_state_atomic(path: &Path, map: &Map<String, Value>) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec(map)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    fs::write(&tmp, &bytes)?;
    fs::rename(&tmp, path)
}

/// Handles `MainThreadStorage.*` requests.
pub fn handle(req: &Request, _wb: &mut Workbench, cx: &mut Context<Workbench>) -> Routed {
    let Some(g) = cx.try_global::<ExtHostGlobal>() else {
        return Routed::Now(Ok(Reply::Empty));
    };
    let svc = g.0.clone();

    match req.method.as_str() {
        "$initializeExtensionStorage" => {
            let shared = req.args.first().and_then(Value::as_bool).unwrap_or(false);
            let ext_id = req.args.get(1).and_then(Value::as_str).unwrap_or("");
            let raw = svc.read(cx).storage().initialize(shared, ext_id);
            match raw {
                Some(s) => Routed::Now(Ok(Reply::Json(Value::String(s)))),
                None => Routed::Now(Ok(Reply::Empty)),
            }
        }
        "$setValue" => {
            let shared = req.args.first().and_then(Value::as_bool).unwrap_or(false);
            let key = req
                .args
                .get(1)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let value = req.args.get(2).cloned().unwrap_or(Value::Null);
            svc.update(cx, |s, cx| {
                s.storage_mut().set_value(shared, key, value);
                s.schedule_storage_flush(cx);
            });
            Routed::Now(Ok(Reply::Empty))
        }
        "$registerExtensionStorageKeysToSync" => Routed::Now(Ok(Reply::Empty)),
        _ => {
            let msg = format!("not implemented: {}.{}", req.actor, req.method);
            super::output::append_exthost(cx, &msg);
            Routed::Now(Err(msg))
        }
    }
}
