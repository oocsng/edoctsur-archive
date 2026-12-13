//! What the panes list: query parsing, rows and number formats. No UI.
use edoctsur_extensions::Extension;
use edoctsur_import::gallery::{GalleryExt, Sort};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Pane {
    Installed,
    Popular,
    Recommended,
    Enabled,
    Disabled,
    Updates,
    RecentlyUpdated,
    Features,
    Themes,
    Languages,
    Builtin,
    WorkspaceRecommendations,
    OtherRecommendations,
    UntrustedUnsupported,
    UntrustedPartial,
    Marketplace,
    Deprecated,
    RestartRequired,
}

impl Pane {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Pane::Installed => "Installed",
            Pane::Popular => "Popular",
            Pane::Recommended => "Recommended",
            Pane::Enabled => "Enabled",
            Pane::Disabled => "Disabled",
            Pane::Updates => "Available Updates",
            Pane::RecentlyUpdated => "Recently Updated",
            Pane::Features => "Features",
            Pane::Themes => "Themes",
            Pane::Languages => "Programming Languages",
            Pane::Builtin => "Builtin",
            Pane::WorkspaceRecommendations => "Workspace Recommendations",
            Pane::OtherRecommendations => "Other Recommendations",
            Pane::UntrustedUnsupported => "Disabled in Restricted Mode",
            Pane::UntrustedPartial => "Limited in Restricted Mode",
            Pane::Marketplace => "Marketplace",
            Pane::Deprecated => "Deprecated",
            Pane::RestartRequired => "Restart Required",
        }
    }

    /// Relative height, as the views' `weight` in `extensionsViewlet.ts`.
    pub(crate) fn weight(self) -> f32 {
        match self {
            Pane::Popular => 60.0,
            Pane::Recommended => 40.0,
            _ => 100.0,
        }
    }

    /// Code-OSS `collapsed` views: folded away while they have nothing to show.
    pub(crate) fn hides_when_empty(self) -> bool {
        matches!(self, Pane::Recommended | Pane::Updates | Pane::RecentlyUpdated | Pane::OtherRecommendations)
    }

    pub(crate) fn lists_gallery(self) -> bool {
        matches!(self, Pane::Popular | Pane::Marketplace)
    }
}

/// One row, from an installed extension or from Open VSX.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Entry {
    /// Lowercase `publisher.name`.
    pub(crate) id: String,
    pub(crate) display_name: String,
    pub(crate) description: String,
    pub(crate) publisher: String,
    /// What is shown for `publisher`, the namespace.
    pub(crate) publisher_name: String,
    pub(crate) version: String,
    pub(crate) icon_file: Option<PathBuf>,
    pub(crate) icon_url: Option<String>,
    pub(crate) verified: bool,
    pub(crate) downloads: u64,
    pub(crate) rating: Option<f32>,
    pub(crate) reviews: u32,
    pub(crate) deprecated: bool,
    /// False for what Open VSX must not be asked for (Microsoft-only, built in here).
    pub(crate) unavailable: bool,
    /// The gallery id, in its own casing, when this row came from the gallery.
    pub(crate) name: String,
}

impl Entry {
    pub(crate) fn installed(e: &Extension) -> Entry {
        let text = |key: &str| e.manifest[key].as_str().unwrap_or_default().to_string();
        let name = text("name");
        let display_name = Some(text("displayName")).filter(|d| !d.is_empty()).unwrap_or_else(|| name.clone());
        Entry {
            id: e.id.clone(),
            display_name,
            description: text("description"),
            publisher: text("publisher"),
            publisher_name: text("publisher"),
            version: text("version"),
            icon_file: e.manifest["icon"].as_str().map(|icon| e.dir.join(icon)).filter(|p| p.is_file()),
            name,
            ..Entry::default()
        }
    }

    pub(crate) fn gallery(g: GalleryExt) -> Entry {
        let id = g.id.to_ascii_lowercase();
        let name = g.id.split_once('.').map_or(g.id.clone(), |(_, n)| n.to_string());
        Entry {
            id,
            display_name: g.display_name,
            description: g.description,
            publisher_name: g.publisher_name,
            publisher: g.publisher,
            version: g.version,
            icon_url: g.icon,
            verified: g.verified,
            downloads: g.downloads,
            rating: g.rating,
            reviews: g.reviews,
            deprecated: g.deprecated,
            name,
            ..Entry::default()
        }
    }

