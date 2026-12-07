use crate::find::find_in_line;
use crate::query::Matcher;
use crate::walk::{SearchOptions, walk_files};
use edoctsur_text::{Buffer, MAX_OPEN_BYTES};
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const BINARY_CHECK_BYTES: usize = 8 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineMatch {
    pub line: u32,
    pub preview: String,
    pub ranges: Vec<Range<u32>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMatch {
    pub path: PathBuf,
    pub matches: Vec<LineMatch>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchStats {
    pub files: usize,
    pub results: usize,
    pub limit_hit: bool,
}

pub fn search(
    root: &Path,
    m: &Matcher,
    opts: &SearchOptions,
    overrides: &HashMap<PathBuf, String>,
    cancel: &AtomicBool,
    mut on_file: impl FnMut(FileMatch),
) -> SearchStats {
    let mut stats = SearchStats::default();
    if m.regex().is_none() || opts.max_results == 0 {
        return stats;
    }

    walk_files(root, opts, cancel, |full_path, rel_path| {
        let buf = match overrides.get(rel_path) {
            Some(text) => Buffer::from_bytes(text.as_bytes()).ok(),
            None => read_text_file(full_path),
        };
        let Some(buf) = buf else {
            return true;
        };

        let mut matches = Vec::new();
        for line_idx in 0..buf.line_count() {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            let line = buf.line(line_idx);
            let mut ranges = find_in_line(&line, m);
            if ranges.is_empty() {
                continue;
            }
            let remaining = opts.max_results - stats.results;
            if ranges.len() >= remaining {
                ranges.truncate(remaining);
                stats.results += ranges.len();
                stats.limit_hit = true;
                matches.push(LineMatch { line: line_idx, preview: line, ranges });
                break;
            }
            stats.results += ranges.len();
            matches.push(LineMatch { line: line_idx, preview: line, ranges });
        }

        if !matches.is_empty() {
            stats.files += 1;
            on_file(FileMatch { path: rel_path.to_path_buf(), matches });
        }
        !stats.limit_hit && !cancel.load(Ordering::Relaxed)
    });

    stats
}

fn read_text_file(path: &Path) -> Option<Buffer> {
    let mut file = File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_OPEN_BYTES {
        return None;
    }
    let mut head = [0u8; BINARY_CHECK_BYTES];
    let mut filled = 0;
    while filled < head.len() {
        match file.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    if head[..filled].contains(&0) {
        return None;
    }
    let mut bytes = Vec::with_capacity(filled);
    bytes.extend_from_slice(&head[..filled]);
    file.read_to_end(&mut bytes).ok()?;
    Buffer::from_bytes(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::TextQuery;
    use crate::walk::list_files;
    use crate::walk::test_util::{TempDir, default_excludes};
    use std::sync::atomic::Ordering;

    fn matcher(pattern: &str) -> Matcher {
        TextQuery { pattern: pattern.into(), is_regex: false, match_case: false, whole_word: false }
            .compile("")
            .unwrap()
    }

    fn norm(paths: impl IntoIterator<Item = PathBuf>) -> Vec<String> {
        let mut out: Vec<String> = paths
            .into_iter()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();
        out.sort();
        out
    }

    #[test]
    fn walk_skips_gitignored_default_excluded_and_binary() {
        let dir = TempDir::new("walk_skips_gitignored_default_excluded_and_binary");
        dir.write(".git/HEAD", b"needle\n");
        dir.write("node_modules/pkg/index.js", b"needle\n");
        dir.write(".gitignore", b"target/\n");
        dir.write("target/out.txt", b"needle\n");
        dir.write("bin.dat", b"needle\0rest");
        dir.write("a.txt", b"first needle\n");
        dir.write("sub/b.txt", b"second needle\n");

        let opts = SearchOptions {
            includes: Vec::new(),
            excludes: Vec::new(),
            default_excludes: default_excludes(),
            use_ignore_files: true,
            max_results: 100,
        };
        let cancel = AtomicBool::new(false);

        let listed = norm(list_files(dir.path(), &opts, &cancel));
        assert_eq!(listed, vec![".gitignore", "a.txt", "bin.dat", "sub/b.txt"]);

        let m = matcher("needle");
        let mut found = Vec::new();
        let stats = search(dir.path(), &m, &opts, &HashMap::new(), &cancel, |fm| found.push(fm));

        assert_eq!(norm(found.iter().map(|f| f.path.clone())), vec!["a.txt", "sub/b.txt"]);
        assert_eq!(stats, SearchStats { files: 2, results: 2, limit_hit: false });
    }

    #[test]
    fn search_reports_utf16_ranges_and_stops_at_max_results() {
        let dir = TempDir::new("search_reports_utf16_ranges_and_stops_at_max_results");
        dir.write("unicode.txt", "Tiếng 😀 foo\n".as_bytes());
        dir.write("many.txt", "foo\n".repeat(10).as_bytes());

        let opts = SearchOptions {
            includes: vec!["unicode.txt".into()],
            excludes: Vec::new(),
            default_excludes: default_excludes(),
            use_ignore_files: true,
            max_results: 100,
        };
        let m = matcher("foo");
        let cancel = AtomicBool::new(false);

        let mut unicode_found = Vec::new();
        search(dir.path(), &m, &opts, &HashMap::new(), &cancel, |fm| unicode_found.push(fm));
        assert_eq!(unicode_found.len(), 1);
        assert_eq!(unicode_found[0].matches, vec![LineMatch {
            line: 0,
            preview: "Tiếng 😀 foo".into(),
            ranges: vec![Range { start: 9, end: 12 }],
        }]);

        let opts_limit = SearchOptions {
            includes: vec!["many.txt".into()],
            max_results: 3,
            ..opts
        };
        let mut capped = Vec::new();
        let stats = search(dir.path(), &m, &opts_limit, &HashMap::new(), &cancel, |fm| capped.push(fm));
        assert_eq!(stats.results, 3);
        assert!(stats.limit_hit);
        assert_eq!(capped.iter().map(|f| f.matches.iter().map(|l| l.ranges.len()).sum::<usize>()).sum::<usize>(), 3);
    }

    #[test]
    fn overrides_win_over_disk() {
        let dir = TempDir::new("overrides_win_over_disk");
        dir.write("a.txt", b"needle on disk\n");
        dir.write("b.txt", b"nothing here\n");

        let opts = SearchOptions {
            includes: Vec::new(),
            excludes: Vec::new(),
            default_excludes: default_excludes(),
            use_ignore_files: true,
            max_results: 100,
        };
        let m = matcher("needle");
        let cancel = AtomicBool::new(false);

        let mut overrides = HashMap::new();
        overrides.insert(PathBuf::from("a.txt"), "edited away\n".into());
        overrides.insert(PathBuf::from("b.txt"), "added needle\n".into());

        let mut found = Vec::new();
        let stats = search(dir.path(), &m, &opts, &overrides, &cancel, |fm| found.push(fm));
        assert_eq!(norm(found.into_iter().map(|f| f.path)), vec!["b.txt"]);
        assert_eq!(stats, SearchStats { files: 1, results: 1, limit_hit: false });
    }

    #[test]
    fn cancel_stops_early() {
        let dir = TempDir::new("cancel_stops_early");
        dir.write("a.txt", b"needle\n");
        dir.write("b.txt", b"needle\n");
        dir.write("c.txt", b"needle\n");

        let opts = SearchOptions {
            includes: Vec::new(),
            excludes: Vec::new(),
            default_excludes: default_excludes(),
            use_ignore_files: true,
            max_results: 100,
        };
        let m = matcher("needle");
        let cancel = AtomicBool::new(false);

        let mut count = 0usize;
        search(dir.path(), &m, &opts, &HashMap::new(), &cancel, |_| {
            count += 1;
            cancel.store(true, Ordering::Relaxed);
        });
        assert_eq!(count, 1);
    }
}
