//! Open VSX gallery: search, details, text assets, icons and the update check.
//! Every call blocks: run it off the UI thread and pass the HTTP client as `fetch`.

use crate::openvsx::{Meta, newest, publisher_name};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

const API: &str = "https://open-vsx.org/api";
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_ICON_BYTES: usize = 1024 * 1024;

pub type Fetch<'a> = dyn Fn(&str) -> Result<Vec<u8>, String> + 'a;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Relevance,
    Downloads,
    Rating,
    Updated,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GalleryExt {
    /// `namespace.name`, in the gallery's casing: compare ignoring case.
    pub id: String,
    pub display_name: String,
    pub description: String,
    pub version: String,
    pub publisher: String,
    /// What is shown for `publisher`: its display name, else the namespace.
    pub publisher_name: String,
    pub verified: bool,
    pub downloads: u64,
    pub rating: Option<f32>,
    pub reviews: u32,
    pub icon: Option<String>,
    pub deprecated: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Details {
    pub ext: GalleryExt,
    pub readme: Option<String>,
    pub changelog: Option<String>,
    pub manifest: Option<String>,
    pub license_url: Option<String>,
    pub license: Option<String>,
    pub sponsor: Option<String>,
    pub repository: Option<String>,
    pub homepage: Option<String>,
    pub published_by: String,
    pub categories: Vec<String>,
    pub tags: Vec<String>,
    /// `extensionDependencies` as ids.
    pub dependencies: Vec<String>,
    /// `extensionPack` as ids.
    pub bundled: Vec<String>,
    /// RFC 3339, as published.
    pub updated: String,
    pub size: Option<u64>,
    pub pre_release: bool,
}

/// One page of results and the total number of matches, when the gallery reports it.
pub fn search(
    query: &str,
    category: Option<&str>,
    sort: Sort,
    offset: u32,
    size: u32,
    fetch: &Fetch<'_>,
) -> Result<(Vec<GalleryExt>, Option<u32>), String> {
    let sort = match sort {
        Sort::Relevance => "relevance",
        Sort::Downloads => "downloadCount",
        Sort::Rating => "rating",
        Sort::Updated => "timestamp",
    };
    let mut url = format!(
        "{API}/-/search?query={}&size={size}&offset={offset}&sortBy={sort}&sortOrder=desc",
        percent_encode(query)
    );
    if let Some(category) = category {
        url += &format!("&category={}", percent_encode(category));
    }
    let page = json(&url, fetch)?;
    let items = page["extensions"]
        .as_array()
        .ok_or("Invalid Open VSX metadata: no extensions.")?;
    let total = page["totalSize"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok());
    Ok((items.iter().filter_map(parse_ext).collect(), total))
}

pub fn details(id: &str, fetch: &Fetch<'_>) -> Result<Details, String> {
    let meta = json(&api_url(id)?, fetch)?;
    let ext = parse_ext(&meta).ok_or("Invalid Open VSX metadata: not an extension.")?;
    let file = |name: &str| string(&meta["files"][name]);
    Ok(Details {
        ext,
        readme: file("readme"),
        changelog: file("changelog"),
        manifest: file("manifest"),
        license_url: file("license"),
        license: string(&meta["license"]),
        sponsor: string(&meta["sponsorLink"]),
        repository: string(&meta["repository"]),
        homepage: string(&meta["homepage"]),
        published_by: string(&meta["publishedBy"]["loginName"]).unwrap_or_default(),
        categories: strings(&meta["categories"]),
        tags: strings(&meta["tags"]),
        dependencies: ids(&meta["dependencies"]),
        bundled: ids(&meta["bundledExtensions"]),
        updated: string(&meta["timestamp"]).unwrap_or_default(),
        // A platform-specific extension's plain URL can name another OS's build.
        size: meta["downloadSizes"]["win32-x64"].as_u64().or_else(|| {
            string(&meta["targetPlatform"])
                .and_then(|platform| meta["downloadSizes"][platform].as_u64())
        }),
        pre_release: meta["preRelease"] == true,
    })
}

/// Which channels `id` has: `(release, pre_release)`. The details answer names a `pre-release`
/// alias when there is one; only when the newest version is a pre-release are versions asked for a release.
pub fn channels(id: &str, fetch: &Fetch<'_>) -> Result<(bool, bool), String> {
    let meta = json(&api_url(id)?, fetch)?;
    if meta["preRelease"] != true {
        return Ok((true, !meta["allVersions"]["pre-release"].is_null()));
    }
    // shortcut: only the newest 20 versions are asked (about 55 KB). With no release among them and
    // more below, one is assumed to exist; "Install" then fails with Code-OSS's "no release version".
    let url = format!("{API}/v2/-/query?extensionId={}&includeAllVersions=true&size=20", percent_encode(id));
    let page = json(&url, fetch)?;
    let versions = page["extensions"].as_array().ok_or("Invalid Open VSX metadata: no extensions.")?;
    let more = page["totalSize"].as_u64().unwrap_or(0) > versions.len() as u64;
    Ok((more || versions.iter().any(|v| v["preRelease"] != true), true))
}

/// A readme, changelog, license or manifest.
pub fn text_asset(url: &str, fetch: &Fetch<'_>) -> Result<String, String> {
    Ok(String::from_utf8_lossy(&asset(url, fetch)?).into_owned())
}

/// A readme or changelog image, cached in `dir` on first use.
pub fn image_path(url: &str, dir: &Path, fetch: &Fetch<'_>) -> Result<PathBuf, String> {
    cached_image(url, dir, &|url| asset(url, fetch))
}

/// The same for an image a readme names on the web (a badge, a sponsor card): any host, https only.
pub fn web_image_path(url: &str, dir: &Path, fetch: &Fetch<'_>) -> Result<PathBuf, String> {
    if !url.starts_with("https://") {
        return Err(format!("Not an https URL: {url}"));
    }
    // shortcut: the 8 MiB limit is checked after the download, so only `fetch`'s own limit bounds
    // what a host can send; give `fetch` a size limit if that matters.
    cached_image(url, dir, fetch)
}

fn cached_image(url: &str, dir: &Path, fetch: &Fetch<'_>) -> Result<PathBuf, String> {
    let extension = url
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| ["png", "jpg", "jpeg", "gif", "svg", "webp"].contains(&e.as_str()))
        .unwrap_or_else(|| "png".into());
    let mut hasher = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(url, &mut hasher);
    let name = format!("{:x}.{extension}", std::hash::Hasher::finish(&hasher));
    let path = dir.join(&name);
    if path.is_file() {
        return Ok(path);
    }
    let bytes = fetch(url)?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("The image is larger than 8 MiB.".into());
    }
    // Renamed into place so a half-written file is never served from the cache.
    let partial = dir.join(format!("{name}.partial"));
    fs::create_dir_all(dir)
        .and_then(|()| fs::write(&partial, bytes))
        .and_then(|()| fs::rename(&partial, &path))
        .map_err(|e| format!("Failed to cache the image: {e}"))?;
    Ok(path)
}

