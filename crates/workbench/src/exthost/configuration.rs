//! Extension host configuration model, diffing, and `MainThreadConfiguration` RPC actor.

use std::collections::BTreeMap;
use std::path::Path;

use edoctsur_exthost::host::{Reply, Request};
use edoctsur_exthost::uri::file_uri;
use edoctsur_extensions::Contributions;
use gpui::{Context, Window};
use serde_json::{Map, Value, json};

use crate::app::{UserFile, UserSettingsJson, Workbench};
use crate::exthost::ExtHostGlobal;
use crate::exthost::router::Routed;
use crate::json_edit::{Seg, detect_format, set_property};
use crate::settings::parse_settings_json;

// Code-OSS `ConfigurationTarget` enum values (`platform/configuration/common/configuration.ts`).
pub const TARGET_APPLICATION: u64 = 1;
pub const TARGET_USER: u64 = 2;
pub const TARGET_USER_LOCAL: u64 = 3;
pub const TARGET_USER_REMOTE: u64 = 4;
pub const TARGET_WORKSPACE: u64 = 5;
pub const TARGET_WORKSPACE_FOLDER: u64 = 6;
pub const TARGET_DEFAULT: u64 = 7;
pub const TARGET_MEMORY: u64 = 8;

// Code-OSS `ConfigurationScope` enum values (`platform/configuration/common/configurationRegistry.ts`).
const SCOPE_APPLICATION: u8 = 1;
const SCOPE_MACHINE: u8 = 2;
const SCOPE_WINDOW: u8 = 4;
const SCOPE_RESOURCE: u8 = 5;
const SCOPE_LANGUAGE_OVERRIDABLE: u8 = 6;
const SCOPE_MACHINE_OVERRIDABLE: u8 = 7;

fn parse_scope(scope: Option<&str>) -> u8 {
    match scope {
        Some("application") => SCOPE_APPLICATION,
        Some("machine") => SCOPE_MACHINE,
        Some("resource") => SCOPE_RESOURCE,
        Some("language-overridable") => SCOPE_LANGUAGE_OVERRIDABLE,
        Some("machine-overridable") => SCOPE_MACHINE_OVERRIDABLE,
        _ => SCOPE_WINDOW,
    }
}

/// Default value for a JSON schema `type` when no explicit `default` is declared
/// (Code-OSS `configurationRegistry.ts:getDefaultValue`).
pub(crate) fn default_for_type(ty: Option<&Value>) -> Value {
    let name = match ty {
        Some(Value::String(s)) => Some(s.as_str()),
        Some(Value::Array(arr)) => arr.first().and_then(Value::as_str),
        _ => None,
    };
    match name {
        Some("boolean") => Value::Bool(false),
        Some("integer" | "number") => json!(0),
        Some("string") => Value::String(String::new()),
        Some("array") => Value::Array(Vec::new()),
        Some("object") => Value::Object(Map::new()),
        _ => Value::Null,
    }
}

/// Parses `[lang]` or `[lang1][lang2]` override keys into deduplicated identifiers.
fn override_identifiers(key: &str) -> Option<Vec<String>> {
    if !key.starts_with('[') || !key.ends_with(']') {
        return None;
    }
    let mut ids = Vec::new();
    let mut rest = key;
    while !rest.is_empty() {
        let after_open = rest.strip_prefix('[')?;
        let close = after_open.find(']')?;
        let inner = after_open[..close].trim();
        if !inner.is_empty() && !ids.iter().any(|existing: &String| existing == inner) {
            ids.push(inner.to_owned());
        }
        rest = &after_open[close + 1..];
    }
    (!ids.is_empty()).then_some(ids)
}

/// Inserts a dotted key (e.g. `errorLens.enabled`) into a nested JSON object tree.
fn add_to_value_tree(root: &mut Map<String, Value>, key: &str, value: Value) {
    let mut parts = key.split('.').peekable();
    let mut curr = root;
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            curr.insert(part.to_owned(), value);
            return;
        }
        let entry = curr
            .entry(part.to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        let Some(next) = entry.as_object_mut() else {
            return;
        };
        curr = next;
    }
}

/// Looks up a dotted key inside a nested JSON object tree.
fn lookup_in_tree<'a>(root: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    let mut curr: &Value = root.get(key.split('.').next()?)?;
    for part in key.split('.').skip(1) {
        curr = curr.as_object()?.get(part)?;
    }
    Some(curr)
}

