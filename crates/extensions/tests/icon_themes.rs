use std::path::{Path, PathBuf};

use edoctsur_extensions::{Icon, IconTheme};
use edoctsur_theme::{Rgba, ThemeKind};

fn repo_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn write_temp_theme(json: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("theme.json");
    std::fs::write(&path, json).unwrap();
    (dir, path)
}

#[test]
fn seti_rust_file_gets_rust_glyph() {
    let seti_path = repo_path("../../assets/extensions/theme-seti/icons/vs-seti-icon-theme.json");
    let dark = IconTheme::load(&seti_path, ThemeKind::Dark).expect("seti dark loads");

    assert_eq!(dark.fonts().len(), 1);
    assert!(dark.fonts()[0].ends_with(Path::new("seti.ttf")));
    assert!(!dark.hides_explorer_arrows());
    assert_eq!(dark.folder_icon("src", false, false), None);

    assert_eq!(
        dark.file_icon("main.rs", "rust"),
        Some(Icon::Glyph {
            font_family: "seti".into(),
            ch: '\u{E082}',
            color: Rgba::parse("#6d8086"),
            size: Some("150%".into()),
        })
    );

    // Light section overrides dark colour for Rust.
    let light = IconTheme::load(&seti_path, ThemeKind::Light).expect("seti light loads");
    assert_eq!(
        light.file_icon("main.rs", "rust"),
        Some(Icon::Glyph {
            font_family: "seti".into(),
            ch: '\u{E082}',
            color: Rgba::parse("#627379"),
            size: Some("150%".into()),
        })
    );
}

#[test]
fn file_name_beats_extension() {
    let (_dir, path) = write_temp_theme(
        r##"{
            "fonts": [{ "id": "f", "src": [{ "path": "./f.ttf" }] }],
            "iconDefinitions": {
                "_cargo": { "fontCharacter": "\\E001", "fontColor": "#112233" },
                "_toml": { "fontCharacter": "\\E002", "fontColor": "#445566" }
            },
            "fileNames": { "cargo.toml": "_cargo" },
            "fileExtensions": { "toml": "_toml" }
        }"##,
    );
    let theme = IconTheme::load(&path, ThemeKind::Dark).unwrap();
    assert_eq!(
        theme.file_icon("Cargo.toml", "toml"),
        Some(Icon::Glyph {
            font_family: "f".into(),
            ch: '\u{E001}',
            color: Rgba::parse("#112233"),
            size: None,
        })
    );
    assert_eq!(
        theme.file_icon("other.TOML", "toml"),
        Some(Icon::Glyph {
            font_family: "f".into(),
            ch: '\u{E002}',
            color: Rgba::parse("#445566"),
            size: None,
        })
    );
}

#[test]
fn longest_compound_extension_wins() {
    let (_dir, path) = write_temp_theme(
        r##"{
            "fonts": [{ "id": "f", "src": [{ "path": "./f.ttf" }] }],
            "iconDefinitions": {
                "_ts": { "fontCharacter": "\\E010" },
                "_dts": { "fontCharacter": "\\E011" }
            },
            "fileExtensions": {
                "ts": "_ts",
                "d.ts": "_dts"
            }
        }"##,
    );
    let theme = IconTheme::load(&path, ThemeKind::Dark).unwrap();
    assert_eq!(
        theme.file_icon("x.d.ts", "typescript"),
        Some(Icon::Glyph {
            font_family: "f".into(),
            ch: '\u{E011}',
            color: None,
            size: None,
        })
    );
    assert_eq!(
        theme.file_icon("x.ts", "typescript"),
        Some(Icon::Glyph {
            font_family: "f".into(),
            ch: '\u{E010}',
            color: None,
            size: None,
        })
    );
}

#[test]
fn language_id_fallback_then_default() {
    let (_dir, path) = write_temp_theme(
        r##"{
            "fonts": [{ "id": "f", "src": [{ "path": "./f.ttf" }] }],
            "iconDefinitions": {
                "_lang": { "fontCharacter": "\\E020" },
                "_default": { "fontCharacter": "\\E021" }
            },
            "languageIds": { "python": "_lang" },
            "file": "_default"
        }"##,
    );
    let theme = IconTheme::load(&path, ThemeKind::Dark).unwrap();
    assert_eq!(
        theme.file_icon("script", "python"),
        Some(Icon::Glyph {
            font_family: "f".into(),
            ch: '\u{E020}',
            color: None,
            size: None,
        })
    );
    assert_eq!(
        theme.file_icon("unknown.xyz", "plaintext"),
        Some(Icon::Glyph {
            font_family: "f".into(),
            ch: '\u{E021}',
            color: None,
            size: None,
        })
    );
}

