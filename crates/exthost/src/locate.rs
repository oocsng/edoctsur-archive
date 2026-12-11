//! Code-OSS extension host directory lookup.

use std::path::{Path, PathBuf};

fn has_bootstrap(dir: &Path) -> bool {
    dir.join("out").join("bootstrap-fork.js").is_file()
}

/// Resolves the Code-OSS extension host directory in priority order:
/// 1. `env` (`EDOCTSUR_CODE_OSS`)
/// 2. `<resources>/exthost`
/// 3. `dev_cache` (`<repo>/.cache/code-oss`)
///
/// A candidate counts only if `out/bootstrap-fork.js` exists inside it.
pub fn locate_code_oss(env: Option<PathBuf>, resources: &Path, dev_cache: &Path) -> Option<PathBuf> {
    if let Some(p) = env.filter(|p| has_bootstrap(p)) {
        return Some(p);
    }
    let res_exthost = resources.join("exthost");
    if has_bootstrap(&res_exthost) {
        return Some(res_exthost);
    }
    if has_bootstrap(dev_cache) {
        return Some(dev_cache.to_path_buf());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "edoctsur-locate-test-{}-{}-{tag}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seed_bootstrap(dir: &Path) {
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("bootstrap-fork.js"), "").unwrap();
    }

    #[test]
    fn locate_prefers_env_then_resources_then_dev() {
        let root = temp_dir("order");
        let env_dir = root.join("env");
        let res_dir = root.join("res");
        let res_exthost = res_dir.join("exthost");
        let dev_dir = root.join("dev");
        fs::create_dir_all(&env_dir).unwrap();
        fs::create_dir_all(&res_exthost).unwrap();
        fs::create_dir_all(&dev_dir).unwrap();

        // None has bootstrap-fork.js yet.
        assert_eq!(locate_code_oss(Some(env_dir.clone()), &res_dir, &dev_dir), None);

        // Only dev has it.
        seed_bootstrap(&dev_dir);
        assert_eq!(
            locate_code_oss(Some(env_dir.clone()), &res_dir, &dev_dir),
            Some(dev_dir.clone())
        );

        // Resources beats dev.
        seed_bootstrap(&res_exthost);
        assert_eq!(
            locate_code_oss(Some(env_dir.clone()), &res_dir, &dev_dir),
            Some(res_exthost.clone())
        );

        // Env beats resources and dev.
        seed_bootstrap(&env_dir);
        assert_eq!(
            locate_code_oss(Some(env_dir.clone()), &res_dir, &dev_dir),
            Some(env_dir.clone())
        );

        // Without env, falls back to resources.
        assert_eq!(locate_code_oss(None, &res_dir, &dev_dir), Some(res_exthost));

        let _ = fs::remove_dir_all(&root);
    }
}
