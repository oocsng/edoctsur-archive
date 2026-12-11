use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    VsCode,
    VsCodium,
    Cursor,
    Windsurf,
    CodeOss,
    Zed,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::VsCode => "VS Code",
            Source::VsCodium => "VSCodium",
            Source::Cursor => "Cursor",
            Source::Windsurf => "Windsurf",
            Source::CodeOss => "Code - OSS",
            Source::Zed => "Zed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub source: Source,
    pub user_dir: PathBuf,
    pub extensions_dir: Option<PathBuf>,
}

struct SourceSpec {
    source: Source,
    user_rel: &'static [&'static str],
    ext_rel: Option<&'static [&'static str]>,
}

const SOURCES: &[SourceSpec] = &[
    SourceSpec {
        source: Source::VsCode,
        user_rel: &["Code", "User"],
        ext_rel: Some(&[".vscode", "extensions"]),
    },
    SourceSpec {
        source: Source::VsCodium,
        user_rel: &["VSCodium", "User"],
        ext_rel: Some(&[".vscode-oss", "extensions"]),
    },
    SourceSpec {
        source: Source::Cursor,
        user_rel: &["Cursor", "User"],
        ext_rel: Some(&[".cursor", "extensions"]),
    },
    SourceSpec {
        source: Source::Windsurf,
        user_rel: &["Windsurf", "User"],
        ext_rel: Some(&[".windsurf", "extensions"]),
    },
    SourceSpec {
        source: Source::CodeOss,
        user_rel: &["Code - OSS", "User"],
        ext_rel: Some(&[".vscode-oss", "extensions"]),
    },
    SourceSpec {
        source: Source::Zed,
        user_rel: &["Zed"],
        ext_rel: None,
    },
];

fn join_parts(base: &str, parts: &[&str]) -> PathBuf {
    let mut path = PathBuf::from(base);
    for part in parts {
        path.push(part);
    }
    path
}

pub fn detect(
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Vec<Found> {
    let Some(appdata) = env("APPDATA").filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let userprofile = env("USERPROFILE").filter(|s| !s.is_empty());

    let mut found = Vec::new();
    for spec in SOURCES {
        let user_dir = join_parts(&appdata, spec.user_rel);
        let extensions_dir = spec
            .ext_rel
            .and_then(|rel| userprofile.as_deref().map(|u| join_parts(u, rel)));

        let detected = match spec.source {
            Source::Zed => {
                exists(&user_dir.join("settings.json")) || exists(&user_dir.join("keymap.json"))
            }
            _ => {
                exists(&user_dir.join("settings.json"))
                    || exists(&user_dir.join("keybindings.json"))
                    || extensions_dir
                        .as_ref()
                        .is_some_and(|dir| exists(&dir.join("extensions.json")))
            }
        };

        if detected {
            found.push(Found {
                source: spec.source,
                user_dir,
                extensions_dir,
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn fake_env(key: &str) -> Option<String> {
        match key {
            "APPDATA" => Some(r"C:\A".into()),
            "USERPROFILE" => Some(r"C:\U".into()),
            _ => None,
        }
    }

    #[test]
    fn detects_each_family_member() {
        let cases: &[(Source, &str, Option<&str>, &[&str])] = &[
            (
                Source::VsCode,
                r"C:\A\Code\User",
                Some(r"C:\U\.vscode\extensions"),
                &[
                    r"C:\A\Code\User\settings.json",
                    r"C:\A\Code\User\keybindings.json",
                    r"C:\U\.vscode\extensions\extensions.json",
                ],
            ),
            (
                Source::VsCodium,
                r"C:\A\VSCodium\User",
                Some(r"C:\U\.vscode-oss\extensions"),
                &[
                    r"C:\A\VSCodium\User\settings.json",
                    r"C:\A\VSCodium\User\keybindings.json",
                    r"C:\U\.vscode-oss\extensions\extensions.json",
                ],
            ),
            (
                Source::Cursor,
                r"C:\A\Cursor\User",
                Some(r"C:\U\.cursor\extensions"),
                &[
                    r"C:\A\Cursor\User\settings.json",
                    r"C:\A\Cursor\User\keybindings.json",
                    r"C:\U\.cursor\extensions\extensions.json",
                ],
            ),
            (
                Source::Windsurf,
                r"C:\A\Windsurf\User",
                Some(r"C:\U\.windsurf\extensions"),
                &[
                    r"C:\A\Windsurf\User\settings.json",
                    r"C:\A\Windsurf\User\keybindings.json",
                    r"C:\U\.windsurf\extensions\extensions.json",
                ],
            ),
            (
                Source::CodeOss,
                r"C:\A\Code - OSS\User",
                Some(r"C:\U\.vscode-oss\extensions"),
                &[
                    r"C:\A\Code - OSS\User\settings.json",
                    r"C:\A\Code - OSS\User\keybindings.json",
                    r"C:\U\.vscode-oss\extensions\extensions.json",
                ],
            ),
            (
                Source::Zed,
                r"C:\A\Zed",
                None,
                &[r"C:\A\Zed\settings.json", r"C:\A\Zed\keymap.json"],
            ),
        ];

        assert!(detect(&fake_env, &|_| false).is_empty());

        for &(source, user_dir, ext_dir, triggers) in cases {
            for &trigger in triggers {
                let present: HashSet<PathBuf> = [PathBuf::from(trigger)].into_iter().collect();
                let found = detect(&fake_env, &|p| present.contains(p));
                let entry = found.iter().find(|f| f.source == source);
                assert_eq!(
                    entry,
                    Some(&Found {
                        source,
                        user_dir: PathBuf::from(user_dir),
                        extensions_dir: ext_dir.map(PathBuf::from),
                    }),
                    "trigger {trigger} should detect {source:?}"
                );
            }
        }
    }
}