/// The cached icon file, downloaded on first use.
pub fn icon_path(
    id: &str,
    version: &str,
    url: &str,
    cache_dir: &Path,
    fetch: &Fetch<'_>,
) -> Result<PathBuf, String> {
    if !is_safe_segment(id) || !is_safe_segment(version) {
        return Err(format!("Invalid extension id or version: {id} {version}"));
    }
    let extension = url
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| ["png", "jpg", "jpeg", "gif", "svg", "webp"].contains(&e.as_str()))
        .unwrap_or_else(|| "png".into());
    let dir = cache_dir.join(format!("{id}-{version}"));
    let path = dir.join(format!("icon.{extension}"));
    if path.is_file() {
        return Ok(path);
    }
    // shortcut: checked after the download, so only `fetch`'s own limit bounds it; give
    // `fetch` a size limit if icons ever need bounding sooner.
    let bytes = asset(url, fetch)?;
    if bytes.len() > MAX_ICON_BYTES {
        return Err("The extension icon is larger than 1 MiB.".into());
    }
    // Renamed into place so a half-written file is never served from the cache.
    let partial = dir.join("icon.partial");
    fs::create_dir_all(&dir)
        .and_then(|()| fs::write(&partial, bytes))
        .and_then(|()| fs::rename(&partial, &path))
        .map_err(|e| format!("Failed to cache the extension icon: {e}"))?;
    Ok(path)
}