#[derive(Default)]
struct ModelBuilder {
    contents: Map<String, Value>,
    keys: Vec<String>,
    overrides: Vec<OverrideBuilder>,
}

struct OverrideBuilder {
    identifiers: Vec<String>,
    keys: Vec<String>,
    contents: Map<String, Value>,
}

impl ModelBuilder {
    fn set_entry(&mut self, key: &str, value: Value) {
        if let Some(ids) = override_identifiers(key) {
            if let Some(obj) = value.as_object() {
                self.merge_override(ids, obj);
            }
            return;
        }
        add_to_value_tree(&mut self.contents, key, value);
        if !self.keys.iter().any(|k| k == key) {
            self.keys.push(key.to_owned());
        }
    }

    fn merge_override(&mut self, ids: Vec<String>, obj: &Map<String, Value>) {
        let entry = if let Some(existing) = self
            .overrides
            .iter_mut()
            .find(|o| o.identifiers == ids)
        {
            existing
        } else {
            self.overrides.push(OverrideBuilder {
                identifiers: ids,
                keys: Vec::new(),
                contents: Map::new(),
            });
            self.overrides.last_mut().expect("just pushed")
        };
        for (k, v) in obj {
            add_to_value_tree(&mut entry.contents, k, v.clone());
            if !entry.keys.iter().any(|existing| existing == k) {
                entry.keys.push(k.clone());
            }
        }
    }

    fn finish(self) -> Value {
        let overrides: Vec<Value> = self
            .overrides
            .into_iter()
            .map(|o| {
                json!({
                    "keys": o.keys,
                    "contents": Value::Object(o.contents),
                    "identifiers": o.identifiers,
                })
            })
            .collect();
        json!({
            "contents": Value::Object(self.contents),
            "keys": self.keys,
            "overrides": overrides,
        })
    }
}

fn empty_model() -> Value {
    json!({
        "contents": {},
        "keys": [],
        "overrides": [],
    })
}

fn model_from_json(val: &Value) -> Value {
    let mut builder = ModelBuilder::default();
    if let Some(obj) = val.as_object() {
        for (k, v) in obj {
            builder.set_entry(k, v.clone());
        }
    }
    builder.finish()
}

/// Builds Code-OSS `IConfigurationInitData` for `ExtHostConfiguration.$initializeConfiguration`
/// and `$acceptConfigurationChanged`.
pub fn init_data(
    contribs: &Contributions,
    user: &Value,
    workspace: Option<&Value>,
    folder: Option<&Path>,
) -> Value {
    init_data_with_policy(contribs, user, workspace, folder, None)
}

/// Builds Code-OSS `IConfigurationInitData` with an optional policy layer.
pub fn init_data_with_policy(
    contribs: &Contributions,
    user: &Value,
    workspace: Option<&Value>,
    folder: Option<&Path>,
    policy: Option<&Value>,
) -> Value {
    let mut defaults = ModelBuilder::default();
    for sdef in &crate::settings_schema::schema().settings {
        defaults.set_entry(&sdef.key, sdef.default.clone());
    }

    let mut scopes: Vec<Value> = Vec::new();
    for cfg in &contribs.configuration {
        for (key, prop) in &cfg.properties {
            let default_val = prop
                .get("default")
                .cloned()
                .unwrap_or_else(|| default_for_type(prop.get("type")));
            defaults.set_entry(key, default_val);
            let scope_num = parse_scope(prop.get("scope").and_then(Value::as_str));
            scopes.push(json!([key, scope_num]));
        }
    }

    for (key, val) in &contribs.configuration_defaults {
        defaults.set_entry(key, val.clone());
    }

    let ws_model = workspace.map(model_from_json).unwrap_or_else(empty_model);
    let folders = folder
        .map(|f| vec![json!([file_uri(f), ws_model.clone()])])
        .unwrap_or_default();

    json!({
        "defaults": defaults.finish(),
        "policy": policy.map(model_from_json).unwrap_or_else(empty_model),
        "application": empty_model(),
        "userLocal": model_from_json(user),
        "userRemote": empty_model(),
        "workspace": ws_model,
        "folders": folders,
        "configurationScopes": scopes,
    })
}

fn is_config_data(v: &Value) -> bool {
    v.get("defaults").and_then(Value::as_object).is_some()
        && v.get("userLocal").and_then(Value::as_object).is_some()
        && v.get("workspace").and_then(Value::as_object).is_some()
}

