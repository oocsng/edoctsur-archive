//! OS-managed policy source for policy-controlled settings (Code-OSS `platform/policy` and `PolicyConfiguration`).

use gpui::{App, Global};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

/// Windows registry subkey under HKLM and HKCU (`Software\Policies\<product>`).
pub const WINDOWS_POLICY_KEY: &str = r"Software\Policies\edoctsur";
/// Linux system policy JSON path (`/etc/<dataFolderName>/policy.json`).
pub const LINUX_POLICY_FILE: &str = "/etc/edoctsur/policy.json";
/// macOS managed preferences plist path.
pub const MACOS_POLICY_FILE: &str = "/Library/Managed Preferences/com.edoctsur.plist";

/// Settings editor indicator label (Code-OSS `settingsEditorSettingIndicators.ts:361`).
pub const MANAGED_BY_ORG_LABEL: &str = "Managed by organization";
/// Settings editor indicator tooltip (Code-OSS `settingsEditorSettingIndicators.ts:362`).
pub const MANAGED_BY_ORG_DESCRIPTION: &str =
    "This setting is managed by your organization and its actual value cannot be changed.";
/// Extensions view notification when `extensions.allowed` is set by policy
/// (Code-OSS `extensionsWorkbenchService.ts:1550`).
pub const DISALLOWED_BY_POLICY_NOTIFICATION: &str =
    "Some extensions are disabled because they are not allowed by your system administrator.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyType {
    Boolean,
    Number,
    String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RawPolicyValue {
    Bool(bool),
    Number(f64),
    String(String),
    Json(Value),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PolicyDef {
    pub setting_key: &'static str,
    pub policy_name: &'static str,
    pub policy_type: PolicyType,
    pub parse_json: bool,
}

/// Every setting whose Code-OSS schema declares `"policy"`.
pub const POLICY_DEFS: &[PolicyDef] = &[
    PolicyDef {
        setting_key: "extensions.allowed",
        policy_name: "AllowedExtensions",
        policy_type: PolicyType::String,
        parse_json: true,
    },
    PolicyDef {
        setting_key: "extensions.autoUpdate",
        policy_name: "ExtensionsAutoUpdate",
        policy_type: PolicyType::String,
        parse_json: false,
    },
    PolicyDef {
        setting_key: "extensions.autoUpdateDelay",
        policy_name: "ExtensionsAutoUpdateDelay",
        policy_type: PolicyType::Number,
        parse_json: false,
    },
    PolicyDef {
        setting_key: "extensions.gallery.serviceUrl",
        policy_name: "ExtensionGalleryServiceUrl",
        policy_type: PolicyType::String,
        parse_json: false,
    },
    PolicyDef {
        setting_key: "update.mode",
        policy_name: "UpdateMode",
        policy_type: PolicyType::String,
        parse_json: false,
    },
    PolicyDef {
        setting_key: "telemetry.telemetryLevel",
        policy_name: "TelemetryLevel",
        policy_type: PolicyType::String,
        parse_json: false,
    },
];

pub trait PolicySource: Send + Sync {
    fn read_raw(&self, name: &str, ty: PolicyType) -> Option<RawPolicyValue>;
}

/// In-memory policy source for tests (never touches OS registry or system files).
#[derive(Clone, Debug, Default)]
pub struct MemoryPolicySource {
    values: BTreeMap<String, RawPolicyValue>,
}

impl MemoryPolicySource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, policy_name: impl Into<String>, value: RawPolicyValue) -> &mut Self {
        self.values.insert(policy_name.into(), value);
        self
    }
}

impl PolicySource for MemoryPolicySource {
    fn read_raw(&self, name: &str, ty: PolicyType) -> Option<RawPolicyValue> {
        let raw = self.values.get(name)?;
        match (raw, ty) {
            (RawPolicyValue::Bool(_), PolicyType::Boolean)
            | (RawPolicyValue::Number(_), PolicyType::Number)
            | (RawPolicyValue::String(_), PolicyType::String)
            | (RawPolicyValue::Json(_), PolicyType::String) => Some(raw.clone()),
            _ => None,
        }
    }
}

/// Layered policy source (e.g. HKLM over HKCU): first source returning `Some` wins.
pub struct LayeredPolicySource {
    sources: Vec<Box<dyn PolicySource>>,
}

impl LayeredPolicySource {
    pub fn new(sources: Vec<Box<dyn PolicySource>>) -> Self {
        Self { sources }
    }
}

impl PolicySource for LayeredPolicySource {
    fn read_raw(&self, name: &str, ty: PolicyType) -> Option<RawPolicyValue> {
        self.sources.iter().find_map(|s| s.read_raw(name, ty))
    }
}