/// What to install, with `install_meta`, for each installed `(id, version, pre_release)` that has a
/// newer version on its channel; the answer's `pre_release` is that channel. An id that can't be
/// checked is left out.
pub fn updates(installed: &[(String, String, bool)], fetch: &Fetch<'_>) -> Vec<Meta> {
    installed
        .iter()
        .filter_map(|(id, current, pre_release)| update_for(id, current, *pre_release, fetch))
        .collect()
}

fn update_for(id: &str, current: &str, pre_release: bool, fetch: &Fetch<'_>) -> Option<Meta> {
    let base = api_url(id).ok()?;
    // The installed channel: the one remembered, else the installed version's. One the gallery
    // doesn't know (a local VSIX) is a release; any other failure skips the id, so an update never
    // moves someone off pre-releases.
    let on_pre_release = || {
        if pre_release {
            return Ok(true);
        }
        if !is_safe_segment(current) {
            return Ok(false);
        }
        match json(&format!("{base}/{current}"), fetch) {
            Ok(installed) => Ok(installed["preRelease"] == true),
            Err(e) if e.contains("404") => Ok(false),
            Err(e) => Err(e),
        }
    };
    let mut meta = newest(id, &on_pre_release, fetch).ok()?;
    let (new, release) = version_key(&meta.version)?;
    if !release || (new, release) <= version_key(current)? {
        return None;
    }
    // A release taken on the pre-release channel stays on that channel.
    meta.pre_release = meta.pre_release || on_pre_release().ok()?;
    Some(meta)
}

/// `major.minor.patch[-pre][+build]` as a sortable key; a release sorts after its pre-releases.
fn version_key(version: &str) -> Option<([u64; 3], bool)> {
    let version = version.split('+').next()?;
    let (core, release) = match version.split_once('-') {
        Some((core, _)) => (core, false),
        None => (version, true),
    };
    let mut parts = core.split('.');
    let mut key = [0; 3];
    for number in &mut key {
        *number = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some((key, release))
}

fn api_url(id: &str) -> Result<String, String> {
    match id.split_once('.') {
        Some((namespace, name)) if is_safe_segment(namespace) && is_safe_segment(name) => {
            Ok(format!("{API}/{namespace}/{name}"))
        }
        _ => Err(format!("Invalid extension id: {id}")),
    }
}

/// Safe both as one URL segment and as one file name.
fn is_safe_segment(s: &str) -> bool {
    !matches!(s, "" | "." | "..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+~$".contains(&b))
}

fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn json(url: &str, fetch: &Fetch<'_>) -> Result<Value, String> {
    serde_json::from_slice(&fetch(url)?).map_err(|e| format!("Invalid Open VSX metadata: {e}"))
}

/// Asset URLs come from gallery JSON, so only the gallery's own are fetched.
pub(crate) fn asset(url: &str, fetch: &Fetch<'_>) -> Result<Vec<u8>, String> {
    if !url
        .strip_prefix(API)
        .is_some_and(|rest| rest.starts_with('/'))
    {
        return Err(format!("Not an Open VSX URL: {url}"));
    }
    fetch(url)
}

/// A deprecated extension: its name, and the replacement's `(name, id)`.
pub type Deprecation = (String, Option<(String, String)>);

/// What Open VSX says before `id` is installed; `None` when it isn't deprecated.
pub fn deprecation(id: &str, fetch: &Fetch<'_>) -> Result<Option<Deprecation>, String> {
    let meta = json(&api_url(id)?, fetch)?;
    if meta["deprecated"] != true {
        return Ok(None);
    }
    let name = string(&meta["displayName"]).or_else(|| string(&meta["name"])).unwrap_or_else(|| id.to_string());
    let replacement = &meta["replacement"];
    let replacement = string(&replacement["url"]).and_then(|url| {
        let id = url.split_once("/extension/")?.1.trim_end_matches('/').replace('/', ".");
        Some((string(&replacement["displayName"]).unwrap_or_else(|| id.clone()), id))
    });
    Ok(Some((name, replacement)))
}

fn parse_ext(item: &Value) -> Option<GalleryExt> {
    let namespace = string(&item["namespace"])?;
    let name = string(&item["name"])?;
    Some(GalleryExt {
        id: format!("{namespace}.{name}"),
        display_name: string(&item["displayName"]).unwrap_or(name),
        description: string(&item["description"]).unwrap_or_default(),
        version: string(&item["version"])?,
        publisher_name: publisher_name(&namespace, item).unwrap_or_else(|| namespace.clone()),
        publisher: namespace,
        verified: item["verified"] == true,
        downloads: item["downloadCount"].as_u64().unwrap_or(0),
        rating: item["averageRating"].as_f64().map(|r| r as f32),
        reviews: item["reviewCount"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0),
        icon: string(&item["files"]["icon"]),
        deprecated: item["deprecated"] == true,
    })
}

/// A non-empty string.
fn string(value: &Value) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(string)
        .collect()
}

