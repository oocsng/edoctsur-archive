use std::path::PathBuf;

use edoctsur_extensions::{LanguageContribution, LanguageRegistry, contributions, scan};
use serde_json::Value;

fn builtin_registry() -> LanguageRegistry {
    let builtins = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/extensions");
    let (exts, warnings) = scan(&[(builtins, true)]);
    assert!(warnings.is_empty(), "unexpected scan warnings: {warnings:?}");
    let c = contributions(&exts);
    LanguageRegistry::new(&c.languages)
}

#[test]
fn matches_code_oss_language_detection() {
    let reg = builtin_registry();
    let golden: Value =
        serde_json::from_str(include_str!("golden/languages.json")).expect("valid golden json");

    let cases = golden["cases"].as_array().expect("cases array");
    assert!(
        cases.len() >= 80,
        "expected >= 80 golden cases, got {}",
        cases.len()
    );

    for case in cases {
        let file = case["file"].as_str().expect("case.file");
        let first_line = case["firstLine"].as_str().expect("case.firstLine");
        let expected = case["id"].as_str().expect("case.id");

        assert_eq!(
            reg.detect(file, first_line),
            expected,
            "file={file:?} first_line={first_line:?}"
        );

        // Also match when given a full POSIX path or Windows backslash path.
        let posix = format!("/work/{file}");
        assert_eq!(
            reg.detect(&posix, first_line),
            expected,
            "posix path={posix:?} first_line={first_line:?}"
        );
        if file.contains('/') {
            let win = file.replace('/', "\\");
            assert_eq!(
                reg.detect(&win, first_line),
                expected,
                "windows path={win:?} first_line={first_line:?}"
            );
        }
    }

    let names = golden["displayNames"]
        .as_object()
        .expect("displayNames object");
    assert!(!names.is_empty());
    for (id, expected) in names {
        let expected = expected.as_str().expect("displayName string");
        assert_eq!(reg.display_name(id), expected, "display_name({id:?})");
    }
}

#[test]
fn display_name_fallbacks() {
    let empty = LanguageRegistry::new(&[]);
    assert_eq!(empty.display_name("plaintext"), "Plain Text");
    assert_eq!(empty.display_name("custom-lang"), "custom-lang");

    let reg = builtin_registry();
    // Bundled language with empty aliases falls back to its id.
    assert_eq!(reg.display_name("jsx-tags"), "jsx-tags");
    assert_eq!(reg.display_name("plaintext"), "Plain Text");
}

#[test]
fn configuration_returns_registered_path() {
    let reg = builtin_registry();
    let rust_cfg = reg.configuration("rust").expect("rust configuration");
    assert!(rust_cfg.is_file(), "missing {}", rust_cfg.display());
    let jsonc_cfg = reg.configuration("jsonc").expect("jsonc configuration");
    assert!(jsonc_cfg.is_file(), "missing {}", jsonc_cfg.display());
    assert_eq!(reg.configuration("plaintext"), None);
    assert_eq!(reg.configuration("does-not-exist"), None);
}

#[test]
fn invalid_first_line_regex_is_skipped_without_panicking() {
    let langs = vec![LanguageContribution {
        id: "broken".into(),
        extensions: vec![".brk".into()],
        filenames: vec![],
        filename_patterns: vec![],
        first_line: Some("[unclosed".into()),
        aliases: vec!["Broken".into()],
        configuration: None,
    }];
    let reg = LanguageRegistry::new(&langs);
    assert_eq!(reg.detect("file.brk", ""), "broken");
    assert_eq!(reg.detect("noext", "anything"), "plaintext");
    assert_eq!(reg.display_name("broken"), "Broken");
}