fn json_value_to_raw(val: &Value, ty: PolicyType) -> Option<RawPolicyValue> {
    match (val, ty) {
        (Value::Bool(b), PolicyType::Boolean) => Some(RawPolicyValue::Bool(*b)),
        (Value::Number(n), PolicyType::Number) => n.as_f64().map(RawPolicyValue::Number),
        (Value::String(s), PolicyType::String) => Some(RawPolicyValue::String(s.clone())),
        (Value::Object(_) | Value::Array(_), PolicyType::String) => Some(RawPolicyValue::Json(val.clone())),
        _ => None,
    }
}

/// JSON file policy source (Code-OSS `FilePolicyService`).
#[derive(Clone, Debug)]
pub struct FilePolicySource {
    path: PathBuf,
}

impl FilePolicySource {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

impl PolicySource for FilePolicySource {
    fn read_raw(&self, name: &str, ty: PolicyType) -> Option<RawPolicyValue> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        let Value::Object(map) = serde_json::from_str::<Value>(&text).ok()? else {
            return None;
        };
        json_value_to_raw(map.get(name)?, ty)
    }
}

/// Raw registry value representation for pure unit testing without touching the real Windows registry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegRawValue {
    Dword(u32),
    Qword(u64),
    Sz(String),
    MultiSz(Vec<String>),
}

/// Decodes a Windows registry value using `@vscode/policy-watcher` `UnionPolicy.cc` rules.
pub fn decode_registry_value(raw: &RegRawValue, ty: PolicyType) -> Option<RawPolicyValue> {
    match (raw, ty) {
        (RegRawValue::Dword(v), PolicyType::Boolean) => Some(RawPolicyValue::Bool(*v != 0)),
        (RegRawValue::Dword(v), PolicyType::Number) => Some(RawPolicyValue::Number(f64::from(*v))),
        (RegRawValue::Qword(v), PolicyType::Number) => Some(RawPolicyValue::Number((*v as i64) as f64)),
        (RegRawValue::Sz(s), PolicyType::String) => Some(RawPolicyValue::String(s.clone())),
        (RegRawValue::MultiSz(lines), PolicyType::String) => Some(RawPolicyValue::String(lines.join("\n"))),
        _ => None,
    }
}

#[cfg(windows)]
fn read_windows_key(root: &windows_registry::Key, name: &str, ty: PolicyType) -> Option<RawPolicyValue> {
    let key = root.open(WINDOWS_POLICY_KEY).ok()?;
    let val = key.get_value(name).ok()?;
    let raw = match val.ty() {
        windows_registry::Type::U32 => RegRawValue::Dword(key.get_u32(name).ok()?),
        windows_registry::Type::U64 => RegRawValue::Qword(key.get_u64(name).ok()?),
        windows_registry::Type::String => RegRawValue::Sz(key.get_string(name).ok()?),
        windows_registry::Type::MultiString => RegRawValue::MultiSz(key.get_multi_string(name).ok()?),
        _ => return None,
    };
    decode_registry_value(&raw, ty)
}

#[cfg(target_os = "macos")]
fn read_macos_managed_plist(name: &str, ty: PolicyType) -> Option<RawPolicyValue> {
    if !std::path::Path::new(MACOS_POLICY_FILE).exists() {
        return None;
    }
    let output = std::process::Command::new("plutil")
        .args(["-convert", "json", "-o", "-", MACOS_POLICY_FILE])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let Value::Object(map) = serde_json::from_slice::<Value>(&output.stdout).ok()? else {
        return None;
    };
    json_value_to_raw(map.get(name)?, ty)
}

/// Platform OS policy source (Windows registry HKLM/HKCU, Linux `/etc/edoctsur/policy.json`, macOS managed plist).
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemPolicySource;

impl PolicySource for SystemPolicySource {
    fn read_raw(&self, name: &str, ty: PolicyType) -> Option<RawPolicyValue> {
        #[cfg(windows)]
        {
            read_windows_key(windows_registry::LOCAL_MACHINE, name, ty)
                .or_else(|| read_windows_key(windows_registry::CURRENT_USER, name, ty))
        }
        #[cfg(target_os = "linux")]
        {
            FilePolicySource::new(LINUX_POLICY_FILE).read_raw(name, ty)
        }
        #[cfg(target_os = "macos")]
        {
            read_macos_managed_plist(name, ty)
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = (name, ty);
            None
        }
    }
}

/// JSON deserializer that rejects duplicate object keys (Code-OSS `PolicyConfiguration#parse`).
struct UniqueJson(Value);

