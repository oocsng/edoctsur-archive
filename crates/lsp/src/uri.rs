use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use lsp_types::Uri;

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

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub fn path_to_uri(path: &Path) -> Uri {
    let raw = path.to_string_lossy();
    let stripped = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        let slashed = unc.replace('\\', "/");
        let mut out = String::from("file://");
        percent_encode_path(&mut out, &slashed);
        return out.parse().expect("valid file URI");
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest
    } else {
        raw.as_ref()
    };

    if let Some(unc) = stripped.strip_prefix(r"\\") {
        let slashed = unc.replace('\\', "/");
        let mut out = String::from("file://");
        percent_encode_path(&mut out, &slashed);
        return out.parse().expect("valid file URI");
    }

    let bytes = stripped.as_bytes();
    let mut out = String::from("file://");
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        out.push('/');
        out.push((bytes[0] as char).to_ascii_lowercase());
        out.push_str("%3A");
        let rest = stripped[2..].replace('\\', "/");
        if !rest.is_empty() && !rest.starts_with('/') {
            out.push('/');
        }
        percent_encode_path(&mut out, &rest);
    } else {
        let slashed = stripped.replace('\\', "/");
        if !slashed.starts_with('/') {
            out.push('/');
        }
        percent_encode_path(&mut out, &slashed);
    }

    out.parse().expect("valid file URI")
}

pub fn uri_to_path(uri: &Uri) -> Option<PathBuf> {
    if !uri.scheme()?.as_str().eq_ignore_ascii_case("file") {
        return None;
    }

    let decoded = percent_decode(uri.path().as_str())?;

    if let Some(auth) = uri.authority() {
        let host = auth.as_str();
        if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
            let rest = decoded.replace('/', "\\");
            return Some(PathBuf::from(format!(r"\\{host}{rest}")));
        }
    }

    let bytes = decoded.as_bytes();
    if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || bytes[3] == b'/')
    {
        let mut out = String::with_capacity(decoded.len() - 1);
        out.push((bytes[1] as char).to_ascii_uppercase());
        out.push(':');
        for ch in decoded[3..].chars() {
            out.push(if ch == '/' { '\\' } else { ch });
        }
        return Some(PathBuf::from(out));
    }

    Some(PathBuf::from(decoded))
}

pub fn normalize(uri: &Uri) -> Uri {
    uri_to_path(uri)
        .map(|p| path_to_uri(&p))
        .unwrap_or_else(|| uri.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn uris_round_trip_spaces_hash_percent_and_vietnamese() {
        for p in [r"D:\vsc projects\a.rs", r"C:\x\a#b%c.rs", r"C:\x\tiếng việt.rs"] {
            assert_eq!(
                uri_to_path(&path_to_uri(Path::new(p))).unwrap(),
                PathBuf::from(p)
            );
        }
        assert_eq!(
            path_to_uri(Path::new(r"D:\vsc projects\a.rs")).as_str(),
            "file:///d%3A/vsc%20projects/a.rs"
        );
    }

    #[test]
    fn server_uri_with_upper_case_drive_normalizes_to_ours() {
        let ours = path_to_uri(Path::new(r"D:\vsc projects\a.rs"));
        assert_eq!(
            normalize(&"file:///D:/vsc%20projects/a.rs".parse().unwrap()),
            ours
        );
    }
}
