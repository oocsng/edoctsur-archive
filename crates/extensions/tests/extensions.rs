use std::path::{Path, PathBuf};

use edoctsur_extensions::{contributions, scan};

fn fixture(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(rel)
}

#[test]
fn resolves_nls_labels() {
    let (exts, warnings) = scan(&[(fixture("nls"), true)]);
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert_eq!(exts.len(), 1);
    assert_eq!(exts[0].id, "testpub.theme-dark-x");
    // Missing key stays verbatim.
    assert_eq!(
        exts[0].manifest.get("displayName").and_then(|v| v.as_str()),
        Some("%missingKey%")
    );

    let c = contributions(&exts);
    assert_eq!(c.themes.len(), 1);
    assert_eq!(c.themes[0].label, "Dark X");
    // Theme without explicit `id` falls back to resolved `label`.
    assert_eq!(c.themes[0].id, "Dark X");
    assert_eq!(c.themes[0].ui_theme, "vs-dark");
    assert!(c.themes[0].path.is_absolute());
    assert!(c.themes[0].path.ends_with(Path::new("themes/dark-x.json")));

    assert_eq!(c.icon_themes.len(), 1);
    assert_eq!(c.icon_themes[0].id, "icons-x");
    assert_eq!(c.icon_themes[0].label, "Icons X");
    assert!(c.icon_themes[0].path.is_absolute());
}

#[test]
fn user_extension_overrides_builtin() {
    let (exts, warnings) = scan(&[
        (fixture("override-builtin"), true),
        (fixture("override-user"), false),
    ]);
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert_eq!(exts.len(), 1);
    assert_eq!(exts[0].id, "acme.sample");
    assert!(!exts[0].builtin);
    assert_eq!(
        exts[0].manifest.get("displayName").and_then(|v| v.as_str()),
        Some("User Copy")
    );

    // Same override regardless of scan directory order.
    let (exts_rev, warnings_rev) = scan(&[
        (fixture("override-user"), false),
        (fixture("override-builtin"), true),
    ]);
    assert!(warnings_rev.is_empty());
    assert_eq!(exts_rev.len(), 1);
    assert!(!exts_rev[0].builtin);
    assert_eq!(
        exts_rev[0].manifest.get("displayName").and_then(|v| v.as_str()),
        Some("User Copy")
    );
}

#[test]
fn broken_manifest_is_skipped_with_warning() {
    let (exts, warnings) = scan(&[(fixture("broken"), false)]);
    assert_eq!(exts.len(), 1);
    assert_eq!(exts[0].id, "test.good");
    assert_eq!(warnings.len(), 1, "expected 1 warning, got: {warnings:?}");
}

#[test]
fn same_language_from_two_extensions_merges() {
    let (exts, warnings) = scan(&[(fixture("merge"), true)]);
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");

    let c = contributions(&exts);
    assert_eq!(c.languages.len(), 1);
    let lang = &c.languages[0];
    assert_eq!(lang.id, "x");
    assert_eq!(lang.extensions, vec![".a", ".b"]);
    assert_eq!(lang.filenames, vec!["Xfile"]);
    assert_eq!(lang.aliases, vec!["Lang X"]);
    let cfg = lang.configuration.as_ref().expect("merged configuration");
    assert!(cfg.is_absolute());
    assert!(cfg.ends_with("lang-a.json"));
}

#[test]
fn real_builtins_load() {
    let builtins = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/extensions");
    let (exts, warnings) = scan(&[(builtins, true)]);
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert!(!exts.is_empty());
    assert!(exts.iter().all(|e| e.builtin && e.id == e.id.to_lowercase()));
    assert!(exts.iter().any(|e| e.id == "vscode.rust"));

    let c = contributions(&exts);

    let dark_2026 = c
        .themes
        .iter()
        .find(|t| t.id == "Dark 2026")
        .expect("theme Dark 2026");
    assert_eq!(dark_2026.label, "Dark 2026");
    assert_eq!(dark_2026.ui_theme, "vs-dark");
    assert!(dark_2026.path.is_absolute());
    assert!(dark_2026.path.is_file());

    let seti = c
        .icon_themes
        .iter()
        .find(|t| t.id == "vs-seti")
        .expect("icon theme vs-seti");
    assert!(seti.path.is_absolute());
    assert!(seti.path.is_file());

    for id in ["rust", "cpp", "python"] {
        assert!(
            c.languages.iter().any(|l| l.id == id),
            "missing language {id}"
        );
    }

    // Merged built-in language sanity check (jsonc spans configuration-editing, json, typescript-basics).
    let jsonc = c
        .languages
        .iter()
        .find(|l| l.id == "jsonc")
        .expect("language jsonc");
    assert!(jsonc.filenames.iter().any(|f| f == "settings.json"));
    assert!(jsonc.filenames.iter().any(|f| f == "tsconfig.json"));
    assert!(jsonc.extensions.iter().any(|e| e == ".jsonc"));
    assert!(jsonc.configuration.as_ref().is_some_and(|p| p.is_file()));

    // Grammars check: embedded_languages and injection_to populated and paths exist.
    assert!(c.grammars.iter().any(|g| g.language.as_deref() == Some("rust")));
    assert!(c.grammars.iter().any(|g| !g.embedded_languages.is_empty()));
    assert!(c.grammars.iter().any(|g| !g.injection_to.is_empty()));
    assert!(c.grammars.iter().all(|g| g.path.is_absolute() && g.path.is_file()));
}