impl<'de> Deserialize<'de> for UniqueJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UniqueVisitor;

        impl<'de> Visitor<'de> for UniqueVisitor {
            type Value = UniqueJson;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a valid JSON value without duplicate object keys")
            }

            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                Ok(UniqueJson(Value::Bool(v)))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(UniqueJson(Value::Number(v.into())))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(UniqueJson(Value::Number(v.into())))
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
                Number::from_f64(v)
                    .map(|n| UniqueJson(Value::Number(n)))
                    .ok_or_else(|| de::Error::custom("non-finite float"))
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(UniqueJson(Value::String(v.to_owned())))
            }

            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(UniqueJson(Value::String(v)))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(UniqueJson(Value::Null))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(UniqueJson(Value::Null))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                while let Some(UniqueJson(el)) = seq.next_element()? {
                    out.push(el);
                }
                Ok(UniqueJson(Value::Array(out)))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = Map::new();
                while let Some((k, UniqueJson(v))) = map.next_entry::<String, UniqueJson>()? {
                    if out.contains_key(&k) {
                        return Err(de::Error::custom(format!("Duplicate property found: {k}")));
                    }
                    out.insert(k, v);
                }
                Ok(UniqueJson(Value::Object(out)))
            }
        }

        deserializer.deserialize_any(UniqueVisitor)
    }
}

fn parse_json_no_duplicates(content: &str) -> Result<Value, String> {
    let UniqueJson(val) = serde_json::from_str::<UniqueJson>(content).map_err(|e| e.to_string())?;
    if !val.is_object() && !val.is_array() {
        return Err("policy JSON payload must be an object or array".into());
    }
    Ok(val)
}

fn number_to_json(n: f64) -> Option<Value> {
    if !n.is_finite() {
        return None;
    }
    if n.fract() == 0.0 && n >= i64::MIN as f64 && n <= i64::MAX as f64 {
        Some(Value::Number(Number::from(n as i64)))
    } else {
        Number::from_f64(n).map(Value::Number)
    }
}

/// Active policy values keyed by VS Code setting ID (e.g. `"extensions.allowed"`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PolicyValues(pub Map<String, Value>);

impl Global for PolicyValues {}

impl PolicyValues {
    pub fn load(source: &dyn PolicySource) -> Self {
        let mut out = Map::new();
        for def in POLICY_DEFS {
            let Some(raw) = source.read_raw(def.policy_name, def.policy_type) else {
                continue;
            };
            let parsed = if def.parse_json {
                match raw {
                    RawPolicyValue::String(s) => match parse_json_no_duplicates(&s) {
                        Ok(v) => Some(v),
                        Err(e) => {
                            eprintln!("edoctsur: ignoring policy {}: {e}", def.policy_name);
                            None
                        }
                    },
                    RawPolicyValue::Json(v) if v.is_object() || v.is_array() => Some(v),
                    _ => None,
                }
            } else {
                match raw {
                    RawPolicyValue::Bool(b) => Some(Value::Bool(b)),
                    RawPolicyValue::Number(n) => number_to_json(n),
                    RawPolicyValue::String(s) => Some(Value::String(s)),
                    RawPolicyValue::Json(_) => None,
                }
            };
            if let Some(val) = parsed {
                out.insert(def.setting_key.to_owned(), val);
            }
        }
        Self(out)
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_json(&self) -> Value {
        Value::Object(self.0.clone())
    }
}

/// Injected policy source held as a GPUI global so live reload polls the same source.
#[derive(Clone)]
pub struct PolicySourceGlobal(pub Arc<dyn PolicySource>);

impl Global for PolicySourceGlobal {}

pub fn policy_value<'a>(cx: &'a App, key: &str) -> Option<&'a Value> {
    cx.try_global::<PolicyValues>()?.get(key)
}

pub fn has_policy(cx: &App, key: &str) -> bool {
    policy_value(cx, key).is_some()
}

