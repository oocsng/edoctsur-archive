//! Import settings, keybindings, snippets and extensions from other editors.

pub mod engine;
pub mod gallery;
pub mod install;
mod openvsx;
mod source;
mod vscode;
mod zed;

use serde_json::Value;
use std::path::PathBuf;

pub use openvsx::{
    ExtAction, Listing, Meta, classify, http_get, http_get_limited, http_post, install_meta,
    installed, latest, listing,
};
pub use source::{Found, Source, detect};
pub use vscode::read_vscode;
pub use zed::read_zed;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportKind {
    Imported,
    Skipped,
    NotAvailable,
    Failed,
}

#[derive(Debug, PartialEq)]
pub struct ReportLine {
    pub kind: ReportKind,
    pub item: String,
    pub note: String,
}

#[derive(Default, Debug, PartialEq)]
pub struct Import {
    pub settings: serde_json::Map<String, Value>,
    pub keybindings: Vec<Value>,
    pub snippets: Vec<PathBuf>,
    pub extensions: Vec<String>,
    pub report: Vec<ReportLine>,
}

/// Parses a JSONC string (comments and trailing commas allowed) into a `serde_json::Value`.
/// Returns `Ok(Value::Null)` for an empty or comment-only input.
pub fn parse_jsonc(text: &str) -> Result<Value, String> {
    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
    let parsed: Option<Value> =
        jsonc_parser::parse_to_serde_value(stripped, &Default::default())
            .map_err(|e| e.to_string())?;
    Ok(parsed.unwrap_or(Value::Null))
}
