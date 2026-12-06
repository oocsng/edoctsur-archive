use std::ffi::OsStr;
use std::path::PathBuf;

use serde_json::{Value, json};

pub struct ServerSpec {
    pub id: &'static str,
    pub languages: &'static [&'static str],
    pub program: &'static str,
    pub args: &'static [&'static str],
    pub path_setting: Option<&'static str>,
    pub initialization_options: fn() -> Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
}

fn no_options() -> Option<Value> {
    None
}

fn provide_formatter() -> Option<Value> {
    Some(json!({ "provideFormatter": true }))
}

pub const BUILTIN: &[ServerSpec] = &[
    ServerSpec {
        id: "rust-analyzer",
        languages: &["rust"],
        program: "rust-analyzer",
        args: &[],
        path_setting: Some("rust-analyzer.server.path"),
        initialization_options: no_options,
    },
    ServerSpec {
        id: "clangd",
        languages: &["c", "cpp", "cuda-cpp", "objective-c", "objective-cpp"],
        program: "clangd",
        args: &[],
        path_setting: Some("clangd.path"),
        initialization_options: no_options,
    },
    ServerSpec {
        id: "gopls",
        languages: &["go"],
        program: "gopls",
        args: &[],
        path_setting: None,
        initialization_options: no_options,
    },
    ServerSpec {
        id: "basedpyright",
        languages: &["python"],
        program: "basedpyright-langserver",
        args: &["--stdio"],
        path_setting: None,
        initialization_options: no_options,
    },
    ServerSpec {
        id: "json",
        languages: &["json", "jsonc"],
        program: "vscode-json-language-server",
        args: &["--stdio"],
        path_setting: None,
        initialization_options: provide_formatter,
    },
    ServerSpec {
        id: "css",
        languages: &["css", "scss", "less"],
        program: "vscode-css-language-server",
        args: &["--stdio"],
        path_setting: None,
        initialization_options: no_options,
    },
    ServerSpec {
        id: "html",
        languages: &["html"],
        program: "vscode-html-language-server",
        args: &["--stdio"],
        path_setting: None,
        initialization_options: provide_formatter,
    },
];

pub fn for_language(language_id: &str) -> Option<&'static ServerSpec> {
    BUILTIN
        .iter()
        .find(|spec| spec.languages.contains(&language_id))
}

fn make_command(program: PathBuf, args: &[&str]) -> ServerCommand {
    ServerCommand {
        program,
        args: args.iter().map(|s| (*s).to_string()).collect(),
    }
}

pub fn resolve(
    spec: &ServerSpec,
    settings: &Value,
    path_var: Option<&OsStr>,
    pathext: Option<&OsStr>,
) -> Option<ServerCommand> {
    if let Some(key) = spec.path_setting
        && let Some(raw) = settings.get(key).and_then(|v| v.as_str())
        && !raw.is_empty()
    {
        let p = PathBuf::from(raw);
        if p.is_file() {
            return Some(make_command(p, spec.args));
        }
    }

    let path_var = path_var?;
    let exts: Vec<String> = pathext
        .map(|raw| {
            raw.to_string_lossy()
                .split(';')
                .filter(|s| !s.is_empty())
                .map(|s| {
                    if s.starts_with('.') {
                        s.to_string()
                    } else {
                        format!(".{s}")
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    // With PATHEXT (Windows) only names with one of its extensions run: npm puts an extensionless
    // shell script next to each `.cmd` shim, and that script can't be spawned.
    for dir in std::env::split_paths(path_var) {
        let found = if exts.is_empty() {
            Some(dir.join(spec.program)).filter(|p| p.is_file())
        } else {
            exts.iter().map(|ext| dir.join(format!("{}{}", spec.program, ext.to_ascii_lowercase()))).find(|p| p.is_file())
        };
        if let Some(p) = found {
            return Some(make_command(p, spec.args));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::fs;
    use serde_json::json;

    #[test]
    fn resolve_prefers_existing_setting_then_path_with_pathext() {
        let dir = tempfile::tempdir().unwrap();
        let custom_clangd = dir.path().join("custom-clangd.exe");
        let path_clangd = dir.path().join("clangd.exe");
        let json_ls = dir.path().join("vscode-json-language-server.cmd");
        fs::write(&custom_clangd, b"").unwrap();
        fs::write(&path_clangd, b"").unwrap();
        fs::write(&json_ls, b"").unwrap();
        // npm's extensionless shell script beside the shim must not be picked.
        fs::write(dir.path().join("vscode-json-language-server"), b"").unwrap();

        let clangd_spec = for_language("cpp").unwrap();
        let settings = json!({ "clangd.path": custom_clangd.to_string_lossy() });
        let cmd = resolve(
            clangd_spec,
            &settings,
            Some(dir.path().as_os_str()),
            Some(OsStr::new(".EXE;.CMD")),
        )
        .unwrap();
        assert_eq!(cmd.program, custom_clangd);

        let cmd_from_path = resolve(
            clangd_spec,
            &json!({}),
            Some(dir.path().as_os_str()),
            Some(OsStr::new(".EXE;.CMD")),
        )
        .unwrap();
        assert_eq!(cmd_from_path.program, path_clangd);

        let json_spec = for_language("json").unwrap();
        let json_cmd = resolve(
            json_spec,
            &json!({}),
            Some(dir.path().as_os_str()),
            Some(OsStr::new(".EXE;.CMD")),
        )
        .unwrap();
        assert_eq!(json_cmd.program, json_ls);
        assert_eq!(json_cmd.args, vec!["--stdio"]);
    }

    #[test]
    fn resolve_ignores_a_setting_that_names_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let path_ra = dir.path().join("rust-analyzer.exe");
        fs::write(&path_ra, b"").unwrap();

        let missing = dir.path().join("does-not-exist.exe");
        let settings = json!({ "rust-analyzer.server.path": missing.to_string_lossy() });
        let spec = for_language("rust").unwrap();

        let cmd = resolve(
            spec,
            &settings,
            Some(dir.path().as_os_str()),
            Some(OsStr::new(".EXE;.CMD")),
        )
        .unwrap();
        assert_eq!(cmd.program, path_ra);

        let none = resolve(spec, &settings, None, None);
        assert!(none.is_none());
    }

    #[test]
    fn every_builtin_language_maps_to_one_server() {
        let expected = [
            ("rust", "rust-analyzer"),
            ("c", "clangd"),
            ("cpp", "clangd"),
            ("cuda-cpp", "clangd"),
            ("objective-c", "clangd"),
            ("objective-cpp", "clangd"),
            ("go", "gopls"),
            ("python", "basedpyright"),
            ("json", "json"),
            ("jsonc", "json"),
            ("css", "css"),
            ("scss", "css"),
            ("less", "css"),
            ("html", "html"),
        ];
        for (lang, server_id) in expected {
            let matches: Vec<_> = BUILTIN
                .iter()
                .filter(|s| s.languages.contains(&lang))
                .collect();
            assert_eq!(
                matches.len(),
                1,
                "language {lang} should match exactly one server"
            );
            assert_eq!(for_language(lang).unwrap().id, server_id);
        }
        assert!(for_language("unknown-lang").is_none());
    }
}
