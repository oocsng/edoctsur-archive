//! File URI conversion between filesystem paths and Code-OSS `UriComponents`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

fn percent_encode_path(out: &mut String, s: &str) {
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(b as char);
            }
            _ => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
}

/// Builds a Code-OSS `UriComponents` JSON object for a local filesystem path.
pub fn file_uri(p: &Path) -> Value {
    let raw = p.to_string_lossy();
    let (authority, path) = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        split_unc(&unc.replace('\\', "/"))
    } else {
        let stripped = raw.strip_prefix(r"\\?\").unwrap_or(raw.as_ref());
        let slashed = stripped.replace('\\', "/");
        if let Some(unc) = slashed.strip_prefix("//") {
            split_unc(unc)
        } else {
            let b = slashed.as_bytes();
            let norm = if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
                format!("/{}{}", (b[0] as char).to_ascii_lowercase(), &slashed[1..])
            } else if slashed.starts_with('/') {
                slashed
            } else {
                format!("/{slashed}")
            };
            (String::new(), norm)
        }
    };

    let mut external = String::from("file://");
    if !authority.is_empty() {
        external.push_str(&authority.to_ascii_lowercase());
    }
    percent_encode_path(&mut external, &path);

    json!({
        "$mid": 1,
        "scheme": "file",
        "authority": authority,
        "path": path,
        "external": external,
    })
}

fn split_unc(unc: &str) -> (String, String) {
    match unc.find('/') {
        Some(idx) => (unc[..idx].to_owned(), unc[idx..].to_owned()),
        None => (unc.to_owned(), "/".to_owned()),
    }
}

/// Extracts a local filesystem path from a Code-OSS `UriComponents` JSON object.
pub fn uri_path(v: &Value) -> Option<PathBuf> {
    let obj = v.as_object()?;
    let scheme = obj.get("scheme")?.as_str()?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let path = obj.get("path")?.as_str()?;
    let authority = obj.get("authority").and_then(Value::as_str).unwrap_or("");

    if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
        #[cfg(windows)]
        {
            let rest = path.replace('/', "\\");
            return Some(PathBuf::from(format!(r"\\{authority}{rest}")));
        }
        #[cfg(not(windows))]
        {
            return Some(PathBuf::from(format!("//{authority}{path}")));
        }
    }

    let b = path.as_bytes();
    if b.len() >= 3
        && b[0] == b'/'
        && b[1].is_ascii_alphabetic()
        && b[2] == b':'
        && (b.len() == 3 || b[3] == b'/')
    {
        let mut out = String::with_capacity(path.len() - 1);
        out.push((b[1] as char).to_ascii_uppercase());
        out.push(':');
        for ch in path[3..].chars() {
            #[cfg(windows)]
            out.push(if ch == '/' { '\\' } else { ch });
            #[cfg(not(windows))]
            out.push(ch);
        }
        return Some(PathBuf::from(out));
    }

    Some(PathBuf::from(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_roundtrip_spaces_and_vietnamese() {
        let p = Path::new("C:/fixture/a b/ti\u{1EBF}ng.rs");
        let v = file_uri(p);
        assert_eq!(v["$mid"], 1);
        assert_eq!(v["scheme"], "file");
        assert_eq!(v["authority"], "");
        assert_eq!(v["path"], "/c:/fixture/a b/ti\u{1EBF}ng.rs");
        assert_eq!(
            v["external"],
            "file:///c%3A/fixture/a%20b/ti%E1%BA%BFng.rs"
        );
        assert_eq!(uri_path(&v).as_deref(), Some(p));
    }

    #[test]
    fn uri_path_rejects_non_file_scheme() {
        let v = json!({ "scheme": "untitled", "path": "/Untitled-1" });
        assert_eq!(uri_path(&v), None);
    }

    #[test]
    fn file_uri_strips_windows_extended_prefix() {
        let v = file_uri(Path::new(r"\\?\C:\fixture\a b\x.rs"));
        assert_eq!(v["path"], "/c:/fixture/a b/x.rs");
        assert_eq!(v["external"], "file:///c%3A/fixture/a%20b/x.rs");
    }
}