fn model_keys(model: &Value) -> Vec<String> {
    model
        .get("keys")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn model_override_map(model: &Value) -> BTreeMap<String, (Vec<String>, Map<String, Value>)> {
    let mut out: BTreeMap<String, (Vec<String>, Map<String, Value>)> = BTreeMap::new();
    let Some(overrides) = model.get("overrides").and_then(Value::as_array) else {
        return out;
    };
    for ov in overrides {
        let Some(ids) = ov.get("identifiers").and_then(Value::as_array) else {
            continue;
        };
        let keys = model_keys(ov);
        let contents = ov
            .get("contents")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for id in ids.iter().filter_map(Value::as_str) {
            let entry = out
                .entry(id.to_owned())
                .or_insert_with(|| (Vec::new(), Map::new()));
            for k in &keys {
                if !entry.0.contains(k) {
                    entry.0.push(k.clone());
                }
                if let Some(v) = lookup_in_tree(&contents, k) {
                    add_to_value_tree(&mut entry.1, k, v.clone());
                }
            }
        }
    }
    out
}

fn diff_contents(
    old_keys: &[String],
    old_contents: &Map<String, Value>,
    new_keys: &[String],
    new_contents: &Map<String, Value>,
) -> Vec<String> {
    let mut changed = Vec::new();
    for k in new_keys {
        if !old_keys.contains(k) && !changed.contains(k) {
            changed.push(k.clone());
        }
    }
    for k in old_keys {
        if !new_keys.contains(k) {
            if !changed.contains(k) {
                changed.push(k.clone());
            }
        } else if lookup_in_tree(old_contents, k) != lookup_in_tree(new_contents, k)
            && !changed.contains(k)
        {
            changed.push(k.clone());
        }
    }
    changed
}

fn compare_models(
    old_model: &Value,
    new_model: &Value,
    keys_out: &mut Vec<String>,
    overrides_out: &mut BTreeMap<String, Vec<String>>,
) {
    let empty = Map::new();
    let old_keys = model_keys(old_model);
    let new_keys = model_keys(new_model);
    let old_contents = old_model
        .get("contents")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let new_contents = new_model
        .get("contents")
        .and_then(Value::as_object)
        .unwrap_or(&empty);

    for k in diff_contents(&old_keys, old_contents, &new_keys, new_contents) {
        if !keys_out.contains(&k) {
            keys_out.push(k);
        }
    }

    let old_ov = model_override_map(old_model);
    let new_ov = model_override_map(new_model);

    for (id, (n_keys, _)) in &new_ov {
        if !old_ov.contains_key(id) && !n_keys.is_empty() {
            let slot = overrides_out.entry(id.clone()).or_default();
            for k in n_keys {
                if !slot.contains(k) {
                    slot.push(k.clone());
                }
            }
        }
    }
    for (id, (o_keys, o_contents)) in &old_ov {
        if let Some((n_keys, n_contents)) = new_ov.get(id) {
            let diff = diff_contents(o_keys, o_contents, n_keys, n_contents);
            if !diff.is_empty() {
                let slot = overrides_out.entry(id.clone()).or_default();
                for k in diff {
                    if !slot.contains(&k) {
                        slot.push(k);
                    }
                }
            }
        } else if !o_keys.is_empty() {
            let slot = overrides_out.entry(id.clone()).or_default();
            for k in o_keys {
                if !slot.contains(k) {
                    slot.push(k.clone());
                }
            }
        }
    }
}

/// Computes Code-OSS `IConfigurationChange` (`{ keys, overrides }`) between `old` and `new`.
/// Accepts either two `IConfigurationInitData` objects or two flat settings JSON objects.
pub fn change(old: &Value, new: &Value) -> Value {
    let mut keys = Vec::new();
    let mut overrides: BTreeMap<String, Vec<String>> = BTreeMap::new();

    if is_config_data(old) && is_config_data(new) {
        for layer in ["defaults", "policy", "userLocal", "workspace"] {
            if let (Some(o), Some(n)) = (old.get(layer), new.get(layer)) {
                compare_models(o, n, &mut keys, &mut overrides);
            }
        }
    } else {
        let old_m = model_from_json(old);
        let new_m = model_from_json(new);
        compare_models(&old_m, &new_m, &mut keys, &mut overrides);
    }

    let overrides_arr: Vec<Value> = overrides
        .into_iter()
        .filter(|(_, ks)| !ks.is_empty())
        .map(|(id, ks)| json!([id, ks]))
        .collect();

    json!({
        "keys": keys,
        "overrides": overrides_arr,
    })
}

pub(crate) fn is_empty_change(diff: &Value) -> bool {
    let keys_empty = diff
        .get("keys")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    let overrides_empty = diff
        .get("overrides")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    keys_empty && overrides_empty
}

/// Handles `MainThreadConfiguration.$updateConfigurationOption` and `$removeConfigurationOption`.
pub fn handle(
    req: &Request,
    wb: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Routed {
    let is_remove = req.method == "$removeConfigurationOption";
    let target = req.args.first().and_then(Value::as_u64);
    let Some(key) = req
        .args
        .get(1)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return Routed::Now(Err("missing configuration key".to_owned()));
    };

    let (value, overrides, scope_to_language) = if is_remove {
        (
            None,
            req.args.get(2),
            req.args.get(3).and_then(Value::as_bool),
        )
    } else {
        (
            req.args.get(2),
            req.args.get(3),
            req.args.get(4).and_then(Value::as_bool),
        )
    };

    let override_id = overrides
        .and_then(|o| o.get("overrideIdentifier"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    // Code-OSS (MainThreadConfiguration._updateValue): without scopeToLanguage, the language
    // section is used only when it already holds this key in the target file.
    let lang_key_for = |text: &str| -> Option<String> {
        let id = override_id?;
        let section = format!("[{id}]");
        match scope_to_language {
            Some(true) => Some(section),
            Some(false) => None,
            None => parse_settings_json(text).get(&section).and_then(|s| s.get(key)).is_some().then_some(section),
        }
    };
    let write_res = match target {
        Some(TARGET_USER | TARGET_USER_LOCAL | TARGET_APPLICATION | TARGET_USER_REMOTE) => {
            let res = wb.edit_user_file_with(
                UserFile::Settings,
                |text| apply_json_setting(text, lang_key_for(text).as_deref(), key, value),
                window,
                cx,
            );
            if res.is_ok()
                && let Some(text) = wb.read_user_file_text(UserFile::Settings, cx)
                && let Some(map) = parse_settings_json(&text).as_object().cloned()
            {
                cx.set_global(UserSettingsJson(map));
            }
            res
        }
        Some(TARGET_WORKSPACE | TARGET_WORKSPACE_FOLDER) | None => {
            let Some(folder) = wb.folder.clone() else {
                return Routed::Now(Err(
                    "Unable to write into workspace settings because no workspace is opened."
                        .to_owned(),
                ));
            };
            let ws_file = folder.join(".vscode").join("settings.json");
            edit_workspace_settings_file(
                wb,
                &ws_file,
                |text| apply_json_setting(text, lang_key_for(text).as_deref(), key, value),
                cx,
            )
        }
        Some(TARGET_MEMORY | TARGET_DEFAULT) | Some(_) => Ok(()),
    };

    match write_res {
        Ok(()) => {
            if let Some(eh) = cx.try_global::<ExtHostGlobal>().map(|g| g.0.clone()) {
                eh.update(cx, |svc, cx| svc.notify_configuration_changed(cx));
            }
            Routed::Now(Ok(Reply::Empty))
        }
        Err(err) => Routed::Now(Err(err)),
    }
}

fn apply_json_setting(
    current_text: &str,
    lang_key: Option<&str>,
    key: &str,
    value: Option<&Value>,
) -> Result<String, String> {
    let fmt = detect_format(current_text);
    if let Some(lk) = lang_key {
        set_property(current_text, &[Seg::Key(lk), Seg::Key(key)], value, fmt)
    } else {
        set_property(current_text, &[Seg::Key(key)], value, fmt)
    }
}

fn edit_workspace_settings_file(
    wb: &mut Workbench,
    target: &Path,
    transform: impl FnOnce(&str) -> Result<String, String>,
    cx: &mut Context<Workbench>,
) -> Result<(), String> {
    let open_tab = wb.find_open_text_tab(target, cx);
    let current_text = if let Some((_, ref view)) = open_tab {
        let buf = &view.read(cx).state.buffer;
        buf.text_in(edoctsur_text::Range {
            start: edoctsur_text::Position { line: 0, column: 0 },
            end: edoctsur_text::Position {
                line: u32::MAX,
                column: u32::MAX,
            },
        })
    } else {
        match std::fs::read_to_string(target) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                crate::keybindings::INITIAL_SETTINGS_JSON.to_owned()
            }
            Err(e) => return Err(e.to_string()),
        }
    };

    let updated = transform(&current_text).map_err(|_| {
        "Unable to write into workspace settings. Please open the workspace settings to correct errors/warnings in the file and try again.".to_owned()
    })?;
    if updated == current_text {
        return Ok(());
    }

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    if let Some((tab_id, view)) = open_tab {
        let full = edoctsur_text::Range {
            start: edoctsur_text::Position { line: 0, column: 0 },
            end: edoctsur_text::Position {
                line: u32::MAX,
                column: u32::MAX,
            },
        };
        view.update(cx, |v, cx| {
            v.apply_server_edits(
                &[edoctsur_text::Edit {
                    range: full,
                    text: updated,
                }],
                false,
                cx,
            );
        });
        let bytes = view.read(cx).state.buffer.to_bytes();
        edoctsur_text::save_atomic(target, &bytes).map_err(|e| e.to_string())?;
        view.update(cx, |v, cx| {
            v.state.buffer.mark_saved();
            v.on_saved(target.to_path_buf(), cx);
            cx.notify();
        });
        wb.area.model.set_dirty(tab_id, false);
        cx.notify();
    } else {
        edoctsur_text::save_atomic(target, updated.as_bytes()).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{ContributionsGlobal, UserSettingsJson};
    use crate::colors::ThemeGlobal;
    use crate::exthost::{ExtHostGlobal, ExtHostService, ExtensionsGlobal, OutputChannels, OutputChannelsGlobal};
    use crate::scale::UiScale;
    use edoctsur_exthost::host::{FakeHost, FakeHostCmd, HostEvent, HostHandle, Reply, Request};
    use edoctsur_extensions::{ConfigurationContribution, Extension};
    use edoctsur_theme::Theme;
    use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    fn load_dark_2026() -> Theme {
        Theme::load(
            &crate::resources::resources_dir()
                .join("extensions/theme-defaults/themes/2026-dark.json"),
            "vs-dark",
        )
        .unwrap()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "edoctsur-exthost-cfg-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn drain_calls(host: &mut FakeHost) -> Vec<(String, String, Vec<Value>)> {
        let mut out = Vec::new();
        while let Some(cmd) = host.try_recv() {
            if let FakeHostCmd::Call {
                actor,
                method,
                args,
                reply,
                ..
            } = cmd
            {
                reply.send(Ok(Reply::Empty));
                out.push((actor, method, args));
            }
        }
        out
    }

    type FakeHostList = Rc<RefCell<Vec<FakeHost>>>;

    fn setup_host(
        cx: &mut TestAppContext,
        user_dir: PathBuf,
        folder: Option<PathBuf>,
        contribs: Contributions,
    ) -> (
        Entity<ExtHostService>,
        Entity<Workbench>,
        FakeHostList,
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
            id: "acme.cfg".into(),
            dir: crate::exthost::fixture_ext_dir("acme.cfg"),
            builtin: false,
            manifest: json!({
                "name": "cfg",
                "publisher": "acme",
                "version": "1.0.0",
                "main": "./out/ext.js",
                "activationEvents": ["*"],
            }),
        };

        let user_map = std::fs::read_to_string(user_dir.join("settings.json"))
            .ok()
            .and_then(|t| parse_settings_json(&t).as_object().cloned())
            .unwrap_or_default();

        let oc = cx.new(|_| OutputChannels::new());
        let eh = cx.new(|_| svc);
        cx.update(|cx| {
            cx.set_global(ThemeGlobal(load_dark_2026()));
            cx.set_global(UiScale(1.0));
            cx.set_global(ContributionsGlobal(contribs));
            cx.set_global(UserSettingsJson(user_map));
            cx.set_global(ExtensionsGlobal(vec![ext]));
            cx.set_global(OutputChannelsGlobal(oc));
            cx.set_global(ExtHostGlobal(eh.clone()));
        });
        let (wb, vcx) = cx.add_window_view(|window, cx| {
            let mut wb = Workbench::new(folder, window, cx);
            wb.user_dir_override = Some(user_dir);
            wb
        });
        vcx.run_until_parked();

        eh.update(vcx, |s, cx| s.fire("*", cx));
        vcx.run_until_parked();
        fakes.borrow()[0].send_event(HostEvent::Ready);
        vcx.run_until_parked();
        let _ = drain_calls(&mut fakes.borrow_mut()[0]);

        (eh, wb, fakes, vcx)
    }

    #[test]
    fn dotted_keys_nest_in_contents() {
        let contribs = Contributions {
            configuration: vec![ConfigurationContribution {
                ext_id: "acme.lens".into(),
                title: "Error Lens".into(),
                properties: vec![
                    (
                        "errorLens.enabled".into(),
                        json!({ "type": "boolean", "default": true, "scope": "resource" }),
                    ),
                    (
                        "trailing-spaces.logLevel".into(),
                        json!({ "type": "string", "default": "info" }),
                    ),
                ],
            }],
            ..Default::default()
        };

        let data = init_data(&contribs, &json!({}), None, None);
        assert_eq!(data["defaults"]["contents"]["errorLens"]["enabled"], json!(true));
        assert_eq!(
            data["defaults"]["contents"]["trailing-spaces"]["logLevel"],
            json!("info")
        );
        let keys: Vec<&str> = data["defaults"]["keys"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(keys.contains(&"errorLens.enabled"));
        assert!(keys.contains(&"trailing-spaces.logLevel"));

        let scopes = data["configurationScopes"].as_array().unwrap();
        assert!(scopes.contains(&json!(["errorLens.enabled", 5])));
        assert!(scopes.contains(&json!(["trailing-spaces.logLevel", 4])));
    }

    #[test]
    fn language_override_from_configuration_defaults() {
        let contribs = Contributions {
            configuration_defaults: vec![(
                "[csv]".into(),
                json!({ "editor.wordWrap": "off" }),
            )],
            ..Default::default()
        };

        let data = init_data(&contribs, &json!({}), None, None);
        let overrides = data["defaults"]["overrides"].as_array().unwrap();
        let csv = overrides
            .iter()
            .find(|o| o["identifiers"] == json!(["csv"]))
            .expect("expected [csv] override entry");
        assert_eq!(csv["contents"]["editor"]["wordWrap"], json!("off"));
        assert_eq!(csv["keys"], json!(["editor.wordWrap"]));
    }

    #[test]
    fn change_lists_changed_keys() {
        let old = json!({
            "errorLens.enabled": true,
            "cSpell.words": ["alpha"],
            "removed.key": 1,
            "[csv]": { "editor.wordWrap": "off" }
        });
        let new = json!({
            "errorLens.enabled": true,
            "cSpell.words": ["alpha", "beta"],
            "added.key": "hi",
            "[csv]": { "editor.wordWrap": "on" }
        });

        let diff = change(&old, &new);
        let keys: Vec<&str> = diff["keys"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(keys.contains(&"cSpell.words"), "got {keys:?}");
        assert!(keys.contains(&"added.key"), "got {keys:?}");
        assert!(keys.contains(&"removed.key"), "got {keys:?}");
        assert!(!keys.contains(&"errorLens.enabled"), "got {keys:?}");
        assert_eq!(diff["overrides"], json!([["csv", ["editor.wordWrap"]]]));
    }

    /// Code Spell Checker scopes its "Add to user settings" update to the document's language; Code-OSS
    /// still writes the top-level key unless that language section already has it.
    #[gpui::test]
    fn language_override_used_only_when_section_has_key(cx: &mut TestAppContext) {
        let user_dir = temp_dir("update_lang_scope");
        let settings_path = user_dir.join("settings.json");
        std::fs::write(&settings_path, "{\n    \"[csv]\": { \"cSpell.words\": [\"a\"] }\n}\n").unwrap();
        let (_eh, _wb, fakes, vcx) = setup_host(cx, user_dir.clone(), None, Contributions::default());
        for (req, key) in [(11, "cSpell.userWords"), (12, "cSpell.words")] {
            fakes.borrow()[0].send_event(HostEvent::Request(Request {
                req,
                actor: "MainThreadConfiguration",
                method: "$updateConfigurationOption".into(),
                args: vec![json!(TARGET_USER), json!(key), json!(["b"]), json!({ "overrideIdentifier": "csv" }), Value::Null],
                buffers: vec![],
            }));
            vcx.run_until_parked();
            while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
                if let FakeHostCmd::Call { reply, .. } = cmd {
                    reply.send(Ok(Reply::Empty));
                }
            }
        }
        let disk = parse_settings_json(&std::fs::read_to_string(&settings_path).unwrap());
        assert_eq!(disk["cSpell.userWords"], json!(["b"]), "no section had it: top level");
        assert_eq!(disk["[csv]"].get("cSpell.userWords"), None);
        assert_eq!(disk["[csv]"]["cSpell.words"], json!(["b"]), "the section had it: stays scoped");
        assert_eq!(disk.get("cSpell.words"), None);
    }

    #[gpui::test]
    fn update_option_writes_user_settings(cx: &mut TestAppContext) {
        let user_dir = temp_dir("update_user");
        let settings_path = user_dir.join("settings.json");
        std::fs::write(&settings_path, "{\n    // user comment\n    \"editor.tabSize\": 4\n}\n")
            .unwrap();

        let (_eh, _wb, fakes, vcx) = setup_host(cx, user_dir.clone(), None, Contributions::default());

        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 10,
            actor: "MainThreadConfiguration",
            method: "$updateConfigurationOption".into(),
            args: vec![
                json!(TARGET_USER),
                json!("cSpell.words"),
                json!(["ti\u{1EBF}ng"]),
                Value::Null,
                Value::Null,
            ],
            buffers: vec![],
        }));
        vcx.run_until_parked();

        let mut got_reply = false;
        let mut accept_calls = Vec::new();
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            match cmd {
                FakeHostCmd::Reply { req, res } => {
                    assert_eq!(req, 10);
                    assert_eq!(res, Ok(Reply::Empty));
                    got_reply = true;
                }
                FakeHostCmd::Call {
                    actor,
                    method,
                    args,
                    reply,
                    ..
                } => {
                    reply.send(Ok(Reply::Empty));
                    if actor == "ExtHostConfiguration" && method == "$acceptConfigurationChanged" {
                        accept_calls.push(args);
                    }
                }
                _ => {}
            }
        }
        assert!(got_reply, "expected Reply::Empty for $updateConfigurationOption");

        let disk = std::fs::read_to_string(&settings_path).unwrap();
        assert!(disk.contains("// user comment"), "comment must stay: {disk:?}");
        assert!(disk.contains("\"cSpell.words\""), "key must be written: {disk:?}");
        assert!(disk.contains("ti\u{1EBF}ng"), "value must be written: {disk:?}");

        assert_eq!(accept_calls.len(), 1, "expected one $acceptConfigurationChanged");
        let changed_keys = accept_calls[0][1]["keys"].as_array().unwrap();
        assert!(
            changed_keys.contains(&json!("cSpell.words")),
            "expected cSpell.words in changed keys, got {changed_keys:?}"
        );

        let _ = std::fs::remove_dir_all(&user_dir);
    }

    #[gpui::test]
    fn update_option_respects_dirty_settings_buffer(cx: &mut TestAppContext) {
        let user_dir = temp_dir("dirty_user");
        let settings_path = user_dir.join("settings.json");
        std::fs::write(&settings_path, "{\n}\n").unwrap();

        let (_eh, wb, fakes, vcx) = setup_host(cx, user_dir.clone(), None, Contributions::default());

        // 1. Open settings.json and make an unsaved edit.
        wb.update_in(vcx, |wb, window, cx| {
            wb.open_path(settings_path.clone(), false, window, cx);
        });
        vcx.run_until_parked();
        let view = wb.read_with(vcx, |wb, _| wb.area.active_view().cloned().unwrap());
        view.update(vcx, |v, cx| {
            let full = edoctsur_text::Range {
                start: edoctsur_text::Position { line: 0, column: 0 },
                end: edoctsur_text::Position {
                    line: u32::MAX,
                    column: u32::MAX,
                },
            };
            v.apply_server_edits(
                &[edoctsur_text::Edit {
                    range: full,
                    text: "{\n    // unsaved typing\n}\n".to_owned(),
                }],
                false,
                cx,
            );
        });
        assert!(view.read_with(vcx, |v, _| v.state.buffer.is_dirty()));

        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 20,
            actor: "MainThreadConfiguration",
            method: "$updateConfigurationOption".into(),
            args: vec![
                json!(TARGET_USER),
                json!("errorLens.enabled"),
                json!(false),
                Value::Null,
                Value::Null,
            ],
            buffers: vec![],
        }));
        vcx.run_until_parked();

        let mut ok_reply = false;
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            match cmd {
                FakeHostCmd::Reply { req, res } => {
                    assert_eq!(req, 20);
                    assert_eq!(res, Ok(Reply::Empty));
                    ok_reply = true;
                }
                FakeHostCmd::Call { reply, .. } => {
                    reply.send(Ok(Reply::Empty));
                }
                _ => {}
            }
        }
        assert!(ok_reply);
        let disk = std::fs::read_to_string(&settings_path).unwrap();
        assert!(disk.contains("// unsaved typing"), "unsaved typing must survive: {disk:?}");
        assert!(disk.contains("\"errorLens.enabled\": false"), "setting must be written: {disk:?}");
        assert!(
            !view.read_with(vcx, |v, _| v.state.buffer.is_dirty()),
            "dirty buffer should be saved"
        );

        // 2. Break the buffer JSON: reply must carry B1's error and disk must stay unchanged.
        let disk_before_invalid = disk.clone();
        view.update(vcx, |v, cx| {
            let full = edoctsur_text::Range {
                start: edoctsur_text::Position { line: 0, column: 0 },
                end: edoctsur_text::Position {
                    line: u32::MAX,
                    column: u32::MAX,
                },
            };
            v.apply_server_edits(
                &[edoctsur_text::Edit {
                    range: full,
                    text: "{ \"broken\": ".to_owned(),
                }],
                false,
                cx,
            );
        });

        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 21,
            actor: "MainThreadConfiguration",
            method: "$updateConfigurationOption".into(),
            args: vec![
                json!(TARGET_USER),
                json!("errorLens.enabled"),
                json!(true),
                Value::Null,
                Value::Null,
            ],
            buffers: vec![],
        }));
        vcx.run_until_parked();

        let mut err_msg = None;
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            if let FakeHostCmd::Reply { req, res } = cmd {
                assert_eq!(req, 21);
                err_msg = res.err();
            }
        }
        assert_eq!(
            err_msg.as_deref(),
            Some("Unable to write into user settings. Please open the user settings to correct errors/warnings in it and try again.")
        );
        assert_eq!(
            std::fs::read_to_string(&settings_path).unwrap(),
            disk_before_invalid,
            "file on disk must remain unchanged when JSON is invalid"
        );

        let _ = std::fs::remove_dir_all(&user_dir);
    }

    #[gpui::test]
    fn workspace_target_writes_dot_vscode(cx: &mut TestAppContext) {
        let user_dir = temp_dir("ws_user");
        let ws_dir = temp_dir("ws_folder");
        std::fs::write(user_dir.join("settings.json"), "{}\n").unwrap();

        let (_eh, _wb, fakes, vcx) = setup_host(
            cx,
            user_dir.clone(),
            Some(ws_dir.clone()),
            Contributions::default(),
        );

        fakes.borrow()[0].send_event(HostEvent::Request(Request {
            req: 30,
            actor: "MainThreadConfiguration",
            method: "$updateConfigurationOption".into(),
            args: vec![
                json!(TARGET_WORKSPACE),
                json!("editor.wordWrap"),
                json!("off"),
                json!({ "overrideIdentifier": "csv" }),
                json!(true),
            ],
            buffers: vec![],
        }));
        vcx.run_until_parked();

        let mut got_reply = false;
        let mut accept_calls = Vec::new();
        while let Some(cmd) = fakes.borrow_mut()[0].try_recv() {
            match cmd {
                FakeHostCmd::Reply { req, res } => {
                    assert_eq!(req, 30);
                    assert_eq!(res, Ok(Reply::Empty));
                    got_reply = true;
                }
                FakeHostCmd::Call {
                    actor,
                    method,
                    args,
                    reply,
                    ..
                } => {
                    reply.send(Ok(Reply::Empty));
                    if actor == "ExtHostConfiguration" && method == "$acceptConfigurationChanged" {
                        accept_calls.push(args);
                    }
                }
                _ => {}
            }
        }
        assert!(got_reply);

        let ws_settings = ws_dir.join(".vscode").join("settings.json");
        let content = std::fs::read_to_string(&ws_settings).expect(".vscode/settings.json should exist");
        let parsed = parse_settings_json(&content);
        assert_eq!(parsed["[csv]"]["editor.wordWrap"], json!("off"));
        assert_eq!(accept_calls.len(), 1);
        assert_eq!(
            accept_calls[0][1]["overrides"],
            json!([["csv", ["editor.wordWrap"]]])
        );

        let _ = std::fs::remove_dir_all(&user_dir);
        let _ = std::fs::remove_dir_all(&ws_dir);
    }
}
