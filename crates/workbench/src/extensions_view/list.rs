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

/// The query without `@category:x` or `category:x` (quotes allowed), and the category `x` names.
pub(crate) fn split_category(query: &str) -> (String, Option<String>) {
    let lower = query.to_ascii_lowercase();
    let (start, tag_len) = if let Some(i) = lower.find("@category:") {
        (i, "@category:".len())
    } else if let Some(i) = lower.find("category:")
        && (i == 0 || query[..i].ends_with(char::is_whitespace))
    {
        (i, "category:".len())
    } else {
        return (query.to_string(), None);
    };
    let after = &query[start + tag_len..];
    let (value, rest) = match after.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
        None => after.split_once(char::is_whitespace).unwrap_or((after, "")),
    };
    let name = CATEGORIES.iter().find(|c| c.eq_ignore_ascii_case(value)).map_or(value, |c| c);
    let kept = format!("{} {}", query[..start].trim_end(), rest.trim_start());
    (kept.trim().to_string(), (!name.is_empty()).then(|| name.to_string()))
}

/// Code-OSS `Query.suggestions`, for what this view answers: what may replace the last word.
pub(crate) fn suggestions(text: &str) -> Vec<String> {
    let start = text.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let word = &text[start..];
    if !word.starts_with('@') {
        return Vec::new();
    }
    let all: Vec<String> = if word.starts_with("@sort:") {
        ["installs", "rating", "name", "publishedDate", "updateDate"].map(|s| format!("@sort:{s} ")).into()
    } else if word.starts_with("@category:") {
        CATEGORIES.iter().map(|c| format!("@category:\"{}\" ", c.to_lowercase())).collect()
    } else {
        let has_key = |key: &str| text[..start].contains(key);
        [
            "installed", "updates", "enabled", "disabled", "builtin", "popular", "recommended", "recentlyPublished",
            "deprecated", "sort:", "category:", "outdated", "recentlyUpdated",
        ]
        .iter()
        .filter(|c| !(c.ends_with(':') && has_key(c)))
        .map(|c| if c.ends_with(':') { format!("@{c}") } else { format!("@{c} ") })
        .filter(|c| !has_key(c.as_str()))
        .collect()
    };
    let wanted = word.to_lowercase().replace('"', "");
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

/// Lowercased extension ids named by `@id:<publisher>.<name>` tokens in `query`.
pub(crate) fn id_filters(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .filter_map(|w| w.get(..4).filter(|p| p.eq_ignore_ascii_case("@id:")).map(|_| &w[4..]))
        .filter(|id| id.contains('.'))
        .map(str::to_ascii_lowercase)
        .collect()
}

/// Code-OSS `searchMarketplaceExtensionsContextKey`: true when searching the gallery rather than local views.
pub(crate) fn is_marketplace_search(query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("@recommended") {
        return false;
    }
    let (value, _) = split_sort(trimmed);
    let (value, category) = split_category(&value);
    if value.is_empty() && category.is_none() {
        return false;
    }
    !(has(&value, "@builtin")
        || has(&value, "@deprecated")
        || has(&value, "@installed")
        || has(&value, "@enabled")
        || has(&value, "@disabled")
        || has(&value, "@updates")
        || has(&value, "@outdated")
        || is_restart_required_query(&value))
}

/// The query's free text, lowercase: every `@word` left out.
pub(crate) fn text_of(query: &str) -> String {
    split_category(query)
        .0
        .split_whitespace()
        .filter(|w| !w.starts_with('@'))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Which panes a query shows, as the `when` clauses of Code-OSS's extension views decide.
pub(crate) fn panes(query: &str, has_user_extensions: bool) -> Vec<Pane> {
    let (value, _) = split_sort(query);
    let (value, category) = split_category(&value);
    let text = text_of(&value);
    if value.is_empty() && category.is_some() {
        vec![Pane::Marketplace]
    } else if value.is_empty() {
        let first = if has_user_extensions { Pane::Installed } else { Pane::Popular };
        vec![first, Pane::Recommended]
    } else if has(&value, "@builtin") {
        if value.eq_ignore_ascii_case("@builtin") {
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
    } else if has(&value, "@recommended") && text.is_empty() {
        vec![Pane::WorkspaceRecommendations, Pane::OtherRecommendations]
    } else {
        vec![Pane::Marketplace]
    }
}

/// What to ask Open VSX for a Marketplace or Popular pane.
pub(crate) fn gallery_query(query: &str) -> (String, Sort) {
    let (value, by) = split_sort(query);
    let value = split_category(&value).0;
    let text = value
        .split_whitespace()
        .filter(|w| !["@popular", "@recentlypublished", "@recommended"].contains(&w.to_ascii_lowercase().as_str()))
        .collect::<Vec<_>>()
        .join(" ");
    let sort = match by.as_deref() {
        Some("installs") => Sort::Downloads,
        Some("rating") => Sort::Rating,
        Some("publisheddate" | "updatedate") => Sort::Updated,
        // shortcut: Open VSX has no name order (the page is sorted here) and no published date
        // (`timestamp` is the newest version's), so those two sorts differ from Code-OSS.
        Some("name") => Sort::Relevance,
        _ if has(&value, "@popular") => Sort::Downloads,
        _ if has(&value, "@recentlyPublished") => Sort::Updated,
        _ if text.is_empty() => Sort::Downloads,
        _ => Sort::Relevance,
    };
    (text, sort)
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
