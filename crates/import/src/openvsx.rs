use crate::engine::is_engine_valid;
use crate::gallery::asset;
use crate::install::{Installed, extract, live_folders};
use edoctsur_extensions::CODE_OSS_VERSION;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read};
use std::path::Path;
use std::time::Duration;

const OPEN_VSX_API: &str = "https://open-vsx.org/api";
const TARGET_PLATFORM: &str = "win32-x64";
const MAX_VSIX_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtAction {
    Install,
    Covered(&'static str),
    MicrosoftOnly(Option<&'static str>),
}

/// Classifies an extension id (`publisher.name`, case-insensitive) into install,
/// covered by a built-in LSP server, or Microsoft-only (with optional open replacement).
pub fn classify(id: &str) -> ExtAction {
    let id = id.to_ascii_lowercase();

    for &(covered_id, builtin) in edoctsur_extensions::BUILTIN_COVERED {
        if id == covered_id {
            return ExtAction::Covered(builtin);
        }
    }

    match id.as_str() {
        "ms-python.vscode-pylance" => {
            return ExtAction::MicrosoftOnly(Some("basedpyright (built in)"));
        }
        "ms-vscode.cpptools" | "ms-vscode.cpptools-extension-pack" => {
            return ExtAction::MicrosoftOnly(Some("clangd (built in)"));
        }
        "ms-vscode.vscode-settings-sync" => return ExtAction::MicrosoftOnly(None),
        _ => {}
    }

    if id.starts_with("ms-vscode-remote.")
        || id.starts_with("ms-vscode.remote-")
        || id.starts_with("ms-vsliveshare.")
        || id.starts_with("github.copilot")
    {
        return ExtAction::MicrosoftOnly(None);
    }

    ExtAction::Install
}

/// Returns true if `<ext_dir>` contains a folder `<id>-<version>[-<platform>]` with a `package.json`
/// that isn't listed in `.obsolete`.
/// Matches Code-OSS `vs/platform/extensionManagement/common/extensionManagementUtil.ts:30,55-57`.
pub fn installed(ext_dir: &Path, id: &str) -> bool {
    !live_folders(ext_dir, id).is_empty()
}

/// Performs an HTTP GET with a 30 s timeout and a generic User-Agent.
pub fn http_get(url: &str) -> Result<Vec<u8>, String> {
    http_get_limited(url, MAX_VSIX_BYTES)
}

/// Performs an HTTP GET, rejecting responses over `max_bytes` before or while reading the body.
pub fn http_get_limited(url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("edoctsur")
        .build();
    let agent: ureq::Agent = config.into();
    let mut resp = agent.get(url).call().map_err(|e| match e {
        ureq::Error::StatusCode(code) => format!("HTTP {code}"),
        other => other.to_string(),
    })?;
    if let Some(len) = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        && len > max_bytes
    {
        return Err(format!("Response exceeds limit of {max_bytes} bytes."));
    }
    let mut reader = resp.body_mut().as_reader().take(max_bytes.saturating_add(1));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = reader.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() as u64 > max_bytes {
            return Err(format!("Response exceeds limit of {max_bytes} bytes."));
        }
    }
    Ok(buf)
}

/// Performs an HTTP POST for the Code-OSS gallery query endpoint.
pub fn http_post(url: &str, body: &[u8]) -> Result<Vec<u8>, String> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("edoctsur")
        .build();
    let agent: ureq::Agent = config.into();
    let mut resp = agent
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json;api-version=3.0-preview.1")
        .send(body)
        .map_err(|e| match e {
            ureq::Error::StatusCode(code) => format!("HTTP {code}"),
            other => other.to_string(),
        })?;
    resp.body_mut()
        .with_config()
        .limit(MAX_VSIX_BYTES)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

/// A version of an extension on Open VSX.
#[derive(Clone, Debug, PartialEq)]
pub struct Meta {
    pub id: String,
    pub version: String,
    pub download: String,
    pub sha256: Option<String>,
    pub manifest: String,
    pub target_platform: Option<String>,
    /// When this version was published (ISO 8601).
    pub published: Option<String>,
    pub pre_release: bool,
    /// The publisher's display name, when the answer gives one other than the namespace.
    pub publisher_name: Option<String>,
}

/// What Open VSX knows about one extension: every version this build can install, newest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub versions: Vec<Meta>,
    pub verified: bool,
    pub downloads: u64,
    pub rating: Option<f32>,
}

