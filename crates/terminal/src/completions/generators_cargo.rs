//! Cargo spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/upstream/cargo.ts`.

use std::collections::HashMap;
use std::thread;

use serde::Deserialize;
use serde_json::Value;

use super::CompletionKind;
use super::generators::{GeneratorContext, GeneratorSuggestion};

#[derive(Deserialize)]
struct Metadata {
    #[serde(default)]
    packages: Vec<Package>,
    #[serde(default)]
    workspace_root: String,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    targets: Vec<Target>,
    #[serde(default)]
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    #[serde(default)]
    src_path: String,
    #[serde(default)]
    kind: Vec<String>,
}

#[derive(Deserialize)]
struct Dependency {
    name: String,
    #[serde(default)]
    req: String,
}

#[derive(Deserialize)]
struct CrateSearchResults {
    #[serde(default)]
    crates: Vec<CrateEntry>,
}

#[derive(Deserialize)]
struct CrateEntry {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    newest_version: String,
    #[serde(default)]
    recent_downloads: u64,
}

#[derive(Deserialize)]
struct VersionSearchResults {
    #[serde(default)]
    versions: Vec<VersionEntry>,
}

#[derive(Deserialize)]
struct VersionEntry {
    num: String,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    yanked: bool,
}

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(
        id,
        "cargo:packageGenerator"
            | "cargo:directDependencyGenerator"
            | "cargo:dependencyGenerator"
            | "cargo:featuresGenerator"
            | "cargo:tripleGenerator"
    )
}

pub(super) fn has_custom(id: &str) -> bool {
    id == "cargo:targetGenerator"
        || id.starts_with("cargo:targetGenerator:")
        || matches!(id, "cargo:makeTasksGenerator" | "cargo:searchGenerator")
}

/// Matches `rootPackageOrLocal` (`cargo.ts:119-128`).
fn root_package_or_local(manifest: &Metadata) -> Vec<&Package> {
    let root_manifest_path = format!("{}/Cargo.toml", manifest.workspace_root);
    if let Some(root) = manifest
        .packages
        .iter()
        .find(|pkg| pkg.source.as_deref() == Some(root_manifest_path.as_str()))
    {
        vec![root]
    } else {
        manifest
            .packages
            .iter()
            .filter(|pkg| pkg.source.is_none())
            .collect()
    }
}

/// `postProcess(data)` hooks for `cargo.ts`.
pub(super) fn post_process(
    id: &str,
    stdout: &str,
    _ctx: &GeneratorContext<'_>,
) -> Option<Vec<GeneratorSuggestion>> {
    let items = match id {
        // `cargo.ts:130-144`
        "cargo:packageGenerator" => {
            let Ok(manifest) = serde_json::from_str::<Metadata>(stdout) else {
                return Some(Vec::new());
            };
            manifest
                .packages
                .into_iter()
                .map(|pkg| {
                    let desc = match pkg.description.as_deref().filter(|d| !d.is_empty()) {
                        Some(d) => format!("{} - {d}", pkg.version),
                        None => pkg.version,
                    };
                    GeneratorSuggestion {
                        name: pkg.name,
                        description: Some(desc),
                        ..GeneratorSuggestion::default()
                    }
                })
                .collect()
        }

        // `cargo.ts:146-159`
        "cargo:directDependencyGenerator" => {
            let Ok(manifest) = serde_json::from_str::<Metadata>(stdout) else {
                return Some(Vec::new());
            };
            let packages = root_package_or_local(&manifest);
            let mut order: Vec<String> = Vec::new();
            let mut by_name: HashMap<String, String> = HashMap::new();
            for pkg in packages {
                for dep in &pkg.dependencies {
                    if !by_name.contains_key(&dep.name) {
                        order.push(dep.name.clone());
                    }
                    by_name.insert(dep.name.clone(), dep.req.clone());
                }
            }
            order
                .into_iter()
                .filter_map(|name| {
                    let req = by_name.remove(&name)?;
                    Some(GeneratorSuggestion {
                        name,
                        description: Some(req),
                        ..GeneratorSuggestion::default()
                    })
                })
                .collect()
        }

        // `cargo.ts:189-198`
        "cargo:dependencyGenerator" => {
            let Ok(metadata) = serde_json::from_str::<Metadata>(stdout) else {
                return Some(Vec::new());
            };
            metadata
                .packages
                .into_iter()
                .map(|pkg| GeneratorSuggestion {
                    name: pkg.name,
                    description: pkg.description,
                    ..GeneratorSuggestion::default()
                })
                .collect()
        }

        // `cargo.ts:200-210`
        "cargo:featuresGenerator" => {
            let Ok(manifest) = serde_json::from_str::<Value>(stdout) else {
                return Some(Vec::new());
            };
            let Some(features) = manifest.get("features").and_then(|v| v.as_object()) else {
                return Some(Vec::new());
            };
            features
                .iter()
                .map(|(name, val)| {
                    let list: Vec<&str> = val
                        .as_array()
                        .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect())
                        .unwrap_or_default();
                    GeneratorSuggestion {
                        name: name.clone(),
                        description: Some(format!("Features: [{}]", list.join(", "))),
                        ..GeneratorSuggestion::default()
                    }
                })
                .collect()
        }

        // `cargo.ts:350-360`
        "cargo:tripleGenerator" => stdout
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(GeneratorSuggestion::simple)
            .collect(),

        _ => return None,
    };
    Some(items)
}