/// Returns the effective setting value: policy overrides user `settings.json`.
pub fn effective_setting<'a>(cx: &'a App, key: &str) -> Option<&'a Value> {
    policy_value(cx, key).or_else(|| cx.try_global::<crate::app::UserSettingsJson>()?.0.get(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn memory_policy_source_loads_all_wired_policies() {
        let mut src = MemoryPolicySource::new();
        src.insert("AllowedExtensions", RawPolicyValue::String(r#"{"acme": false, "*": true}"#.into()))
            .insert("ExtensionsAutoUpdate", RawPolicyValue::String("off".into()))
            .insert("ExtensionsAutoUpdateDelay", RawPolicyValue::Number(24.0))
            .insert("ExtensionGalleryServiceUrl", RawPolicyValue::String("https://gallery.example/api".into()))
            .insert("UpdateMode", RawPolicyValue::String("none".into()))
            .insert("TelemetryLevel", RawPolicyValue::String("off".into()));

        let loaded = PolicyValues::load(&src);
        assert_eq!(loaded.get("extensions.allowed"), Some(&json!({"acme": false, "*": true})));
        assert_eq!(loaded.get("extensions.autoUpdate"), Some(&json!("off")));
        assert_eq!(loaded.get("extensions.autoUpdateDelay"), Some(&json!(24)));
        assert_eq!(loaded.get("extensions.gallery.serviceUrl"), Some(&json!("https://gallery.example/api")));
        assert_eq!(loaded.get("update.mode"), Some(&json!("none")));
        assert_eq!(loaded.get("telemetry.telemetryLevel"), Some(&json!("off")));
    }

    #[test]
    fn layered_source_gives_hklm_precedence_over_hkcu() {
        let mut hklm = MemoryPolicySource::new();
        hklm.insert("ExtensionsAutoUpdate", RawPolicyValue::String("off".into()));
        let mut hkcu = MemoryPolicySource::new();
        hkcu.insert("ExtensionsAutoUpdate", RawPolicyValue::String("on".into()));
        hkcu.insert("UpdateMode", RawPolicyValue::String("manual".into()));

        let layered = LayeredPolicySource::new(vec![Box::new(hklm), Box::new(hkcu)]);
        let loaded = PolicyValues::load(&layered);
        assert_eq!(loaded.get("extensions.autoUpdate"), Some(&json!("off")));
        assert_eq!(loaded.get("update.mode"), Some(&json!("manual")));
    }

    #[test]
    fn allowed_extensions_rejects_invalid_json_and_duplicate_keys() {
        let mut bad = MemoryPolicySource::new();
        bad.insert("AllowedExtensions", RawPolicyValue::String("{not json".into()));
        assert_eq!(PolicyValues::load(&bad).get("extensions.allowed"), None);

        let mut dup = MemoryPolicySource::new();
        dup.insert("AllowedExtensions", RawPolicyValue::String(r#"{"acme": true, "acme": false}"#.into()));
        assert_eq!(PolicyValues::load(&dup).get("extensions.allowed"), None);
    }

    #[test]
    fn file_policy_source_reads_json_object_and_ignores_missing_or_non_object() {
        let dir = tempfile::tempdir().unwrap();
        let missing = FilePolicySource::new(dir.path().join("missing.json"));
        assert!(PolicyValues::load(&missing).is_empty());

        let array_path = dir.path().join("array.json");
        std::fs::write(&array_path, "[1, 2, 3]").unwrap();
        assert!(PolicyValues::load(&FilePolicySource::new(&array_path)).is_empty());

        let valid_path = dir.path().join("policy.json");
        std::fs::write(
            &valid_path,
            r#"{
                "AllowedExtensions": {"acme.a": true},
                "ExtensionsAutoUpdate": "off",
                "ExtensionsAutoUpdateDelay": 48,
                "UnknownPolicy": "ignored"
            }"#,
        )
        .unwrap();
        let loaded = PolicyValues::load(&FilePolicySource::new(&valid_path));
        assert_eq!(loaded.get("extensions.allowed"), Some(&json!({"acme.a": true})));
        assert_eq!(loaded.get("extensions.autoUpdate"), Some(&json!("off")));
        assert_eq!(loaded.get("extensions.autoUpdateDelay"), Some(&json!(48)));
        assert_eq!(loaded.0.len(), 3);
    }

    #[test]
    fn decode_registry_value_matches_policy_watcher_types() {
        assert_eq!(decode_registry_value(&RegRawValue::Dword(0), PolicyType::Boolean), Some(RawPolicyValue::Bool(false)));
        assert_eq!(decode_registry_value(&RegRawValue::Dword(1), PolicyType::Boolean), Some(RawPolicyValue::Bool(true)));
        assert_eq!(decode_registry_value(&RegRawValue::Dword(12), PolicyType::Number), Some(RawPolicyValue::Number(12.0)));
        assert_eq!(decode_registry_value(&RegRawValue::Qword(42), PolicyType::Number), Some(RawPolicyValue::Number(42.0)));
        assert_eq!(decode_registry_value(&RegRawValue::Sz("off".into()), PolicyType::String), Some(RawPolicyValue::String("off".into())));
        assert_eq!(
            decode_registry_value(&RegRawValue::MultiSz(vec!["line1".into(), "line2".into()]), PolicyType::String),
            Some(RawPolicyValue::String("line1\nline2".into()))
        );
        // Type mismatches return None.
        assert_eq!(decode_registry_value(&RegRawValue::Sz("1".into()), PolicyType::Boolean), None);
        assert_eq!(decode_registry_value(&RegRawValue::Dword(1), PolicyType::String), None);
    }

    #[test]
    fn exthost_init_data_and_change_include_policy_layer() {
        let contribs = edoctsur_extensions::Contributions::default();
        let user = json!({"extensions.autoUpdate": "on"});
        let policy1 = json!({"extensions.autoUpdate": "off"});
        let policy2 = json!({"extensions.autoUpdate": "on", "update.mode": "none"});

        let data1 = crate::exthost::configuration::init_data_with_policy(&contribs, &user, None, None, Some(&policy1));
        assert_eq!(data1["policy"]["contents"]["extensions"]["autoUpdate"], json!("off"));
        assert_eq!(data1["policy"]["keys"], json!(["extensions.autoUpdate"]));

        let data2 = crate::exthost::configuration::init_data_with_policy(&contribs, &user, None, None, Some(&policy2));
        let diff = crate::exthost::configuration::change(&data1, &data2);
        let keys: Vec<&str> = diff["keys"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(keys.contains(&"extensions.autoUpdate"), "diff missing extensions.autoUpdate: {diff}");
        assert!(keys.contains(&"update.mode"), "diff missing update.mode: {diff}");
    }

    #[gpui::test]
    fn policy_overrides_user_settings_and_admin_notification_in_extensions(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let builtin = dir.path().join("builtin");
        let user_dir = dir.path().join("user");
        std::fs::create_dir_all(&builtin).unwrap();
        let ext_dir = user_dir.join("acme.beta-1.0.0");
        std::fs::create_dir_all(&ext_dir).unwrap();
        std::fs::write(
            ext_dir.join("package.json"),
            r#"{"name":"beta","publisher":"acme","version":"1.0.0","engines":{"vscode":"^1.80.0"},"main":"./ext.js","activationEvents":["*"]}"#,
        )
        .unwrap();
        std::fs::write(ext_dir.join("ext.js"), "").unwrap();

        let fetch: crate::extensions::Fetch = Arc::new(|_| Err("offline".into()));
        let mut mem = MemoryPolicySource::new();
        mem.insert("AllowedExtensions", RawPolicyValue::String(r#"{"acme.beta": false, "*": true}"#.into()))
            .insert("ExtensionsAutoUpdate", RawPolicyValue::String("off".into()));
        let policy_vals = PolicyValues::load(&mem);

        cx.update(|cx| {
            let theme = edoctsur_theme::Theme::load(
                &crate::resources::resources_dir().join("extensions/theme-defaults/themes/2026-dark.json"),
                "vs-dark",
            )
            .unwrap();
            cx.set_global(crate::colors::ThemeGlobal(theme));
            let user_map = json!({
                "extensions.allowed": {"*": true},
                "extensions.autoUpdate": "on"
            })
            .as_object()
            .cloned()
            .unwrap();
            cx.set_global(crate::app::UserSettingsJson(user_map));
            cx.set_global(policy_vals);

            // Policy overrides user settings in effective_setting and auto_update_all.
            assert_eq!(effective_setting(cx, "extensions.autoUpdate"), Some(&json!("off")));
            assert!(!crate::extensions::auto_update_all(cx));
            assert!(has_policy(cx, "extensions.allowed"));

            crate::extensions::init(builtin, Some(user_dir), fetch, None, cx);
            let installed = cx.global::<crate::extensions::InstalledGlobal>().0.clone();
            let state = installed.read(cx);
            assert_eq!(
                state.enablement_state("acme.beta", cx),
                crate::extensions::EnablementState::DisabledByAllowlist
            );
            let ext = state.all().iter().find(|e| e.id == "acme.beta").unwrap();
            assert_eq!(
                state.is_allowed_extension(ext, cx),
                Err(format!(
                    "it is not in the [allowed list]({})",
                    crate::extensions::ALLOWED_SETTINGS_LINK
                ))
            );
        });

        let (wb, vcx) = cx.add_window_view(|window, cx| crate::app::Workbench::new(None, window, cx));
        let note = wb
            .update(vcx, |wb, cx| wb.extensions_notification(cx))
            .expect("disallowed notification");
        assert_eq!(note.message, DISALLOWED_BY_POLICY_NOTIFICATION);
        assert_eq!(note.key, "disallowedExtensions:acme.beta");
    }
}
