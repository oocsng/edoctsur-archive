//! Minimal UriComponents JSON for local files, as the ext host revives them.
use serde_json::{json, Value};
use std::path::Path;

pub fn file_uri(path: &Path) -> Value {
    let mut p = path.to_string_lossy().replace('\\', "/");
    let b = p.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        p = format!("/{}{}", b[0].to_ascii_lowercase() as char, &p[1..]);
    }
    json!({ "$mid": 1, "scheme": "file", "authority": "", "path": p })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uri_lowercases_drive_and_keeps_spaces() {
        let v = file_uri(Path::new(r"D:\vsc projects\edoctsur\.cache\ext\x"));
        assert_eq!(v["scheme"], "file");
        assert_eq!(v["path"], "/d:/vsc projects/edoctsur/.cache/ext/x");
    }

    #[test]
    fn file_uri_non_ascii_and_no_drive() {
        let v = file_uri(Path::new("/home/tiếng việt/x"));
        assert_eq!(v["path"], "/home/tiếng việt/x");
        assert_eq!(v["authority"], "");
    }
}
