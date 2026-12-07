use ignore::WalkBuilder;
use ignore::overrides::{Override, OverrideBuilder};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub includes: Vec<String>,
    pub excludes: Vec<String>,
    pub default_excludes: Vec<String>,
    pub use_ignore_files: bool,
    pub max_results: usize,
}

pub fn list_files(root: &Path, opts: &SearchOptions, cancel: &AtomicBool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk_files(root, opts, cancel, |_, rel| {
        out.push(rel.to_path_buf());
        true
    });
    out
}

pub(crate) fn walk_files(
    root: &Path,
    opts: &SearchOptions,
    cancel: &AtomicBool,
    mut on_file: impl FnMut(&Path, &Path) -> bool,
) {
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .parents(false)
        .ignore(opts.use_ignore_files)
        .git_ignore(opts.use_ignore_files)
        .git_global(false)
        .git_exclude(opts.use_ignore_files)
        .require_git(false)
        .sort_by_file_name(|a, b| a.cmp(b));
    if let Some(excludes) = build_overrides(root, opts.default_excludes.iter().chain(&opts.excludes), true) {
        builder.overrides(excludes);
    }
    let includes = build_overrides(root, opts.includes.iter(), false);

    for entry in builder.build() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.path();
        if let Some(inc) = &includes
            && !inc.matched(path, false).is_whitelist()
        {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else { continue };
        if !on_file(path, rel) {
            break;
        }
    }
}

fn build_overrides<'a>(
    root: &Path,
    globs: impl IntoIterator<Item = &'a String>,
    exclude: bool,
) -> Option<Override> {
    let mut builder = OverrideBuilder::new(root);
    let mut any = false;
    for glob in globs {
        any |= add_glob(&mut builder, glob, exclude);
    }
    if !any {
        return None;
    }
    builder.build().ok()
}

fn add_glob(builder: &mut OverrideBuilder, raw: &str, exclude: bool) -> bool {
    let pat = raw.trim();
    if pat.is_empty() {
        return false;
    }
    let normalized = pat.replace('\\', "/");
    let base = if normalized.contains('/') {
        normalized
    } else {
        format!("**/{normalized}")
    };
    let prefix = if exclude { "!" } else { "" };
    let mut added = builder.add(&format!("{prefix}{base}")).is_ok();
    let trimmed = base.trim_end_matches('/');
    if !trimmed.is_empty() && !trimmed.ends_with("/**") {
        added |= builder.add(&format!("{prefix}{trimmed}/**")).is_ok();
    }
    added
}

#[cfg(test)]
pub(crate) mod test_util {
    use std::path::{Path, PathBuf};

    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("edoctsur-search-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }

        pub fn write(&self, rel: &str, bytes: &[u8]) {
            let full = self.0.join(rel);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(full, bytes).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub fn default_excludes() -> Vec<String> {
        [
            "**/.git",
            "**/.svn",
            "**/.hg",
            "**/.jj",
            "**/.DS_Store",
            "**/Thumbs.db",
            "**/node_modules",
            "**/bower_components",
            "**/*.code-search",
        ]
        .into_iter()
        .map(String::from)
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::test_util::{TempDir, default_excludes};
    use super::*;
    use std::path::PathBuf;

    fn norm(paths: Vec<PathBuf>) -> Vec<String> {
        let mut out: Vec<String> = paths
            .into_iter()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();
        out.sort();
        out
    }

    #[test]
    fn include_and_exclude_globs_follow_vs_code() {
        let dir = TempDir::new("include_and_exclude_globs_follow_vs_code");
        dir.write(".gitignore", b"target/\n");
        dir.write("src/a.rs", b"fn a() {}");
        dir.write("src/readme.md", b"# doc");
        dir.write("x/src/b.rs", b"fn b() {}");
        dir.write("other/c.rs", b"fn c() {}");
        dir.write("target/gen.rs", b"fn gen() {}");

        let cancel = AtomicBool::new(false);

        let opts = SearchOptions {
            includes: vec!["src".into()],
            excludes: vec!["*.md".into()],
            default_excludes: default_excludes(),
            use_ignore_files: true,
            max_results: 100,
        };
        assert_eq!(norm(list_files(dir.path(), &opts, &cancel)), vec!["src/a.rs", "x/src/b.rs"]);

        let opts_rs = SearchOptions {
            includes: vec!["*.rs".into()],
            excludes: Vec::new(),
            default_excludes: default_excludes(),
            use_ignore_files: true,
            max_results: 100,
        };
        assert_eq!(
            norm(list_files(dir.path(), &opts_rs, &cancel)),
            vec!["other/c.rs", "src/a.rs", "x/src/b.rs"]
        );

        let opts_no_ignore = SearchOptions {
            includes: Vec::new(),
            excludes: vec!["*.md".into()],
            default_excludes: default_excludes(),
            use_ignore_files: false,
            max_results: 100,
        };
        let files = norm(list_files(dir.path(), &opts_no_ignore, &cancel));
        assert!(files.contains(&"target/gen.rs".to_string()), "expected target/gen.rs in {files:?}");
        assert!(!files.contains(&"src/readme.md".to_string()), "expected *.md excluded in {files:?}");
    }
}