#[test]
fn broken_icon_theme_is_an_error_not_a_panic() {
    let (_dir, bad_json) = write_temp_theme("{ not valid json");
    assert!(IconTheme::load(&bad_json, ThemeKind::Dark).is_err());

    let (_dir2, non_obj) = write_temp_theme("[1, 2, 3]");
    assert!(IconTheme::load(&non_obj, ThemeKind::Dark).is_err());

    assert!(IconTheme::load(Path::new("nonexistent-icon-theme.json"), ThemeKind::Dark).is_err());
}

#[test]
fn material_svg_fixture_resolves_images_folders_light_and_hides_arrows() {
    let fixture_path = repo_path("tests/fixtures/material-icon-theme/material-icons.json");
    let base_dir = fixture_path.parent().unwrap();

    let dark = IconTheme::load(&fixture_path, ThemeKind::Dark).expect("material dark loads");
    assert!(dark.fonts().is_empty());
    assert!(dark.hides_explorer_arrows());

    // File icon resolved to SVG Image path.
    assert_eq!(
        dark.file_icon("lib.rs", "rust"),
        Some(Icon::Image(base_dir.join("icons/rust.svg")))
    );
    assert_eq!(
        dark.file_icon("README", "plaintext"),
        Some(Icon::Image(base_dir.join("icons/file.svg")))
    );

    // Folder names (case-insensitive) & expanded vs collapsed.
    assert_eq!(
        dark.folder_icon("SRC", false, false),
        Some(Icon::Image(base_dir.join("icons/folder-src.svg")))
    );
    assert_eq!(
        dark.folder_icon("src", true, false),
        Some(Icon::Image(base_dir.join("icons/folder-src-open.svg")))
    );
    // Generic folder fallback.
    assert_eq!(
        dark.folder_icon("other", false, false),
        Some(Icon::Image(base_dir.join("icons/folder.svg")))
    );
    assert_eq!(
        dark.folder_icon("other", true, false),
        Some(Icon::Image(base_dir.join("icons/folder-open.svg")))
    );
    // Root folder names & generic root folder.
    assert_eq!(
        dark.folder_icon("workspace", false, true),
        Some(Icon::Image(base_dir.join("icons/folder-root-ws.svg")))
    );
    assert_eq!(
        dark.folder_icon("workspace", true, true),
        Some(Icon::Image(base_dir.join("icons/folder-root-ws-open.svg")))
    );
    assert_eq!(
        dark.folder_icon("any-root", false, true),
        Some(Icon::Image(base_dir.join("icons/folder-root.svg")))
    );
    assert_eq!(
        dark.folder_icon("any-root", true, true),
        Some(Icon::Image(base_dir.join("icons/folder-root-open.svg")))
    );

    // Light section overrides.
    let light = IconTheme::load(&fixture_path, ThemeKind::Light).expect("material light loads");
    assert_eq!(
        light.file_icon("README", "plaintext"),
        Some(Icon::Image(base_dir.join("icons/file-light.svg")))
    );
    // Non-overridden entries from dark base still apply in light mode.
    assert_eq!(
        light.file_icon("lib.rs", "rust"),
        Some(Icon::Image(base_dir.join("icons/rust.svg")))
    );
    assert_eq!(
        light.folder_icon("src", false, false),
        Some(Icon::Image(base_dir.join("icons/folder-src-light.svg")))
    );
}

#[test]
fn builtin_vs_minimal_jsonc_loads() {
    let minimal = repo_path("../../assets/extensions/theme-defaults/fileicons/vs_minimal-icon-theme.json");
    let dark = IconTheme::load(&minimal, ThemeKind::Dark).expect("vs-minimal dark loads");
    let light = IconTheme::load(&minimal, ThemeKind::Light).expect("vs-minimal light loads");
    assert!(matches!(dark.file_icon("a.txt", "plaintext"), Some(Icon::Image(p)) if p.ends_with("document-dark.svg")));
    assert!(matches!(light.file_icon("a.txt", "plaintext"), Some(Icon::Image(p)) if p.ends_with("document-light.svg")));
}