    /// `text` is lowercase.
    pub(crate) fn matches(&self, text: &str) -> bool {
        [&self.name, &self.display_name, &self.description, &self.id]
            .iter()
            .any(|field| field.to_lowercase().contains(text))
    }
}

/// `x` of the query's `publisher:"x"` (or `publisher:x`).
pub(crate) fn publisher_filter(query: &str) -> Option<&str> {
    let rest = &query[query.find("publisher:")? + "publisher:".len()..];
    let name = match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        None => rest.split(' ').next(),
    };
    name.filter(|n| !n.is_empty())
}

/// The query without `@sort:x`, and `x`.
pub(crate) fn split_sort(query: &str) -> (String, Option<String>) {
    let mut sort = None;
    let words: Vec<&str> = query
        .split_whitespace()
        .filter(|word| match word.to_ascii_lowercase().strip_prefix("@sort:") {
            Some(by) => {
                sort = Some(by.split('-').next().unwrap_or_default().to_string());
                false
            }
            None => true,
        })
        .collect();
    (words.join(" "), sort)
}

/// Code-OSS `EXTENSION_CATEGORIES`.
pub(crate) const CATEGORIES: [&str; 20] = [
    "AI", "Azure", "Chat", "Data Science", "Debuggers", "Extension Packs", "Education", "Formatters", "Keymaps",
    "Language Packs", "Linters", "Machine Learning", "Notebooks", "Programming Languages", "SCM Providers", "Snippets",
    "Testing", "Themes", "Visualization", "Other",
];

/// Extracts every `[@]key:val` or `[@]key:"val"` occurrence from `query`.
fn extract_keyed(query: &str, key: &str) -> (String, Vec<String>) {
    let mut values = Vec::new();
    let mut kept = String::with_capacity(query.len());
    let mut rest = query;
    let at_key = format!("@{key}:");
    let bare_key = format!("{key}:");
    while !rest.is_empty() {
        let lower = rest.to_ascii_lowercase();
        let next_at = lower.find(&at_key);
        let next_bare = lower.match_indices(&bare_key).find_map(|(i, _)| {
            let boundary = i == 0 || rest[..i].ends_with(|c: char| !c.is_ascii_alphanumeric() && c != '@' && c != '_' && c != '-');
            boundary.then_some(i)
        });
        let found = match (next_at, next_bare) {
            (Some(a), Some(b)) if a <= b => Some((a, at_key.len())),
            (Some(_), Some(b)) => Some((b, bare_key.len())),
            (Some(a), None) => Some((a, at_key.len())),
            (None, Some(b)) => Some((b, bare_key.len())),
            (None, None) => None,
        };
        let Some((pos, len)) = found else {
            kept.push_str(rest);
            break;
        };
        kept.push_str(&rest[..pos]);
        let after = &rest[pos + len..];
        let (val, tail) = match after.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
            None => after.split_once(char::is_whitespace).unwrap_or((after, "")),
        };
        if !val.is_empty() {
            values.push(val.to_string());
        }
        rest = tail;
    }
    let collapsed = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    (collapsed, values)
}

/// The query without `@category:x` or `category:x` (quotes allowed), and the first category `x` names.
#[cfg(test)]
pub(crate) fn split_category(query: &str) -> (String, Option<String>) {
    let (rest, included, _) = split_categories(query);
    (rest, included.into_iter().next())
}

/// The query without `@category:x` / `category:x` (quotes allowed), plus `(included, excluded)` categories.
pub(crate) fn split_categories(query: &str) -> (String, Vec<String>, Vec<String>) {
    let (rest, raw) = extract_keyed(query, "category");
    let (mut included, mut excluded) = (Vec::new(), Vec::new());
    for val in raw {
        if let Some(neg) = val.strip_prefix('-') {
            if !neg.is_empty() && !excluded.iter().any(|c: &String| c.eq_ignore_ascii_case(neg)) {
                excluded.push(neg.to_ascii_lowercase());
            }
        } else {
            let name = CATEGORIES.iter().find(|c| c.eq_ignore_ascii_case(&val)).map_or(val, |c| (*c).to_string());
            if !included.iter().any(|c: &String| c.eq_ignore_ascii_case(&name)) {
                included.push(name);
            }
        }
    }
    (rest, included, excluded)
}