/// `[{namespace, extension}]` as `namespace.extension` ids.
fn ids(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(format!(
                "{}.{}",
                string(&r["namespace"])?,
                string(&r["extension"])?
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use tempfile::tempdir;

    /// Serves the listed URLs; every other one is a 404.
    fn serve(pages: &[(&str, &str)]) -> impl Fn(&str) -> Result<Vec<u8>, String> {
        let pages: HashMap<String, String> = pages
            .iter()
            .map(|(url, body)| (url.to_string(), body.to_string()))
            .collect();
        move |url| {
            pages
                .get(url)
                .map(|body| body.clone().into_bytes())
                .ok_or_else(|| "HTTP 404".into())
        }
    }

    const SEARCH: &str = r#"{"offset":0,"totalSize":320,"extensions":[
        {"averageRating":4.5,"deprecated":false,"description":"Makes indentation easier to read",
         "displayName":"indent-rainbow","downloadCount":664821,"name":"indent-rainbow",
         "namespace":"fixture-pub","reviewCount":1,"timestamp":"2026-12-02T03:39:34.679178Z",
         "verified":true,"version":"8.4.0",
         "files":{"download":"https://open-vsx.org/api/fixture-pub/indent-rainbow/8.4.0/file/a.vsix",
                  "icon":"https://open-vsx.org/api/fixture-pub/indent-rainbow/8.4.0/file/icon.png"}},
        {"name":"bare","namespace":"Other-Pub","version":"0.0.1","deprecated":true,"files":{}},
        {"name":"no-version","namespace":"fixture-pub"}
    ]}"#;

    const DETAILS: &str = r#"{"namespace":"fixture-pub","name":"pack","version":"1.2.0",
        "displayName":"Fixture Pack","description":"A pack","downloadCount":10,"reviewCount":0,
        "verified":false,"deprecated":false,"preRelease":false,
        "timestamp":"2026-12-02T03:39:34.679178Z","targetPlatform":"alpine-arm64",
        "categories":["Other"],"tags":["rust"],"license":"MIT",
        "repository":"https://example.invalid/pack.git","homepage":"https://example.invalid/pack",
        "publishedBy":{"loginName":"fixture-owner"},
        "dependencies":[{"namespace":"fixture-pub","extension":"dep",
                         "url":"https://open-vsx.org/api/fixture-pub/dep"}],
        "bundledExtensions":[{"namespace":"fixture-pub","extension":"member",
                              "url":"https://open-vsx.org/api/fixture-pub/member"}],
        "downloadSizes":{"alpine-arm64":1,"win32-x64":21739},
        "files":{"download":"https://open-vsx.org/api/fixture-pub/pack/1.2.0/file/p.vsix",
                 "manifest":"https://open-vsx.org/api/fixture-pub/pack/1.2.0/file/package.json",
                 "readme":"https://open-vsx.org/api/fixture-pub/pack/1.2.0/file/readme.md",
                 "changelog":"https://open-vsx.org/api/fixture-pub/pack/1.2.0/file/changelog.md",
                 "license":"https://open-vsx.org/api/fixture-pub/pack/1.2.0/file/LICENSE.txt"}}"#;

    #[test]
    fn search_parses_items() {
        let asked = RefCell::new(Vec::new());
        let (items, total) = search("a b&c#\u{e9}", None, Sort::Downloads, 20, 10, &|url| {
            asked.borrow_mut().push(url.to_string());
            Ok(SEARCH.into())
        })
        .unwrap();
        assert_eq!(
            asked.into_inner(),
            [
                "https://open-vsx.org/api/-/search?query=a%20b%26c%23%C3%A9&size=10&offset=20\
              &sortBy=downloadCount&sortOrder=desc"
            ]
        );
        assert_eq!(total, Some(320));
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0],
            GalleryExt {
                id: "fixture-pub.indent-rainbow".into(),
                display_name: "indent-rainbow".into(),
                description: "Makes indentation easier to read".into(),
                version: "8.4.0".into(),
                publisher: "fixture-pub".into(),
                publisher_name: "fixture-pub".into(),
                verified: true,
                downloads: 664821,
                rating: Some(4.5),
                reviews: 1,
                icon: Some(
                    "https://open-vsx.org/api/fixture-pub/indent-rainbow/8.4.0/file/icon.png"
                        .into()
                ),
                deprecated: false,
            }
        );
        let bare = &items[1];
        assert_eq!(bare.id, "Other-Pub.bare");
        assert_eq!(bare.display_name, "bare");
        assert_eq!((bare.rating, bare.reviews, bare.downloads), (None, 0, 0));
        assert_eq!((bare.icon.as_deref(), bare.deprecated), (None, true));

        let none = serve(&[(
            "https://open-vsx.org/api/-/search?query=&size=5&offset=0&sortBy=relevance&sortOrder=desc",
            r#"{"extensions":[]}"#,
        )]);
        assert_eq!(search("", None, Sort::Relevance, 0, 5, &none), Ok((vec![], None)));
    }

    #[test]
    fn details_parses_files() {
        let fetch = serve(&[("https://open-vsx.org/api/fixture-pub/pack", DETAILS)]);
        let d = details("fixture-pub.pack", &fetch).unwrap();
        let file = |name: &str| Some(format!("{API}/fixture-pub/pack/1.2.0/file/{name}"));
        assert_eq!(d.ext.id, "fixture-pub.pack");
        assert_eq!(d.ext.display_name, "Fixture Pack");
        assert_eq!(d.readme, file("readme.md"));
        assert_eq!(d.changelog, file("changelog.md"));
        assert_eq!(d.manifest, file("package.json"));
        assert_eq!(d.license_url, file("LICENSE.txt"));
        assert_eq!(d.license.as_deref(), Some("MIT"));
        assert_eq!(
            d.repository.as_deref(),
            Some("https://example.invalid/pack.git")
        );
        assert_eq!(d.homepage.as_deref(), Some("https://example.invalid/pack"));
        assert_eq!(d.published_by, "fixture-owner");
        assert_eq!(d.categories, ["Other"]);
        assert_eq!(d.tags, ["rust"]);
        assert_eq!(d.dependencies, ["fixture-pub.dep"]);
        assert_eq!(d.bundled, ["fixture-pub.member"]);
        assert_eq!(d.updated, "2026-12-02T03:39:34.679178Z");
        assert_eq!((d.size, d.pre_release), (Some(21739), false));
    }

    #[test]
    fn text_asset_only_from_open_vsx() {
        let url = "https://open-vsx.org/api/fixture-pub/pack/1.2.0/file/readme.md";
        assert_eq!(text_asset(url, &serve(&[(url, "# Hi")])), Ok("# Hi".into()));
        for bad in [
            "https://example.invalid/readme.md",
            "https://open-vsx.org.example.invalid/api/x",
            "http://open-vsx.org/api/x",
        ] {
            let res = text_asset(bad, &|url| panic!("fetched {url}"));
            assert!(res.is_err(), "{bad}");
        }
    }

    #[test]
    fn icon_cached_once() {
        let dir = tempdir().unwrap();
        let url = "https://open-vsx.org/api/fixture-pub/pack/1.2.0/file/logo.SVG";
        let calls = Cell::new(0);
        let fetch = |_: &str| {
            calls.set(calls.get() + 1);
            Ok(b"<svg/>".to_vec())
        };
        for _ in 0..2 {
            let path = icon_path("fixture-pub.pack", "1.2.0", url, dir.path(), &fetch).unwrap();
            assert_eq!(
                path,
                dir.path().join("fixture-pub.pack-1.2.0").join("icon.svg")
            );
            assert_eq!(fs::read(path).unwrap(), b"<svg/>");
        }
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn icon_refuses_oversize_and_unsafe_names() {
        let dir = tempdir().unwrap();
        let url = "https://open-vsx.org/api/fixture-pub/pack/1.2.0/file/icon.png";
        let big = |_: &str| Ok(vec![0; MAX_ICON_BYTES + 1]);
        assert!(icon_path("fixture-pub.pack", "1.2.0", url, dir.path(), &big).is_err());
        let none = |url: &str| -> Result<Vec<u8>, String> { panic!("fetched {url}") };
        for (id, version) in [
            ("..\\..\\evil", "1.0.0"),
            ("a.b", "../../evil"),
            ("a.b", "1:0"),
        ] {
            assert!(icon_path(id, version, url, dir.path(), &none).is_err());
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(id, v)| (id.to_string(), v.to_string()))
            .collect()
    }

    fn meta(version: &str, pre_release: bool) -> String {
        format!(
            r#"{{"version":"{version}","preRelease":{pre_release},
                "files":{{"download":"https://example.invalid/{version}.vsix"}}}}"#
        )
    }

    fn offered(have: &[(&str, &str)], fetch: &Fetch<'_>) -> Vec<(String, String)> {
        let have: Vec<_> = have.iter().map(|(id, v)| (id.to_string(), v.to_string(), false)).collect();
        updates(&have, fetch)
            .into_iter()
            .map(|m| (m.id, m.version))
            .collect()
    }

    #[test]
    fn semver_update_detection() {
        let pages = [
            // The platform build wins over the universal one, as in install.
            ("a/native/win32-x64", "1.10.0"),
            ("a/native", "9.0.0"),
            ("a/newer", "1.10.0"),
            ("a/same", "1.9.9"),
            ("a/older", "1.2.0"),
            ("a/suffix", "2.0.0-beta.1"),
            ("a/final", "2.0.0"),
            ("a/odd", "not-a-version"),
        ]
        .map(|(path, v)| (format!("{API}/{path}"), meta(v, false)));
        let pages = pages.each_ref().map(|(u, b)| (u.as_str(), b.as_str()));
        let have = [
            ("a.native", "1.9.9"),
            ("a.newer", "1.9.9"),
            ("a.same", "1.9.9"),
            ("a.older", "1.9.9"),
            ("a.suffix", "1.9.9"),
            ("a.final", "2.0.0-beta.1"),
            ("a.odd", "1.9.9"),
            ("a.gone", "1.9.9"),
            ("no-dot", "1.9.9"),
        ];
        assert_eq!(
            offered(&have, &serve(&pages)),
            pairs(&[
                ("a.native", "1.10.0"),
                ("a.newer", "1.10.0"),
                ("a.final", "2.0.0")
            ])
        );
    }

    #[test]
    fn updates_stay_on_the_installed_channel() {
        let list = format!(
            "{API}/v2/-/query?extensionId=a.b&includeAllVersions=true\
             &targetPlatform=universal&size=1000&offset=0"
        );
        let releases = format!(
            r#"{{"totalSize":2,"extensions":[{},{}]}}"#,
            meta("1.3.0", true),
            meta("1.2.0", false)
        );
        let (newest, release) = (meta("1.3.0", true), meta("1.2.0", false));
        let old_pre = meta("1.1.0", true);
        let pages = [
            ("https://open-vsx.org/api/a/b", newest.as_str()),
            ("https://open-vsx.org/api/a/b/1.2.0", &release),
            ("https://open-vsx.org/api/a/b/1.1.0", &old_pre),
            (&list, &releases),
        ];
        let fetch = serve(&pages);
        // On a pre-release: the newest of all.
        assert_eq!(
            offered(&[("a.b", "1.1.0")], &fetch),
            pairs(&[("a.b", "1.3.0")])
        );
        // On a release, or a version the gallery doesn't know (a local VSIX): the newest release.
        assert_eq!(
            offered(&[("a.b", "1.0.0")], &fetch),
            pairs(&[("a.b", "1.2.0")])
        );
        assert_eq!(offered(&[("a.b", "1.2.0")], &fetch), []);
        // The channel can't be read: offer nothing, or auto-update would leave the pre-releases.
        let flaky = |url: &str| {
            if url.ends_with("/1.1.0") {
                return Err("connection reset".into());
            }
            fetch(url)
        };
        assert_eq!(offered(&[("a.b", "1.1.0")], &flaky), []);
    }

    #[test]
    fn a_stored_pre_release_channel_stays() {
        let top = meta("3.0.0", true);
        let release = meta("2.5.0", false);
        let pages = [("https://open-vsx.org/api/a/b", top.as_str())];
        let found = updates(&[("a.b".into(), "2.0.0".into(), true)], &serve(&pages));
        assert_eq!((found[0].version.as_str(), found[0].pre_release), ("3.0.0", true));
        // A release on top keeps the channel too.
        let pages = [("https://open-vsx.org/api/a/b", release.as_str())];
        let found = updates(&[("a.b".into(), "2.0.0".into(), true)], &serve(&pages));
        assert_eq!((found[0].version.as_str(), found[0].pre_release), ("2.5.0", true));
    }

    #[test]
    fn network_error_is_err_not_panic() {
        let down = |_: &str| -> Result<Vec<u8>, String> { Err("connection reset".into()) };
        assert_eq!(
            search("x", None, Sort::Rating, 0, 5, &down),
            Err("connection reset".into())
        );
        assert_eq!(details("a.b", &down), Err("connection reset".into()));
        let url = "https://open-vsx.org/api/a/b/1.0.0/file/icon.png";
        assert_eq!(text_asset(url, &down), Err("connection reset".into()));
        let dir = tempdir().unwrap();
        assert!(icon_path("a.b", "1.0.0", url, dir.path(), &down).is_err());
        assert_eq!(updates(&[("a.b".into(), "1.0.0".into(), false)], &down), []);

        // A proxy's error page, or an error object, is not a result.
        for body in ["<html>", r#"{"error":"down"}"#] {
            let fetch = |_: &str| Ok(body.as_bytes().to_vec());
            assert!(search("x", None, Sort::Updated, 0, 5, &fetch).is_err(), "{body}");
            assert!(details("a.b", &fetch).is_err(), "{body}");
        }
    }

    #[test]
    #[ignore = "network"]
    fn live_channels_and_category() {
        assert_eq!(channels("eamodio.gitlens", &crate::http_get), Ok((true, true)));
        assert_eq!(channels("esbenp.prettier-vscode", &crate::http_get), Ok((true, false)));
        let (items, _) = search("", Some("Programming Languages"), Sort::Downloads, 0, 3, &crate::http_get).unwrap();
        assert_eq!(items.len(), 3);
        let replaced = deprecation("msjsdiag.debugger-for-chrome", &crate::http_get).unwrap().unwrap().1;
        assert_eq!(replaced, Some(("JavaScript Debugger".into(), "ms-vscode.js-debug".into())));
        let (items, _) = search("ms-vscode.js-debug", None, Sort::Relevance, 0, 5, &crate::http_get).unwrap();
        assert!(items.iter().any(|e| e.id.eq_ignore_ascii_case("ms-vscode.js-debug")), "Open {{name}} finds it");
    }

    #[test]
    #[ignore = "network"]
    fn live_search_indent_rainbow() {
        let (items, total) =
            search("indent rainbow", None, Sort::Relevance, 0, 5, &crate::http_get).unwrap();
        assert!(total.is_some_and(|n| n > 0));
        let hit = items
            .iter()
            .find(|e| e.display_name == "indent-rainbow")
            .unwrap();
        let d = details(&hit.id, &crate::http_get).unwrap();
        assert!(
            !text_asset(d.readme.as_deref().unwrap(), &crate::http_get)
                .unwrap()
                .is_empty()
        );
        let dir = tempdir().unwrap();
        let icon = hit.icon.as_deref().unwrap();
        icon_path(&hit.id, &hit.version, icon, dir.path(), &crate::http_get).unwrap();
        let old = [(hit.id.clone(), "0.0.1".to_string(), false)];
        assert_eq!(updates(&old, &crate::http_get).len(), 1);
    }
}