/// `custom(tokens, executeShellCommand, context)` hooks for `cargo.ts`.
pub(super) fn custom(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<GeneratorSuggestion>> {
    if id == "cargo:targetGenerator" || id.starts_with("cargo:targetGenerator:") {
        let kind_filter = id.strip_prefix("cargo:targetGenerator:").filter(|s| !s.is_empty());
        return Some(run_target_generator(kind_filter, ctx));
    }
    match id {
        "cargo:makeTasksGenerator" => Some(run_make_tasks_generator(ctx)),
        "cargo:searchGenerator" => Some(run_search_generator(ctx)),
        _ => None,
    }
}

/// `targetGenerator` (`cargo.ts:161-187`).
fn run_target_generator(
    kind_filter: Option<&str>,
    ctx: &GeneratorContext<'_>,
) -> Vec<GeneratorSuggestion> {
    let Some(out) = ctx.execute("cargo", &["metadata", "--format-version", "1", "--no-deps"]) else {
        return Vec::new();
    };
    let Ok(manifest) = serde_json::from_str::<Metadata>(&out.stdout) else {
        return Vec::new();
    };
    let cwd_str = ctx.cwd.to_string_lossy();
    root_package_or_local(&manifest)
        .into_iter()
        .flat_map(|pkg| pkg.targets.iter())
        .filter(|target| {
            kind_filter.is_none_or(|k| target.kind.iter().any(|tk| tk == k))
        })
        .map(|target| {
            let rel_path = target.src_path.replacen(cwd_str.as_ref(), "", 1);
            GeneratorSuggestion {
                name: target.name.clone(),
                description: Some(rel_path),
                ..GeneratorSuggestion::default()
            }
        })
        .collect()
}

/// `makeTasksGenerator` (`cargo.ts:212-238`).
fn run_make_tasks_generator(ctx: &GeneratorContext<'_>) -> Vec<GeneratorSuggestion> {
    let makefile = ctx
        .tokens
        .iter()
        .position(|t| t == "--makefile")
        .and_then(|idx| ctx.tokens.get(idx + 1))
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("Makefile.toml");
    let Some(out) = ctx.execute("cat", &[makefile]) else {
        return Vec::new();
    };
    let mut tasks = Vec::new();
    for line in out.stdout.lines() {
        let mut rest = line;
        while let Some(pos) = rest.find("[tasks.") {
            let after = &rest[pos + "[tasks.".len()..];
            if let Some(end) = after.find(']') {
                let task = &after[..end];
                if !task.is_empty() {
                    tasks.push(GeneratorSuggestion::simple(task));
                }
                rest = &after[end + 1..];
            } else {
                break;
            }
        }
    }
    tasks
}

/// `searchGenerator` (`cargo.ts:265-348`): crates.io search via `curl` + local workspace crates,
/// plus `@` version completion via `https://crates.io/api/v1/crates/{crate}/versions`.
fn run_search_generator(ctx: &GeneratorContext<'_>) -> Vec<GeneratorSuggestion> {
    let last_token = ctx.tokens.last().map(String::as_str).unwrap_or("");
    if last_token.contains('@') && !last_token.starts_with('@') {
        let crate_name = last_token.split('@').next().unwrap_or("");
        let query = encode_uri_component(crate_name);
        let url = format!("https://crates.io/api/v1/crates/{query}/versions");
        let Some(out) = ctx.execute("curl", &["-sfL", &url]) else {
            return Vec::new();
        };
        let Ok(json) = serde_json::from_str::<VersionSearchResults>(&out.stdout) else {
            return Vec::new();
        };
        json.versions
            .into_iter()
            .map(|v| {
                let date = format_iso_date(&v.created_at);
                GeneratorSuggestion {
                    name: format!("{crate_name}@{}", v.num),
                    description: Some(format!(
                        "{} downloads - {date}",
                        format_compact_number(v.downloads)
                    )),
                    hidden: v.yanked,
                    ..GeneratorSuggestion::default()
                }
            })
            .collect()
    } else if !last_token.is_empty() {
        let query = encode_uri_component(last_token);
        let url = format!("https://crates.io/api/v1/crates?q={query}&per_page=60");
        // Matches `Promise.all([curl ..., cargo metadata ...])` (`cargo.ts:293-306`).
        let (remote_out, local_out) = thread::scope(|s| {
            let remote_handle = s.spawn(|| ctx.execute("curl", &["-sfL", &url]));
            let local_handle =
                s.spawn(|| ctx.execute("cargo", &["metadata", "--format-version", "1", "--no-deps"]));
            (
                remote_handle.join().ok().flatten(),
                local_handle.join().ok().flatten(),
            )
        });

        let mut suggestions = Vec::new();
        if let Some(remote) = remote_out
            && let Ok(mut remote_json) = serde_json::from_str::<CrateSearchResults>(&remote.stdout)
        {
            remote_json
                .crates
                .sort_by_key(|c| std::cmp::Reverse(c.recent_downloads));
            for c in remote_json.crates {
                let compact = format_compact_number(c.recent_downloads);
                let desc = match c.description.as_deref().filter(|d| !d.is_empty()) {
                    Some(d) => format!("{compact} - {d}"),
                    None => compact,
                };
                suggestions.push(GeneratorSuggestion {
                    display_name: Some(format!("{}@{}", c.name, c.newest_version)),
                    name: c.name,
                    description: Some(desc),
                    ..GeneratorSuggestion::default()
                });
            }
        }

        if let Some(local) = local_out
            && !local.stdout.trim().is_empty()
            && let Ok(local_json) = serde_json::from_str::<Metadata>(&local.stdout)
        {
            for pkg in local_json.packages.into_iter().filter(|p| p.source.is_none()) {
                let desc = match pkg.description.as_deref().filter(|d| !d.is_empty()) {
                    Some(d) => format!("Local Crate {} - {d}", pkg.version),
                    None => format!("Local Crate {}", pkg.version),
                };
                suggestions.push(GeneratorSuggestion {
                    display_name: Some(format!("{}@{}", pkg.name, pkg.version)),
                    name: pkg.name,
                    description: Some(desc),
                    ..GeneratorSuggestion::default()
                });
            }
        }

        suggestions
    } else {
        Vec::new()
    }
}

/// `cargo.ts:5831-5857` `generateSpec`: `rustup toolchain list` (`+<toolchain>`) and `cargo --list`.
pub(super) fn generate_spec(ctx: &GeneratorContext<'_>) -> Vec<GeneratorSuggestion> {
    let (toolchain_out, list_out) = thread::scope(|s| {
        let tc = s.spawn(|| ctx.execute("rustup", &["toolchain", "list"]));
        let cl = s.spawn(|| ctx.execute("cargo", &["--list"]));
        (tc.join().ok().flatten(), cl.join().ok().flatten())
    });

    let mut out = Vec::new();
    if let Some(tc) = toolchain_out {
        for line in tc.stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let channel = line.split('-').next().unwrap_or(line);
            if !channel.is_empty() {
                out.push(GeneratorSuggestion {
                    name: format!("+{channel}"),
                    description: Some(line.to_string()),
                    kind: Some(CompletionKind::Option),
                    ..GeneratorSuggestion::default()
                });
            }
        }
    }

    if let Some(cl) = list_out {
        for line in cl.stdout.lines().skip(1) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut parts = trimmed.splitn(2, char::is_whitespace);
            if let Some(cmd) = parts.next().filter(|s| !s.is_empty()) {
                let desc = parts.next().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
                out.push(GeneratorSuggestion {
                    name: cmd.to_string(),
                    description: desc,
                    kind: Some(CompletionKind::Method),
                    ..GeneratorSuggestion::default()
                });
            }
        }
    }

    out
}

