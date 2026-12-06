//! Locates the runtime resources folder (built-in extensions, themes, icons).
//! Installed builds look next to the executable (`<exe dir>/resources`); dev builds fall back to the repo's `assets/`.

use std::path::{Path, PathBuf};

/// Resolves the resources directory: `EDOCTSUR_RESOURCES` env var, else `<exe dir>/resources` if it exists,
/// else the repo's `assets/` (for `cargo run` / `cargo test`).
pub fn resources_dir() -> PathBuf {
    let env_override = std::env::var_os("EDOCTSUR_RESOURCES").filter(|v| !v.is_empty()).map(PathBuf::from);
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let dev_assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    resolve_resources(env_override, exe_dir, dev_assets)
}

/// Pure resolution logic for `resources_dir`.
pub fn resolve_resources(env_override: Option<PathBuf>, exe_dir: Option<PathBuf>, dev_assets: PathBuf) -> PathBuf {
    if let Some(dir) = env_override {
        return dir;
    }
    if let Some(exe) = exe_dir {
        let candidate = exe.join("resources");
        if candidate.is_dir() {
            return candidate;
        }
    }
    dev_assets
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fresh_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("edoctsur-resources-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn env_override_wins() {
        let root = fresh_temp_dir("env_override_wins");
        let a = root.join("override");
        let exe = root.join("exe");
        fs::create_dir_all(exe.join("resources")).unwrap();
        let dev = root.join("dev-assets");

        assert_eq!(resolve_resources(Some(a.clone()), Some(exe), dev), a);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn installed_layout_uses_exe_resources() {
        let root = fresh_temp_dir("installed_layout");
        let exe = root.join("exe");
        let expected = exe.join("resources");
        fs::create_dir_all(&expected).unwrap();
        let dev = root.join("dev-assets");

        assert_eq!(resolve_resources(None, Some(exe), dev), expected);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn dev_build_falls_back_to_repo_assets() {
        let root = fresh_temp_dir("dev_fallback");
        let exe = root.join("exe");
        fs::create_dir_all(&exe).unwrap();
        let dev = root.join("dev-assets");

        assert_eq!(resolve_resources(None, Some(exe), dev.clone()), dev);

        let _ = fs::remove_dir_all(&root);
    }
}