/// Code-OSS `ExtensionsListView.query`: extracts all valid `@id:publisher.name` values (lowercased, deduplicated).
pub(crate) fn extract_ids(query: &str) -> Vec<String> {
    let valid_part = |s: &str| {
        s.starts_with(|c: char| c.is_ascii_alphanumeric())
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    let mut ids = Vec::new();
    let mut rest = query;
    while let Some(pos) = rest.find("@id:") {
        let after = &rest[pos + "@id:".len()..];
        let token_len = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '.'))
            .unwrap_or(after.len());
        let token = &after[..token_len];
        if let Some((pub_part, name_part)) = token.split_once('.')
            && valid_part(pub_part)
            && valid_part(name_part)
        {
            let id = token.to_ascii_lowercase();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        rest = &after[token_len..];
    }
    ids
}

/// Code-OSS `isFeatureExtensionsQuery`: returns the feature id after `@contribute:`.
pub(crate) fn contribute_feature(query: &str) -> Option<&str> {
    let lower = query.to_ascii_lowercase();
    let pos = lower.find("@contribute:")?;
    let after = query[pos + "@contribute:".len()..].trim_start();
    Some(after.split_whitespace().next().unwrap_or(""))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkspaceUnsupported {
    All,
    Untrusted,
    UntrustedPartial,
    Virtual,
    VirtualPartial,
}

/// Code-OSS `isSearchWorkspaceUnsupportedExtensionsQuery` + `filterWorkspaceUnsupportedExtensions`.
pub(crate) fn workspace_unsupported(query: &str) -> Option<(WorkspaceUnsupported, String)> {
    let (value, _) = split_sort(query);
    let trimmed = value.trim();
    let mut parts = trimmed.split_whitespace();
    let head = parts.next()?;
    let lower = head.to_ascii_lowercase();
    let kind = match lower.as_str() {
        "@workspaceunsupported" => WorkspaceUnsupported::All,
        "@workspaceunsupported:untrusted" => WorkspaceUnsupported::Untrusted,
        "@workspaceunsupported:untrustedpartial" => WorkspaceUnsupported::UntrustedPartial,
        "@workspaceunsupported:virtual" => WorkspaceUnsupported::Virtual,
        "@workspaceunsupported:virtualpartial" => WorkspaceUnsupported::VirtualPartial,
        _ => return None,
    };
    let filter = parts.next().unwrap_or_default().to_lowercase();
    Some((kind, filter))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RecommendedKind {
    Workspace,
    All,
    Keymaps,
    Languages,
    Remotes,
    Exe(String),
    Search(String),
}

/// Code-OSS `isRecommendationsQuery` for queries rendered inside the Marketplace view.
pub(crate) fn recommended_query(query: &str) -> Option<RecommendedKind> {
    let (value, sort) = split_sort(query);
    let lower = value.to_ascii_lowercase();
    if lower.contains("@recommended:workspace") {
        Some(RecommendedKind::Workspace)
    } else if lower.contains("@recommended:keymaps") {
        Some(RecommendedKind::Keymaps)
    } else if lower.contains("@recommended:languages") {
        Some(RecommendedKind::Languages)
    } else if lower.contains("@recommended:remotes") {
        Some(RecommendedKind::Remotes)
    } else if let Some(pos) = lower.find("@exe:") {
        let exe = value[pos + "@exe:".len()..].trim();
        let exe = exe.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(exe);
        (!exe.is_empty()).then(|| RecommendedKind::Exe(exe.to_ascii_lowercase()))
    } else if lower.contains("@recommended:all") {
        Some(RecommendedKind::All)
    } else if has(&value, "@recommended") {
        let rest: String = value
            .split_whitespace()
            .filter(|w| !w.eq_ignore_ascii_case("@recommended"))
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        (!rest.is_empty() || sort.is_some()).then_some(RecommendedKind::Search(rest))
    } else {
        None
    }
}

/// Code-OSS `Query.suggestions`, for what this view answers: what may replace the last word.
pub(crate) fn suggestions(text: &str) -> Vec<String> {
    let start = text.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let word = &text[start..];
    if !word.starts_with('@') {
        return Vec::new();
    }
    let word_lower = word.to_ascii_lowercase();
    let all: Vec<String> = if word_lower.starts_with("@sort:") {
        ["installs", "rating", "name", "publishedDate", "updateDate"].map(|s| format!("@sort:{s} ")).into()
    } else if word_lower.starts_with("@category:") {
        CATEGORIES.iter().map(|c| format!("@category:\"{}\" ", c.to_lowercase())).collect()
    } else if word_lower.starts_with("@contribute:") {
        super::features::feature_ids().map(|f| format!("@contribute:{f} ")).collect()
    } else {
        let prefix = &text[..start];
        let has_key = |key: &str| prefix.contains(key);
        [
            "installed", "updates", "enabled", "disabled", "builtin", "contribute:", "featured",
            "popular", "recommended", "recentlyPublished", "workspaceUnsupported", "deprecated",
            "sort:", "category:", "tag:", "ext:", "id:", "outdated", "recentlyUpdated",
        ]
        .iter()
        .filter(|&&c| match c {
            "sort:" => !has_key("@sort:"),
            "category:" => !has_key("@category:"),
            _ => true,
        })
        .map(|c| if c.ends_with(':') { format!("@{c}") } else { format!("@{c} ") })
        .filter(|c| c.ends_with(':') || !has_key(c.as_str()))
        .collect()
    };
    let wanted = word_lower.replace('"', "");
    all.into_iter()
        .filter(|s| s.to_lowercase().replace('"', "").starts_with(&wanted) && s.trim_end() != word)
        .collect()
}

/// `@tag` somewhere in the query.
fn has(value: &str, tag: &str) -> bool {
    value.split_whitespace().any(|w| w.eq_ignore_ascii_case(tag))
}

/// Code-OSS `ExtensionsListView.isRestartRequiredQuery`.
pub(crate) fn is_restart_required_query(query: &str) -> bool {
    query.to_ascii_lowercase().contains("@restartrequired")
}

/// Code-OSS `searchMarketplaceExtensionsContextKey`: true when searching the gallery rather than local views.
pub(crate) fn is_marketplace_search(query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("@recommended") {
        return false;
    }
    let (value, _) = split_sort(trimmed);
    let (value, included, excluded) = split_categories(&value);
    if value.is_empty() && included.is_empty() && excluded.is_empty() {
        return false;
    }
    !(has(&value, "@builtin")
        || has(&value, "@deprecated")
        || has(&value, "@installed")
        || has(&value, "@enabled")
        || has(&value, "@disabled")
        || has(&value, "@updates")
        || has(&value, "@outdated")
        || value.to_ascii_lowercase().contains("@workspaceunsupported")
        || has(&value, "@recentlyupdated")
        || value.to_ascii_lowercase().contains("@contribute:")
        || is_restart_required_query(&value))
}

/// The query's free text, lowercase: every `@word` and category filter left out.
pub(crate) fn text_of(query: &str) -> String {
    split_categories(query)
        .0
        .split_whitespace()
        .filter(|w| !w.starts_with('@'))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Which panes a query shows, as the `when` clauses of Code-OSS's extension views decide.
pub(crate) fn panes(query: &str, has_user_extensions: bool) -> Vec<Pane> {
    let (value, sort) = split_sort(query);
    if !extract_ids(&value).is_empty() {
        return vec![Pane::Marketplace];
    }
    if contribute_feature(&value).is_some() {
        return vec![Pane::Installed];
    }
    if workspace_unsupported(&value).is_some() {
        return vec![Pane::UntrustedUnsupported, Pane::UntrustedPartial];
    }
    let (value, included, excluded) = split_categories(&value);
    let has_category = !included.is_empty() || !excluded.is_empty();
    let text = text_of(&value);
    if value.is_empty() && has_category {
        vec![Pane::Marketplace]
    } else if value.is_empty() {
        let first = if has_user_extensions { Pane::Installed } else { Pane::Popular };
        vec![first, Pane::Recommended]
    } else if has(&value, "@builtin") {
        if value.eq_ignore_ascii_case("@builtin") && !has_category {
            vec![Pane::Features, Pane::Themes, Pane::Languages]
        } else {
            vec![Pane::Builtin]
        }
    } else if has(&value, "@deprecated") {
        vec![Pane::Deprecated]
    } else if is_restart_required_query(&value) {
        vec![Pane::RestartRequired]
    } else if has(&value, "@installed") {
        vec![Pane::Installed]
    } else if has(&value, "@enabled") {
        vec![Pane::Enabled]
    } else if has(&value, "@disabled") {
        vec![Pane::Disabled]
    } else if has(&value, "@updates") {
        vec![Pane::Updates, Pane::RecentlyUpdated]
    } else if has(&value, "@outdated") {
        vec![Pane::Updates]
    } else if has(&value, "@recentlyUpdated") {
        vec![Pane::RecentlyUpdated]
    } else if has(&value, "@recommended") && text.is_empty() && sort.is_none() {
        vec![Pane::WorkspaceRecommendations, Pane::OtherRecommendations]
    } else {
        vec![Pane::Marketplace]
    }
}

/// Parsed gallery search criteria matching Code-OSS `ExtensionGalleryService.query`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GalleryQuery {
    pub(crate) text: String,
    pub(crate) category: Option<String>,
    pub(crate) tags: Vec<String>,
    pub(crate) featured: bool,
    pub(crate) sort: Sort,
}

impl GalleryQuery {
    /// Text sent to Open VSX `/-/search?query=...`: free text plus extracted tags.
    pub(crate) fn search_text(&self) -> String {
        let mut parts = Vec::new();
        if !self.text.is_empty() {
            parts.push(self.text.as_str());
        }
        for tag in &self.tags {
            parts.push(tag.as_str());
        }
        parts.join(" ")
    }
}

/// What to ask Open VSX for a Marketplace or Popular pane.
pub(crate) fn gallery_query(query: &str) -> GalleryQuery {
    let (value, by) = split_sort(query);
    let popular = has(&value, "@popular");
    let recently_published = has(&value, "@recentlyPublished");
    // Code-OSS `normalizedQuery`: `@ext:` -> `ext:`.
    let normalized: String = value
        .split_whitespace()
        .filter(|w| !["@popular", "@recentlypublished", "@recommended"].contains(&w.to_ascii_lowercase().as_str()))
        .map(|w| {
            if w.len() >= 5 && w[..5].eq_ignore_ascii_case("@ext:") {
                format!("ext:{}", &w[5..])
            } else {
                w.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let (rest, categories, _) = split_categories(&normalized);
    let (rest, tags) = extract_keyed(&rest, "tag");
    let mut featured = false;
    let text: String = rest
        .split_whitespace()
        .filter(|w| {
            if w.eq_ignore_ascii_case("@featured") || w.eq_ignore_ascii_case("featured") {
                featured = true;
                false
            } else {
                true
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    // Code-OSS `extensionGalleryService.ts`: cap search text at 200 chars.
    let text: String = text.chars().take(200).collect();
    let sort = match by.as_deref() {
        Some("installs") => Sort::Downloads,
        Some("rating") => Sort::Rating,
        Some("publisheddate" | "updatedate") => Sort::Updated,
        // shortcut: Open VSX has no name order (the page is sorted here) and no published date
        // (`timestamp` is the newest version's), so those two sorts differ from Code-OSS.
        Some("name") => Sort::Relevance,
        _ if popular => Sort::Downloads,
        _ if recently_published => Sort::Updated,
        _ if text.is_empty() && tags.is_empty() => Sort::Downloads,
        _ => Sort::Relevance,
    };
    GalleryQuery { text, category: categories.into_iter().next(), tags, featured, sort }
}

/// Code-OSS `InstallCountWidget`, small.
pub(crate) fn install_count(n: u64) -> Option<String> {
    match n {
        0 => None,
        n if n > 1_000_000 => Some(format!("{}M", (n / 100_000) as f64 / 10.0)),
        n if n > 1000 => Some(format!("{}K", n / 1000)),
        n => Some(n.to_string()),
    }
}

/// Code-OSS `RatingsWidget`, small: the nearest half.
pub(crate) fn rating_label(rating: f32) -> String {
    format!("{}", (rating * 2.0).round() / 2.0)
}