/// Percent-encodes a query component matching JS `encodeURIComponent` (`cargo.ts:276,292`).
fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let unreserved = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')');
        if unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Formats download counts compactly with up to 3 significant digits, matching
/// `Intl.NumberFormat(undefined, { notation: "compact", compactDisplay: "short", maximumSignificantDigits: 3 })`
/// (`cargo.ts:267-271`).
fn format_compact_number(n: u64) -> String {
    let (divisor, suffix) = if n >= 1_000_000_000 {
        (1_000_000_000.0, "B")
    } else if n >= 1_000_000 {
        (1_000_000.0, "M")
    } else if n >= 1_000 {
        (1_000.0, "K")
    } else {
        return n.to_string();
    };
    let val = n as f64 / divisor;
    let formatted = if val >= 100.0 {
        format!("{val:.0}")
    } else if val >= 10.0 {
        format!("{val:.1}")
    } else {
        format!("{val:.2}")
    };
    let trimmed = if formatted.contains('.') {
        formatted.trim_end_matches('0').trim_end_matches('.')
    } else {
        formatted.as_str()
    };
    format!("{trimmed}{suffix}")
}

/// Extracts `YYYY-MM-DD` date prefix from an ISO-8601 timestamp (`cargo.ts:288`).
fn format_iso_date(iso: &str) -> &str {
    iso.split('T').next().unwrap_or(iso)
}