/// Lists `id`'s builds for this platform, then the universal ones.
/// Matches Code-OSS `getAllCompatibleVersions`, as "Install Specific Version..." uses it.
pub fn listing(id: &str, fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Result<Listing, String> {
    let (id, namespace, name) = split_id(id)?;
    let query_id = format!("{namespace}.{name}").replace('+', "%2B");
    let mut listing = Listing::default();
    for platform in [TARGET_PLATFORM, "universal"] {
        let mut offset = 0;
        loop {
            let page = query_versions(&query_id, platform, offset, fetch)?;
            let versions = page["extensions"]
                .as_array()
                .ok_or("Invalid Open VSX metadata: no extensions.")?;
            for version in versions {
                listing.verified |= version["verified"] == true;
                listing.downloads = listing.downloads.max(version["downloadCount"].as_u64().unwrap_or(0));
                listing.rating = listing.rating.or(version["averageRating"].as_f64().map(|r| r as f32));
                if compatible(version)
                    && let Ok(found) = meta(id.clone(), version)
                    && !listing.versions.iter().any(|m| m.version == found.version)
                {
                    listing.versions.push(found);
                }
            }
            offset += versions.len() as u64;
            if versions.is_empty() || offset >= page["totalSize"].as_u64().unwrap_or(0) {
                break;
            }
        }
    }
    Ok(listing)
}

/// `(id, namespace, name)`, lowercased and safe to put in a URL.
fn split_id(id: &str) -> Result<(String, String, String), String> {
    let id_lower = id.to_ascii_lowercase();
    match id_lower.split_once('.') {
        Some((namespace, name))
            if is_safe_segment(namespace)
                && is_safe_segment(name)
                && !id_lower.contains(['?', '#', '%', '&']) =>
        {
            let (namespace, name) = (namespace.to_string(), name.to_string());
            Ok((id_lower, namespace, name))
        }
        _ => Err(format!("Invalid extension id: {id}")),
    }
}

fn compatible(version: &Value) -> bool {
    version["engines"]["vscode"]
        .as_str()
        .is_none_or(|engine| engine.is_empty() || is_engine_valid(engine))
}

/// One page of every version of an extension; only this lists `preRelease` per version.
fn query_versions(
    query_id: &str,
    platform: &str,
    offset: u64,
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Value, String> {
    let url = format!(
        "{OPEN_VSX_API}/v2/-/query?extensionId={query_id}&includeAllVersions=true\
         &targetPlatform={platform}&size=1000&offset={offset}"
    );
    serde_json::from_slice(&fetch(&url)?).map_err(|e| format!("Invalid Open VSX metadata: {e}"))
}

/// The version of `id` to install: the newest release, or with `pre_release` the newest of all.
pub fn latest(
    id: &str,
    pre_release: bool,
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Meta, String> {
    newest(id, &|| Ok(pre_release), fetch)
}

/// As `latest`; `pre_release` is only asked when the newest of all is a pre-release or doesn't fit
/// this `engines.vscode`, and its error fails the lookup.
/// Matches Code-OSS `abstractExtensionManagementService.ts:708-790`.
pub(crate) fn newest(
    id: &str,
    pre_release: &dyn Fn() -> Result<bool, String>,
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Meta, String> {
    let (id_lower, namespace, name) = split_id(id)?;
    let json = |url: &str| -> Result<Value, String> {
        serde_json::from_slice(&fetch(url)?).map_err(|e| format!("Invalid Open VSX metadata: {e}"))
    };

    let plain_url = format!("{OPEN_VSX_API}/{namespace}/{name}");
    let (top, platforms): (Value, &[&str]) = match json(&format!("{plain_url}/{TARGET_PLATFORM}")) {
        Ok(top) => (top, &[TARGET_PLATFORM, "universal"]),
        Err(err) if is_not_found(&err) => match json(&plain_url) {
            // Without a build for this platform, the plain URL can answer with another's.
            Ok(top) if target_platform(&top).is_some() => {
                return Err(format!(
                    "The '{id_lower}' extension is not available in edoctsur for the Windows 64 bit platform."
                ));
            }
            Ok(top) => (top, &["universal"]),
            Err(err) if is_not_found(&err) => return Err("Not found on Open VSX.".into()),
            Err(err) => return Err(err),
        },
        Err(err) => return Err(err),
    };
    let (top_pre, top_ok) = (top["preRelease"] == true, compatible(&top));
    if top_ok && !top_pre {
        return meta(id_lower, &top);
    }
    let pre_release = pre_release()?;
    if top_ok && pre_release {
        return meta(id_lower, &top);
    }

    // The newest one that fits is somewhere below; only the query lists `preRelease` per version.
    let named = publisher_name(&id_lower, &top);
    // shortcut: platform builds are searched before universal ones, so a history that moved
    // from platform builds to universal ones gives the older release; compare both then.
    let query_id = format!("{namespace}.{name}").replace('+', "%2B");
    let mut has_release = !top_pre;
    for platform in platforms {
        let mut offset = 0;
        loop {
            let page = query_versions(&query_id, platform, offset, fetch)?;
            let versions = page["extensions"]
                .as_array()
                .ok_or("Invalid Open VSX metadata: no extensions.")?;
            // Newest first.
            for version in versions {
                let release = version["preRelease"] != true;
                has_release |= release;
                if (release || pre_release) && compatible(version) {
                    return meta(id_lower, version).map(|found| Meta { publisher_name: named, ..found });
                }
            }
            offset += versions.len() as u64;
            if versions.is_empty() || offset >= page["totalSize"].as_u64().unwrap_or(0) {
                break;
            }
        }
    }
    if !pre_release && !has_release {
        let display_name = top["displayName"].as_str().unwrap_or(&id_lower);
        return Err(format!(
            "Can't install release version of '{display_name}' extension because it has no release version."
        ));
    }
    Err(format!(
        "Can't install '{id_lower}' extension because it is not compatible with the current version of edoctsur (version {CODE_OSS_VERSION})."
    ))
}

/// The platform a build is specific to; `None` for a universal one.
fn target_platform(meta: &Value) -> Option<String> {
    meta["targetPlatform"]
        .as_str()
        .filter(|tp| {
            !tp.is_empty()
                && !tp.eq_ignore_ascii_case("universal")
                && !tp.eq_ignore_ascii_case("undefined")
        })
        .map(str::to_ascii_lowercase)
}

/// `namespaceDisplayName`, unless it only repeats the namespace, as the version list does.
pub(crate) fn publisher_name(id: &str, meta: &Value) -> Option<String> {
    let namespace = id.split('.').next().unwrap_or(id);
    meta["namespaceDisplayName"]
        .as_str()
        .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case(namespace))
        .map(str::to_string)
}

fn meta(id: String, meta: &Value) -> Result<Meta, String> {
    let version = meta["version"]
        .as_str()
        .filter(|v| is_safe_segment(v))
        .ok_or_else(|| "Open VSX metadata missing valid version.".to_string())?;
    let file = |key: &str| {
        meta["files"][key]
            .as_str()
            .filter(|u| !u.is_empty())
            .map(str::to_string)
    };
    let download =
        file("download").ok_or_else(|| "Open VSX metadata missing download URL.".to_string())?;
    Ok(Meta {
        version: version.to_string(),
        download,
        sha256: file("sha256"),
        manifest: file("manifest").unwrap_or_default(),
        target_platform: target_platform(meta),
        published: meta["timestamp"].as_str().map(str::to_string),
        pre_release: meta["preRelease"] == true,
        publisher_name: publisher_name(&id, meta),
        id,
    })
}

/// Downloads, checks and installs `meta` into `<ext_dir>/<id>-<version>[-<platform>]`.
/// Matches Code-OSS `vs/platform/extensionManagement/common/extensionManagementUtil.ts:55-57`,
/// `vs/platform/extensionManagement/node/extensionManagementService.ts:646-687`, and
/// `vs/base/node/zip.ts:144-156`.
pub fn install_meta(
    meta: &Meta,
    ext_dir: &Path,
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Installed, String> {
    let vsix = asset(&meta.download, fetch)?;
    if let Some(url) = &meta.sha256 {
        // The published file is the hex digest, optionally followed by a file name.
        let published = asset(url, fetch)?;
        let actual = format!("{:x}", Sha256::digest(&vsix));
        if !String::from_utf8_lossy(&published)
            .split_whitespace()
            .next()
            .is_some_and(|expected| expected.eq_ignore_ascii_case(&actual))
        {
            return Err("The downloaded extension is corrupt.".into());
        }
    }
    extract(
        Cursor::new(vsix),
        ext_dir,
        meta.target_platform.as_deref(),
        Some((&meta.id, &meta.version)),
    )
}

fn is_not_found(err: &str) -> bool {
    err.contains("404")
}

pub(crate) fn is_safe_segment(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\', ':', '\0'])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::fs;
    use std::io::Write;
    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;

    pub(crate) fn build_vsix(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();
            for &(name, data) in entries {
                writer.start_file(name, opts).unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap();
        }
        buf.into_inner()
    }

    fn install(
        id: &str,
        ext_dir: &Path,
        fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    ) -> Result<String, String> {
        let meta = latest(id, false, fetch)?;
        Ok(install_meta(&meta, ext_dir, fetch)?.version)
    }

    const WIN: &str = "https://open-vsx.org/api/acme/demo/win32-x64";
    const PLAIN: &str = "https://open-vsx.org/api/acme/demo";

    fn list(platform: &str, offset: u32) -> String {
        format!(
            "https://open-vsx.org/api/v2/-/query?extensionId=acme.demo&includeAllVersions=true\
             &targetPlatform={platform}&size=1000&offset={offset}"
        )
    }

    fn build(version: &str, pre_release: bool, platform: &str) -> String {
        format!(
            r#"{{"displayName":"Demo","version":"{version}","preRelease":{pre_release},
                "targetPlatform":"{platform}",
                "files":{{"download":"https://open-vsx.org/api/f/{version}.vsix"}}}}"#
        )
    }

    fn page(total: u32, items: &[String]) -> String {
        format!(
            r#"{{"totalSize":{total},"extensions":[{}]}}"#,
            items.join(",")
        )
    }

    /// Serves the listed URLs, every other one a 404, and records what was asked.
    fn recorded<'a>(
        pages: &'a [(&str, String)],
        asked: &'a RefCell<Vec<String>>,
    ) -> impl Fn(&str) -> Result<Vec<u8>, String> + 'a {
        move |url| {
            asked.borrow_mut().push(url.to_string());
            pages
                .iter()
                .find(|(page, _)| *page == url)
                .map(|(_, body)| body.clone().into_bytes())
                .ok_or_else(|| "HTTP 404".into())
        }
    }

    #[test]
    fn a_release_on_top_needs_no_version_list() {
        let asked = RefCell::new(Vec::new());
        let pages = [(PLAIN, build("2.0.0", false, "universal"))];
        let fetch = recorded(&pages, &asked);
        let meta = newest("acme.demo", &|| panic!("channel asked"), &fetch).unwrap();
        assert_eq!(meta.version, "2.0.0");
        assert_eq!(asked.take(), [WIN, PLAIN]);
    }

    #[test]
    fn the_publisher_name_comes_from_the_top_answer_not_the_version_list() {
        let asked = RefCell::new(Vec::new());
        let versions = list("universal", 0);
        let named = |name: &str, version: String| version.replacen('{', &format!(r#"{{"namespaceDisplayName":"{name}","#), 1);
        let empty = list("win32-x64", 0);
        let pages = [
            (&*empty, page(0, &[])),
            (PLAIN, named("Acme Co", build("3.0.0", true, "universal"))),
            (&*versions, page(2, &[build("3.0.0", true, "universal"), named("acme", build("1.5.0", false, "universal"))])),
        ];
        let fetch = recorded(&pages, &asked);
        let meta = latest("acme.demo", false, &fetch).unwrap();
        assert_eq!((meta.version.as_str(), meta.publisher_name.as_deref()), ("1.5.0", Some("Acme Co")));
        // The list repeats the namespace, which says nothing.
        assert_eq!(listing("acme.demo", &fetch).unwrap().versions[0].publisher_name, None);
    }

    #[test]
    fn pre_release_on_top_gives_the_newest_release() {
        let asked = RefCell::new(Vec::new());
        let versions = list("universal", 0);
        let pages = [
            (PLAIN, build("3.0.0", true, "universal")),
            (
                &*versions,
                page(
                    3,
                    &[
                        build("3.0.0", true, "universal"),
                        build("1.5.0", false, "universal"),
                        build("1.4.0", false, "universal"),
                    ],
                ),
            ),
        ];
        let fetch = recorded(&pages, &asked);
        let meta = latest("Acme.Demo", false, &fetch).unwrap();
        assert_eq!(meta.version, "1.5.0");
        assert_eq!(meta.id, "acme.demo");
        assert_eq!(meta.download, "https://open-vsx.org/api/f/1.5.0.vsix");
        assert_eq!(meta.target_platform, None);
        assert_eq!(asked.take(), [WIN, PLAIN, &list("universal", 0)]);

        // Asked for explicitly: the newest of all, without the list.
        assert_eq!(latest("acme.demo", true, &fetch).unwrap().version, "3.0.0");
        assert_eq!(asked.take(), [WIN, PLAIN]);
    }

    #[test]
    fn release_found_on_a_later_page_of_the_platform() {
        let asked = RefCell::new(Vec::new());
        let pre = build("3.0.0", true, "win32-x64");
        let (first, second) = (list("win32-x64", 0), list("win32-x64", 2));
        let pages = [
            (WIN, pre.clone()),
            (&*first, page(3, &[pre.clone(), pre.clone()])),
            (&*second, page(3, &[build("1.0.0", false, "win32-x64")])),
        ];
        let meta = latest("acme.demo", false, &recorded(&pages, &asked)).unwrap();
        assert_eq!(meta.version, "1.0.0");
        assert_eq!(meta.target_platform.as_deref(), Some("win32-x64"));
        assert_eq!(
            asked.take(),
            [WIN, &list("win32-x64", 0), &list("win32-x64", 2)]
        );
    }

    #[test]
    fn universal_release_used_when_the_platform_has_none() {
        let asked = RefCell::new(Vec::new());
        let pre = build("3.0.0", true, "win32-x64");
        let (platform, universal) = (list("win32-x64", 0), list("universal", 0));
        let pages = [
            (WIN, pre.clone()),
            (&*platform, page(1, std::slice::from_ref(&pre))),
            (&*universal, page(1, &[build("2.0.0", false, "universal")])),
        ];
        let meta = latest("acme.demo", false, &recorded(&pages, &asked)).unwrap();
        assert_eq!(meta.version, "2.0.0");
        assert_eq!(asked.borrow().len(), 3);
    }

    #[test]
    fn no_release_version_at_all() {
        let asked = RefCell::new(Vec::new());
        let pre = build("0.1.0", true, "universal");
        let versions = list("universal", 0);
        let pages = [
            (PLAIN, pre.clone()),
            (&*versions, page(1, std::slice::from_ref(&pre))),
        ];
        let fetch = recorded(&pages, &asked);
        assert_eq!(
            latest("acme.demo", false, &fetch),
            Err("Can't install release version of 'Demo' extension because it has no release version.".into())
        );
        assert_eq!(latest("acme.demo", true, &fetch).unwrap().version, "0.1.0");
    }

    fn engine_build(version: &str, pre_release: bool, engine: &str) -> String {
        build(version, pre_release, "universal")
            .replacen('{', &format!(r#"{{"engines":{{"vscode":"{engine}"}},"#), 1)
    }

    #[test]
    fn newest_compatible_version_is_picked() {
        let asked = RefCell::new(Vec::new());
        let versions = list("universal", 0);
        let top = engine_build("3.0.0", false, "^1.200.0");
        let pages = [
            (PLAIN, top.clone()),
            (
                &*versions,
                page(
                    3,
                    &[
                        top.clone(),
                        engine_build("2.5.0", true, "^1.100.0"),
                        engine_build("2.0.0", false, "^1.100.0"),
                    ],
                ),
            ),
        ];
        let fetch = recorded(&pages, &asked);
        assert_eq!(latest("acme.demo", false, &fetch).unwrap().version, "2.0.0");
        assert_eq!(latest("acme.demo", true, &fetch).unwrap().version, "2.5.0");
    }

    #[test]
    fn no_compatible_version_at_all() {
        let asked = RefCell::new(Vec::new());
        let versions = list("universal", 0);
        let top = engine_build("3.0.0", false, "^1.200.0");
        let pages = [
            (PLAIN, top.clone()),
            (&*versions, page(1, std::slice::from_ref(&top))),
        ];
        assert_eq!(
            latest("acme.demo", false, &recorded(&pages, &asked)),
            Err("Can't install 'acme.demo' extension because it is not compatible with the current version of edoctsur (version 1.143.1).".into())
        );
    }

    #[test]
    fn another_platforms_build_refused() {
        let asked = RefCell::new(Vec::new());
        let pages = [(PLAIN, build("1.0.0", false, "alpine-arm64"))];
        assert_eq!(
            latest("acme.demo", false, &recorded(&pages, &asked)),
            Err("The 'acme.demo' extension is not available in edoctsur for the Windows 64 bit platform.".into())
        );
    }

    #[test]
    #[ignore = "network"]
    fn live_gitlens_newest_release() {
        let requests = std::cell::Cell::new(0);
        let fetch = |url: &str| {
            requests.set(requests.get() + 1);
            http_get(url)
        };
        let release = latest("eamodio.gitlens", false, &fetch).unwrap();
        let release_requests = requests.replace(0);
        let pre = latest("eamodio.gitlens", true, &fetch).unwrap();
        println!(
            "release {} in {release_requests} requests, pre-release {} in {} requests",
            release.version,
            pre.version,
            requests.get()
        );
        assert_ne!(release.version, pre.version);
    }

    #[test]
    fn listing_merges_platforms_and_drops_incompatible() {
        let fetch = |url: &str| -> Result<Vec<u8>, String> {
            let version = |v: &str, engine: &str| {
                serde_json::json!({"version": v, "verified": true, "engines": {"vscode": engine},
                    "files": {"download": format!("https://open-vsx.org/api/a/b/{v}.vsix")}})
            };
            let versions = if url.contains("targetPlatform=win32-x64") {
                vec![version("3.0.0", "^99.0.0"), version("2.0.0", "^1.0.0")]
            } else {
                vec![version("2.0.0", "^1.0.0"), version("1.0.0", "*")]
            };
            let page = serde_json::json!({"totalSize": versions.len(), "extensions": versions});
            Ok(page.to_string().into_bytes())
        };
        let listing = listing("A.b", &fetch).unwrap();
        let versions: Vec<&str> = listing.versions.iter().map(|m| m.version.as_str()).collect();
        assert_eq!(versions, ["2.0.0", "1.0.0"]);
        assert!(listing.verified);
        assert_eq!(listing.versions[0].id, "a.b");
    }

    #[test]
    fn classify_table() {
        assert_eq!(
            classify("rust-lang.rust-analyzer"),
            ExtAction::Covered("rust-analyzer")
        );
        assert_eq!(
            classify("llvm-vs-code-extensions.vscode-clangd"),
            ExtAction::Covered("clangd")
        );
        assert_eq!(classify("golang.go"), ExtAction::Covered("gopls"));
        assert_eq!(
            classify("detachhead.basedpyright"),
            ExtAction::Covered("basedpyright")
        );
        assert_eq!(
            classify("ms-vscode.powershell"),
            ExtAction::Covered("PowerShellEditorServices")
        );
        // Case-insensitive matching.
        assert_eq!(
            classify("Rust-Lang.Rust-Analyzer"),
            ExtAction::Covered("rust-analyzer")
        );

        assert_eq!(
            classify("ms-python.vscode-pylance"),
            ExtAction::MicrosoftOnly(Some("basedpyright (built in)"))
        );
        assert_eq!(
            classify("ms-vscode.cpptools"),
            ExtAction::MicrosoftOnly(Some("clangd (built in)"))
        );
        assert_eq!(
            classify("ms-vscode.cpptools-extension-pack"),
            ExtAction::MicrosoftOnly(Some("clangd (built in)"))
        );
        assert_eq!(
            classify("ms-vscode-remote.remote-ssh"),
            ExtAction::MicrosoftOnly(None)
        );
        assert_eq!(
            classify("ms-vscode.remote-explorer"),
            ExtAction::MicrosoftOnly(None)
        );
        assert_eq!(
            classify("ms-vsliveshare.vsliveshare"),
            ExtAction::MicrosoftOnly(None)
        );
        assert_eq!(classify("github.copilot"), ExtAction::MicrosoftOnly(None));
        assert_eq!(
            classify("github.copilot-chat"),
            ExtAction::MicrosoftOnly(None)
        );
        assert_eq!(
            classify("ms-vscode.vscode-settings-sync"),
            ExtAction::MicrosoftOnly(None)
        );

        assert_eq!(classify("redhat.java"), ExtAction::Install);
    }

    #[test]
    fn installs_into_versioned_folder() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");
        let vsix = build_vsix(&[
            (
                "extension/package.json",
                br#"{"publisher":"a","name":"b","version":"1.2.3"}"#,
            ),
            ("extension/themes/t.json", br#"{"name":"T"}"#),
            ("[Content_Types].xml", b"<Types/>"),
        ]);

        let responses: HashMap<&str, Result<Vec<u8>, String>> = HashMap::from([
            (
                "https://open-vsx.org/api/a/b/win32-x64",
                Err("HTTP 404".into()),
            ),
            (
                "https://open-vsx.org/api/a/b",
                Ok(br#"{"version":"1.2.3","targetPlatform":"universal","files":{"download":"https://open-vsx.org/api/f/a.b-1.2.3.vsix"}}"#.to_vec()),
            ),
            (
                "https://open-vsx.org/api/f/a.b-1.2.3.vsix",
                Ok(vsix),
            ),
        ]);

        assert!(!installed(&ext_dir, "a.b"));
        let version = install("a.b", &ext_dir, &|url| {
            responses
                .get(url)
                .cloned()
                .unwrap_or_else(|| Err(format!("unexpected url {url}")))
        })
        .unwrap();
        assert_eq!(version, "1.2.3");

        let folder = ext_dir.join("a.b-1.2.3");
        assert!(folder.join("package.json").is_file());
        assert!(folder.join("themes").join("t.json").is_file());
        assert!(!folder.join("[Content_Types].xml").exists());
        assert!(installed(&ext_dir, "a.b"));
    }

    #[test]
    fn platform_build_preferred() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");
        let win_vsix = build_vsix(&[
            (
                "extension/package.json",
                br#"{"publisher":"a","name":"b","version":"1.2.3"}"#,
            ),
            ("extension/bin/tool.exe", b"win"),
        ]);
        let uni_vsix = build_vsix(&[
            (
                "extension/package.json",
                br#"{"publisher":"c","name":"d","version":"2.0.0"}"#,
            ),
            ("extension/index.js", b"uni"),
        ]);

        let responses: HashMap<&str, Result<Vec<u8>, String>> = HashMap::from([
            (
                "https://open-vsx.org/api/a/b/win32-x64",
                Ok(br#"{"version":"1.2.3","targetPlatform":"win32-x64","files":{"download":"https://open-vsx.org/api/f/a.b-win.vsix"}}"#.to_vec()),
            ),
            (
                "https://open-vsx.org/api/f/a.b-win.vsix",
                Ok(win_vsix),
            ),
            (
                "https://open-vsx.org/api/c/d/win32-x64",
                Err("HTTP 404".into()),
            ),
            (
                "https://open-vsx.org/api/c/d",
                Ok(br#"{"version":"2.0.0","targetPlatform":"universal","files":{"download":"https://open-vsx.org/api/f/c.d-uni.vsix"}}"#.to_vec()),
            ),
            (
                "https://open-vsx.org/api/f/c.d-uni.vsix",
                Ok(uni_vsix),
            ),
        ]);
        let fetch = |url: &str| {
            responses
                .get(url)
                .cloned()
                .unwrap_or_else(|| Err(format!("unexpected url {url}")))
        };

        assert_eq!(install("a.b", &ext_dir, &fetch).unwrap(), "1.2.3");
        let win_dir = ext_dir.join("a.b-1.2.3-win32-x64");
        assert!(win_dir.join("package.json").is_file());
        assert_eq!(
            fs::read(win_dir.join("bin").join("tool.exe")).unwrap(),
            b"win"
        );
        assert!(installed(&ext_dir, "a.b"));

        assert_eq!(install("c.d", &ext_dir, &fetch).unwrap(), "2.0.0");
        let uni_dir = ext_dir.join("c.d-2.0.0");
        assert!(uni_dir.join("package.json").is_file());
        assert_eq!(fs::read(uni_dir.join("index.js")).unwrap(), b"uni");
        assert!(installed(&ext_dir, "c.d"));
    }

    #[test]
    fn zip_slip_refused() {
        for bad_name in ["extension/../../evil.txt", "/evil.txt", "C:\\evil.txt"] {
            let dir = tempdir().unwrap();
            let ext_dir = dir.path().join("extensions");
            let vsix = build_vsix(&[
                ("extension/package.json", br#"{"publisher":"a","name":"b"}"#),
                (bad_name, b"pwned"),
            ]);

            let responses: HashMap<&str, Result<Vec<u8>, String>> = HashMap::from([
                (
                    "https://open-vsx.org/api/a/b/win32-x64",
                    Err("HTTP 404".into()),
                ),
                (
                    "https://open-vsx.org/api/a/b",
                    Ok(br#"{"version":"1.0.0","targetPlatform":"universal","files":{"download":"https://open-vsx.org/api/f/bad.vsix"}}"#.to_vec()),
                ),
                ("https://open-vsx.org/api/f/bad.vsix", Ok(vsix)),
            ]);

            let res = install("a.b", &ext_dir, &|url| {
                responses
                    .get(url)
                    .cloned()
                    .unwrap_or_else(|| Err(format!("unexpected url {url}")))
            });
            assert!(res.is_err(), "expected error for {bad_name}");
            assert!(!dir.path().join("evil.txt").exists());
            if ext_dir.exists() {
                let entries: Vec<_> = fs::read_dir(&ext_dir).unwrap().collect();
                assert!(
                    entries.is_empty(),
                    "leftover entries for {bad_name}: {entries:?}"
                );
            }
        }
    }

    #[test]
    fn not_on_open_vsx() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");

        let res = install("no.such", &ext_dir, &|_| Err("HTTP 404".into()));
        assert_eq!(res, Err("Not found on Open VSX.".into()));
        assert!(!ext_dir.exists());
    }

    #[test]
    fn failed_download_leaves_nothing() {
        let dir = tempdir().unwrap();
        let ext_dir = dir.path().join("extensions");
        fs::create_dir_all(&ext_dir).unwrap();

        let responses: HashMap<&str, Result<Vec<u8>, String>> = HashMap::from([
            (
                "https://open-vsx.org/api/a/b/win32-x64",
                Err("HTTP 404".into()),
            ),
            (
                "https://open-vsx.org/api/a/b",
                Ok(br#"{"version":"1.0.0","targetPlatform":"universal","files":{"download":"https://open-vsx.org/api/f/a.b.vsix"}}"#.to_vec()),
            ),
            (
                "https://open-vsx.org/api/f/a.b.vsix",
                Err("connection reset".into()),
            ),
        ]);

        let res = install("a.b", &ext_dir, &|url| {
            responses
                .get(url)
                .cloned()
                .unwrap_or_else(|| Err(format!("unexpected url {url}")))
        });
        assert!(res.is_err());
        assert_eq!(fs::read_dir(&ext_dir).unwrap().count(), 0);
    }

    #[test]
    fn http_get_limited_rejects_oversize_content_length_before_reading_body() {
        use std::io::BufRead;
        use std::net::TcpListener;
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body_written = Arc::new(AtomicUsize::new(0));
        let sent = body_written.clone();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                line.clear();
            }
            // Advertise 20 MiB Content-Length and pause briefly before attempting body write.
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 20971520\r\nConnection: close\r\n\r\n");
            let _ = stream.flush();
            // Client should close before we send 20 MiB.
            let chunk = vec![b'x'; 65536];
            for _ in 0..320 {
                match stream.write(&chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        sent.fetch_add(n, Ordering::Relaxed);
                    }
                }
            }
        });

        let url = format!("http://{addr}/big.png");
        let err = http_get_limited(&url, 1024).unwrap_err();
        assert!(err.contains("1024"), "{err}");
        let _ = server.join();
        assert!(body_written.load(Ordering::Relaxed) < 20_971_520);
    }

    #[test]
    fn http_get_limited_stops_streaming_past_cap_without_content_length() {
        use std::io::BufRead;
        use std::net::TcpListener;
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body_written = Arc::new(AtomicUsize::new(0));
        let sent = body_written.clone();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                line.clear();
            }
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
            let chunk = vec![b'a'; 16384];
            // Attempt to stream 16 MiB without Content-Length.
            for _ in 0..1024 {
                match stream.write(&chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        sent.fetch_add(n, Ordering::Relaxed);
                    }
                }
            }
        });

        let url = format!("http://{addr}/stream.png");
        let err = http_get_limited(&url, 4096).unwrap_err();
        assert!(err.contains("4096"), "{err}");
        let _ = server.join();
        assert!(body_written.load(Ordering::Relaxed) < 16 * 1024 * 1024);
    }
}
