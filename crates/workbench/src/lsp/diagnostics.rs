use std::collections::{HashMap, HashSet};
use std::path::Path;

use edoctsur_lsp::uri::{normalize, path_to_uri};
use edoctsur_text::Position;
use lsp_types::{Diagnostic, DiagnosticSeverity, Uri};

#[derive(Default)]
pub struct Diagnostics {
    by_owner: HashMap<String, HashMap<Uri, Vec<Diagnostic>>>,
    by_uri: HashMap<Uri, Vec<Diagnostic>>,
    rev: u64,
    rev_by_uri: HashMap<Uri, u64>,
}

impl Diagnostics {
    pub fn set(&mut self, uri: Uri, _version: Option<i32>, items: Vec<Diagnostic>) {
        self.set_owner("", uri, items);
    }

    pub fn set_owner(&mut self, owner: &str, uri: Uri, items: Vec<Diagnostic>) {
        let key = normalize(&uri);
        if items.is_empty() {
            if let Some(map) = self.by_owner.get_mut(owner) {
                map.remove(&key);
                if map.is_empty() {
                    self.by_owner.remove(owner);
                }
            }
        } else {
            self.by_owner
                .entry(owner.to_owned())
                .or_default()
                .insert(key.clone(), items);
        }
        self.rebuild_uri(&key);
    }

    pub fn clear_owner(&mut self, owner: &str) {
        let Some(removed) = self.by_owner.remove(owner) else {
            return;
        };
        for key in removed.into_keys() {
            self.rebuild_uri(&key);
        }
    }

    fn rebuild_uri(&mut self, key: &Uri) {
        self.rev += 1;
        self.rev_by_uri.insert(key.clone(), self.rev);
        let mut owners: Vec<&str> = self
            .by_owner
            .iter()
            .filter_map(|(owner, map)| map.contains_key(key).then_some(owner.as_str()))
            .collect();
        owners.sort_unstable();
        let mut merged = Vec::new();
        for owner in owners {
            if let Some(items) = self.by_owner.get(owner).and_then(|m| m.get(key)) {
                merged.extend(items.iter().cloned());
            }
        }
        if merged.is_empty() {
            self.by_uri.remove(key);
        } else {
            self.by_uri.insert(key.clone(), merged);
        }
    }

    pub fn for_uri_excluding_owners(&self, uri: &Uri, excluded: &HashSet<String>) -> Vec<Diagnostic> {
        let key = normalize(uri);
        let mut owners: Vec<&str> = self
            .by_owner
            .iter()
            .filter_map(|(owner, map)| {
                (!excluded.contains(owner) && map.contains_key(&key)).then_some(owner.as_str())
            })
            .collect();
        owners.sort_unstable();
        let mut merged = Vec::new();
        for owner in owners {
            if let Some(items) = self.by_owner.get(owner).and_then(|m| m.get(&key)) {
                merged.extend(items.iter().cloned());
            }
        }
        merged
    }

    pub fn uris_excluding_owners(&self, excluded: &HashSet<String>) -> Vec<Uri> {
        let mut uris: Vec<Uri> = Vec::new();
        for (owner, map) in &self.by_owner {
            if excluded.contains(owner) {
                continue;
            }
            for uri in map.keys() {
                if !uris.contains(uri) {
                    uris.push(uri.clone());
                }
            }
        }
        uris
    }

    pub fn rev_for(&self, path: &Path) -> u64 {
        let key = normalize(&path_to_uri(path));
        self.rev_by_uri.get(&key).copied().unwrap_or(0)
    }

