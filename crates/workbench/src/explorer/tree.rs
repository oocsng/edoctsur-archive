//! The Explorer's file tree: lazy, sorted, with VS Code's default excludes.
use super::sort::compare_file_names;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// VS Code's default files.exclude at the pinned Code-OSS (files.contribution.js): matched on the entry name.
pub const DEFAULT_EXCLUDES: &[&str] = &[".git", ".svn", ".hg", ".jj", ".DS_Store", "Thumbs.db"];

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub path: PathBuf,
    pub depth: u32,
    pub is_dir: bool,
    pub expanded: bool,
    pub name: String,
    pub error: bool,
}

struct Entry {
    path: PathBuf,
    name: String,
    is_dir: bool,
}

pub struct FileTree {
    pub root: PathBuf,
    /// Directory listings, read the first time a folder is expanded.
    listed: HashMap<PathBuf, Vec<Entry>>,
    expanded: HashSet<PathBuf>,
    errors: HashSet<PathBuf>,
    rows: Vec<Row>,
}

/// Folders first, then files, each in the Explorer's name order; default excludes left out.
fn read_sorted(dir: &Path) -> std::io::Result<Vec<Entry>> {
    let mut entries: Vec<Entry> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|e| {
            let path = e.path();
            let is_dir = std::fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false);
            Entry { name: e.file_name().to_string_lossy().into_owned(), path, is_dir }
        })
        .filter(|e| !DEFAULT_EXCLUDES.contains(&e.name.as_str()))
        .collect();
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| compare_file_names(&a.name, &b.name)));
    Ok(entries)
}

impl FileTree {
    /// The root's children are the first rows; an unreadable root gives no rows.
    pub fn open(root: PathBuf) -> FileTree {
        let mut t = FileTree { root: root.clone(), listed: HashMap::new(), expanded: HashSet::new(), errors: HashSet::new(), rows: vec![] };
        t.list(&root);
        t.rebuild();
        t
    }

    /// Flattened visible rows.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Expands a folder (reading it the first time) or collapses it. An unreadable folder expands to nothing and is flagged.
    pub fn toggle(&mut self, path: &Path) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_path_buf());
            self.list(path);
        }
        self.rebuild();
    }

    fn list(&mut self, dir: &Path) {
        if self.listed.contains_key(dir) {
            return;
        }
        match read_sorted(dir) {
            Ok(v) => {
                self.listed.insert(dir.to_path_buf(), v);
            }
            Err(_) => {
                self.errors.insert(dir.to_path_buf());
                self.listed.insert(dir.to_path_buf(), vec![]);
            }
        }
    }

    fn rebuild(&mut self) {
        let mut rows = vec![];
        self.walk(&self.root, 0, &mut rows);
        self.rows = rows;
    }

    fn walk(&self, dir: &Path, depth: u32, rows: &mut Vec<Row>) {
        for e in self.listed.get(dir).into_iter().flatten() {
            let expanded = e.is_dir && self.expanded.contains(&e.path);
            rows.push(Row { path: e.path.clone(), depth, is_dir: e.is_dir, expanded, name: e.name.clone(), error: self.errors.contains(&e.path) });
            if expanded {
                self.walk(&e.path, depth + 1, rows);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn names(t: &FileTree) -> Vec<String> {
        t.rows().iter().map(|r| r.name.clone()).collect()
    }

    #[test]
    fn folders_first_and_excludes() {
        let d = tempfile::tempdir().unwrap();
        for f in ["b.txt", "a.txt", "Thumbs.db"] {
            fs::write(d.path().join(f), "").unwrap();
        }
        fs::create_dir(d.path().join("A")).unwrap();
        fs::create_dir(d.path().join(".git")).unwrap();
        let t = FileTree::open(d.path().to_path_buf());
        assert_eq!(names(&t), ["A", "a.txt", "b.txt"]);
        assert!(t.rows()[0].is_dir && !t.rows()[0].expanded && t.rows()[0].depth == 0);
    }

    #[test]
    fn toggle_expands_lazily_and_collapses() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("dir/sub")).unwrap();
        fs::write(d.path().join("dir/z.txt"), "").unwrap();
        let dir = d.path().join("dir");
        let mut t = FileTree::open(d.path().to_path_buf());
        t.toggle(&dir);
        assert_eq!(names(&t), ["dir", "sub", "z.txt"]);
        assert_eq!(t.rows()[1].depth, 1);
        assert!(t.rows()[0].expanded);
        t.toggle(&dir);
        assert_eq!(names(&t), ["dir"]);
    }

    #[test]
    fn unreadable_folder_marks_error() {
        // a folder that disappears after it was listed cannot be read when expanded
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("gone")).unwrap();
        let mut t = FileTree::open(d.path().to_path_buf());
        fs::remove_dir(d.path().join("gone")).unwrap();
        t.toggle(&d.path().join("gone"));
        let row = &t.rows()[0];
        assert!(row.expanded && row.error);
        assert_eq!(t.rows().len(), 1);
    }
}
