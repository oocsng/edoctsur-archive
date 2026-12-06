use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

/// Loads `package.nls.json` from `ext_dir` (if present) and replaces `"%key%"` strings
/// anywhere in `manifest`. Missing keys keep their original string.
/// Returns a warning if `package.nls.json` exists but cannot be read or parsed.
pub(crate) fn apply_nls(ext_dir: &Path, manifest: &mut Value) -> Option<String> {
    let nls_path = ext_dir.join("package.nls.json");
    let raw = match std::fs::read_to_string(&nls_path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(format!("can't read {}: {e}", nls_path.display())),
    };
    let parsed: Value = match serde_json::from_str(raw.strip_prefix('\u{feff}').unwrap_or(&raw)) {
        Ok(v) => v,
        Err(e) => return Some(format!("invalid {}: {e}", nls_path.display())),
    };
    let Some(obj) = parsed.as_object() else {
        return Some(format!(
            "invalid {}: root is not an object",
            nls_path.display()
        ));
    };

    let table: HashMap<&str, &str> = obj
        .iter()
        .filter_map(|(k, v)| {
            let text = match v {
                Value::String(s) => Some(s.as_str()),
                Value::Object(m) => m.get("message").and_then(Value::as_str),
                _ => None,
            }?;
            Some((k.as_str(), text))
        })
        .collect();
    substitute(manifest, &table);
    None
}

fn substitute(value: &mut Value, table: &HashMap<&str, &str>) {
    match value {
        Value::String(s) => {
            if let Some(key) = s.strip_prefix('%').and_then(|rest| rest.strip_suffix('%'))
                && !key.is_empty()
                && let Some(replacement) = table.get(key)
            {
                *s = (*replacement).to_owned();
            }
        }
        Value::Array(items) => {
            for item in items {
                substitute(item, table);
            }
        }
        Value::Object(map) => {
            for val in map.values_mut() {
                substitute(val, table);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn substitutes_nested_strings_and_preserves_missing_keys() {
        let mut manifest = json!({
            "displayName": "%title%",
            "missing": "%unknown%",
            "partial": "keep %title% inline",
            "nested": [{ "label": "%label%" }]
        });
        let table = HashMap::from([("title", "My Ext"), ("label", "Dark X")]);
        substitute(&mut manifest, &table);

        assert_eq!(manifest["displayName"], "My Ext");
        assert_eq!(manifest["missing"], "%unknown%");
        assert_eq!(manifest["partial"], "keep %title% inline");
        assert_eq!(manifest["nested"][0]["label"], "Dark X");
    }
}