    pub fn for_path(&self, path: &Path) -> &[Diagnostic] {
        let key = normalize(&path_to_uri(path));
        self.by_uri.get(&key).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn counts(&self) -> (usize, usize) {
        let mut errors = 0;
        let mut warnings = 0;
        for d in self.by_uri.values().flatten() {
            match d.severity {
                None | Some(DiagnosticSeverity::ERROR) => errors += 1,
                Some(DiagnosticSeverity::WARNING) => warnings += 1,
                _ => {}
            }
        }
        (errors, warnings)
    }

    pub fn info_count(&self) -> usize {
        self.by_uri.values().flatten().filter(|d| d.severity == Some(DiagnosticSeverity::INFORMATION)).count()
    }

    pub fn at(&self, path: &Path, pos: Position) -> Vec<&Diagnostic> {
        let p = (pos.line, pos.column);
        self.for_path(path)
            .iter()
            .filter(|d| {
                let a = (d.range.start.line, d.range.start.character);
                let b = (d.range.end.line, d.range.end.character);
                let (start, end) = if a <= b { (a, b) } else { (b, a) };
                start <= p && p <= end
            })
            .collect()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Uri, &[Diagnostic])> {
        self.by_uri.iter().map(|(u, d)| (u, d.as_slice()))
    }

    pub fn extend_uri(&mut self, uri: Uri, items: Vec<Diagnostic>) {
        if items.is_empty() {
            return;
        }
        let key = normalize(&uri);
        self.by_owner
            .entry(String::new())
            .or_default()
            .entry(key.clone())
            .or_default()
            .extend(items);
        self.rebuild_uri(&key);
    }

    pub fn merge_from(&mut self, other: &Diagnostics) {
        for (uri, items) in other.iter() {
            self.extend_uri(uri.clone(), items.to_vec());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use edoctsur_lsp::uri::path_to_uri;
    use lsp_types::{DiagnosticSeverity, Position as LspPos, Range as LspRange};

    fn diag(line: u32, start: u32, end: u32, severity: Option<DiagnosticSeverity>, msg: &str) -> Diagnostic {
        Diagnostic {
            range: LspRange::new(LspPos::new(line, start), LspPos::new(line, end)),
            severity,
            message: msg.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn publish_replaces_previous_and_empty_clears() {
        let mut store = Diagnostics::default();
        let path = Path::new(r"D:\vsc projects\a.rs");
        let uri = path_to_uri(path);
        let upper_uri: Uri = "file:///D:/vsc%20projects/a.rs".parse().unwrap();

        store.set(
            uri.clone(),
            Some(1),
            vec![diag(0, 0, 5, Some(DiagnosticSeverity::ERROR), "first")],
        );
        assert_eq!(store.for_path(path).len(), 1);
        assert_eq!(store.for_path(path)[0].message, "first");
        assert_eq!(store.at(path, Position { line: 0, column: 2 }).len(), 1);
        assert!(store.at(path, Position { line: 1, column: 0 }).is_empty());

        // Upper-case drive URI from server normalizes to the same file and replaces previous.
        store.set(
            upper_uri,
            Some(2),
            vec![
                diag(1, 2, 4, Some(DiagnosticSeverity::WARNING), "second"),
                diag(2, 0, 1, Some(DiagnosticSeverity::INFORMATION), "third"),
            ],
        );
        assert_eq!(store.for_path(path).len(), 2);
        assert_eq!(store.for_path(path)[0].message, "second");

        // Empty publish clears the file's diagnostics.
        store.set(uri, Some(3), Vec::new());
        assert!(store.for_path(path).is_empty());
        assert_eq!(store.counts(), (0, 0));
    }

    #[test]
    fn counts_errors_and_warnings_across_files() {
        let mut store = Diagnostics::default();
        let a = Path::new(r"D:\proj\a.rs");
        let b = Path::new(r"D:\proj\b.rs");

        store.set(
            path_to_uri(a),
            None,
            vec![
                diag(0, 0, 1, Some(DiagnosticSeverity::ERROR), "e1"),
                diag(1, 0, 1, Some(DiagnosticSeverity::WARNING), "w1"),
                diag(2, 0, 1, Some(DiagnosticSeverity::INFORMATION), "i1"),
                diag(3, 0, 1, Some(DiagnosticSeverity::HINT), "h1"),
            ],
        );
        store.set(
            path_to_uri(b),
            None,
            vec![
                diag(0, 0, 1, Some(DiagnosticSeverity::ERROR), "e2"),
                diag(1, 0, 1, None, "e3_default"),
                diag(2, 0, 1, Some(DiagnosticSeverity::WARNING), "w2"),
                diag(3, 0, 1, Some(DiagnosticSeverity::WARNING), "w3"),
            ],
        );

        assert_eq!(store.counts(), (3, 3));
        assert_eq!(store.info_count(), 1);

        // Replacing one file updates the totals.
        store.set(path_to_uri(a), None, Vec::new());
        assert_eq!(store.counts(), (2, 2));
    }
}
