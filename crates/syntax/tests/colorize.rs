use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use edoctsur_extensions::{GrammarContribution, LanguageRegistry, contributions, scan};
use edoctsur_syntax::Registry;
use serde_json::Value;

struct TestEnv {
    languages: LanguageRegistry,
    registry: Registry,
    fixtures_dir: PathBuf,
    results_dir: PathBuf,
}

fn env() -> &'static TestEnv {
    static ENV: OnceLock<TestEnv> = OnceLock::new();
    ENV.get_or_init(|| {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir
            .parent()
            .and_then(Path::parent)
            .expect("crates/syntax lives two levels below repo root");
        let ext_dir = repo_root.join("assets").join("extensions");
        let (exts, warnings) = scan(&[(ext_dir, true)]);
        assert!(warnings.is_empty(), "unexpected extension scan warnings: {warnings:?}");
        let contribs = contributions(&exts);
        let languages = LanguageRegistry::new(&contribs.languages);
        let registry = Registry::new(&contribs.grammars);
        let golden = manifest_dir.join("tests/golden/colorize");
        TestEnv {
            languages,
            registry,
            fixtures_dir: golden.join("fixtures"),
            results_dir: golden.join("results"),
        }
    })
}

fn split_lines(content: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let bytes = content.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            lines.push(&content[start..i]);
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 2;
            } else {
                i += 1;
            }
            start = i;
        } else if bytes[i] == b'\n' {
            lines.push(&content[start..i]);
            i += 1;
            start = i;
        } else {
            i += 1;
        }
    }
    lines.push(&content[start..]);
    lines
}

#[derive(Debug, PartialEq, Eq)]
struct FlatToken {
    line: usize,
    text: String,
    scopes: String,
}

fn check_fixture(fixture: &str) {
    let e = env();
    let fixture_path = e.fixtures_dir.join(fixture);
    let result_name = format!("{}.json", fixture.replacen('.', "_", 1));
    let result_path = e.results_dir.join(&result_name);

    let content = std::fs::read_to_string(&fixture_path)
        .unwrap_or_else(|err| panic!("failed to read fixture {}: {err}", fixture_path.display()));
    let expected_raw = std::fs::read_to_string(&result_path)
        .unwrap_or_else(|err| panic!("failed to read result {}: {err}", result_path.display()));
    let expected_json: Vec<Value> = serde_json::from_str(&expected_raw)
        .unwrap_or_else(|err| panic!("invalid JSON in {}: {err}", result_path.display()));

    let lines = split_lines(&content);
    let first_line = lines.first().copied().unwrap_or("");
    let lang_id = e.languages.detect(fixture, first_line);
    let scope = e
        .registry
        .scope_for_language(lang_id)
        .unwrap_or_else(|| panic!("{fixture}: no grammar scope for detected language {lang_id:?}"));
    let grammar = e
        .registry
        .grammar(scope)
        .unwrap_or_else(|| panic!("{fixture}: failed to load grammar {scope:?}"));

    let mut actual: Vec<FlatToken> = Vec::new();
    let mut state = grammar.initial_state();
    for (line_idx, line) in lines.iter().enumerate() {
        let tokenized = grammar.tokenize_line(&e.registry, line, &state);
        state = tokenized.end_state;

        let mut line_tokens: Vec<FlatToken> = Vec::new();
        for (i, tok) in tokenized.tokens.iter().enumerate() {
            let end = tokenized
                .tokens
                .get(i + 1)
                .map_or(line.len(), |next| next.start);
            let text = &line[tok.start..end];
            let scopes = tok
                .scopes
                .iter()
                .map(|s| s.as_ref())
                .collect::<Vec<_>>()
                .join(" ");
            if let Some(prev) = line_tokens.last_mut()
                && prev.scopes == scopes
            {
                prev.text.push_str(text);
            } else {
                line_tokens.push(FlatToken {
                    line: line_idx + 1,
                    text: text.to_owned(),
                    scopes,
                });
            }
        }
        actual.extend(line_tokens.into_iter().filter(|t| !t.text.is_empty()));
    }

    let expected: Vec<(String, String)> = expected_json
        .iter()
        .map(|entry| {
            let c = entry["c"].as_str().expect("missing c").to_owned();
            let t = entry["t"].as_str().expect("missing t").to_owned();
            (c, t)
        })
        .collect();

    let min_len = actual.len().min(expected.len());
    for i in 0..min_len {
        if actual[i].text != expected[i].0 || actual[i].scopes != expected[i].1 {
            panic!(
                "fixture {fixture} (lang={lang_id}, scope={scope}): mismatch at token #{i} (line {})\n  expected: text={:?} scopes={:?}\n  actual:   text={:?} scopes={:?}",
                actual[i].line, expected[i].0, expected[i].1, actual[i].text, actual[i].scopes
            );
        }
    }
    if actual.len() != expected.len() {
        let next_exp = expected.get(min_len);
        let next_act = actual.get(min_len);
        panic!(
            "fixture {fixture} (lang={lang_id}, scope={scope}): token count mismatch (expected {}, actual {})\n  first extra expected: {next_exp:?}\n  first extra actual:   {next_act:?}",
            expected.len(),
            actual.len()
        );
    }
}

macro_rules! colorize_tests {
    ($( $(#[$meta:meta])* ($name:ident, $file:literal), )*) => {
        $(
            $(#[$meta])*
            #[test]
            fn $name() {
                check_fixture($file);
            }
        )*
    };
}

colorize_tests! {
    (fixture_12750_html, "12750.html"),
    (fixture_13448_html, "13448.html"),
    (fixture_14119_less, "14119.less"),
    (fixture_25920_html, "25920.html"),
    (commit_editmsg, "COMMIT_EDITMSG"),
    (dockerfile, "Dockerfile"),
    (basic_java, "basic.java"),
    (git_rebase_todo, "git-rebase-todo"),
    (issue_1550_yaml, "issue-1550.yaml"),
    (issue_224862_yaml, "issue-224862.yaml"),
    (issue_279576_md, "issue-279576.md"),
    (issue_28354_php, "issue-28354.php"),
    (issue_4008_yaml, "issue-4008.yaml"),
    (issue_6303_yaml, "issue-6303.yaml"),
    (issue_76997_php, "issue-76997.php"),
    (makefile, "makefile"),
    (md_math_md, "md-math.md"),
    (test_13777_go, "test-13777.go"),
    (test_166781_rs, "test-166781.rs"),
    (test_173216_sh, "test-173216.sh"),
    (test_173224_sh, "test-173224.sh"),
    (test_173336_sh, "test-173336.sh"),
    (test_23630_cpp, "test-23630.cpp"),
    (test_23850_cpp, "test-23850.cpp"),
    (test_241001_ts, "test-241001.ts"),
    (test_33886_md, "test-33886.md"),
    (test_4287_pug, "test-4287.pug"),
    (test_6611_rs, "test-6611.rs"),
    (test_7115_xml, "test-7115.xml"),
    (test_78769_cpp, "test-78769.cpp"),
    (test_80644_cpp, "test-80644.cpp"),
    (test_brackets_tsx, "test-brackets.tsx"),
    (test_cssvariables_less, "test-cssvariables.less"),
    (test_cssvariables_scss, "test-cssvariables.scss"),
    (test_embedding_html, "test-embedding.html"),
    (test_freeze_56377_py, "test-freeze-56377.py"),
    (test_freeze_56476_ps1, "test-freeze-56476.ps1"),
    (test_function_inv_ts, "test-function-inv.ts"),
    (test_issue11_ts, "test-issue11.ts"),
    (test_issue241715_ts, "test-issue241715.ts"),
    (test_issue5431_ts, "test-issue5431.ts"),
    (test_issue5465_ts, "test-issue5465.ts"),
    (test_issue5566_ts, "test-issue5566.ts"),
    (test_jsdoc_multiline_type_ts, "test-jsdoc-multiline-type.ts"),
    (test_keywords_ts, "test-keywords.ts"),
    (test_members_ts, "test-members.ts"),
    (test_object_literals_ts, "test-object-literals.ts"),
    (test_regex_coffee, "test-regex.coffee"),
    (test_strings_ts, "test-strings.ts"),
    (test_this_ts, "test-this.ts"),
    (test_variables_css, "test-variables.css"),
    (test_bat, "test.bat"),
    (test_bib, "test.bib"),
    (test_c, "test.c"),
    (test_cc, "test.cc"),
    (test_clj, "test.clj"),
    (test_code_snippets, "test.code-snippets"),
    (test_coffee, "test.coffee"),
    (test_cpp, "test.cpp"),
    (test_cs, "test.cs"),
    (test_cshtml, "test.cshtml"),
    (test_css, "test.css"),
    (test_cu, "test.cu"),
    (test_dart, "test.dart"),
    (test_diff, "test.diff"),
    (test_env, "test.env"),
    (test_fs, "test.fs"),
    (test_go, "test.go"),
    (test_groovy, "test.groovy"),
    (test_handlebars, "test.handlebars"),
    (test_hbs, "test.hbs"),
    (test_hlsl, "test.hlsl"),
    (test_html, "test.html"),
    (test_ini, "test.ini"),
    (test_jl, "test.jl"),
    (test_js, "test.js"),
    (test_json, "test.json"),
    (test_jsx, "test.jsx"),
    (test_less, "test.less"),
    (test_log, "test.log"),
    (test_lua, "test.lua"),
    (test_m, "test.m"),
    (test_md, "test.md"),
    (test_mm, "test.mm"),
    (test_p6, "test.p6"),
    (test_php, "test.php"),
    (test_pl, "test.pl"),
    (test_ps1, "test.ps1"),
    (test_pug, "test.pug"),
    (test_py, "test.py"),
    (test_r, "test.r"),
    (test_rb, "test.rb"),
    (test_regexp_ts, "test.regexp.ts"),
    (test_rs, "test.rs"),
    (test_rst, "test.rst"),
    (test_scss, "test.scss"),
    (test_sh, "test.sh"),
    (test_shader, "test.shader"),
    (test_sql, "test.sql"),
    (test_sty, "test.sty"),
    (test_swift, "test.swift"),
    (test_tex, "test.tex"),
    (test_ts, "test.ts"),
    (test_vb, "test.vb"),
    (test_xml, "test.xml"),
    (test_yaml, "test.yaml"),
    (test2_pl, "test2.pl"),
    (test6916_js, "test6916.js"),
    (tsconfig_off_json, "tsconfig_off.json"),
}

#[test]
fn missing_and_broken_grammars_return_none_without_panicking() {
    let dir = tempfile::tempdir().unwrap();
    let bad_json = dir.path().join("bad.json");
    std::fs::write(&bad_json, "{ not valid json").unwrap();
    let bad_plist = dir.path().join("bad.tmLanguage");
    std::fs::write(&bad_plist, "<plist><broken").unwrap();
    let missing = dir.path().join("does-not-exist.json");

    let reg = Registry::new(&[
        GrammarContribution {
            language: Some("badjson".into()),
            scope_name: "source.badjson".into(),
            path: bad_json,
            embedded_languages: Default::default(),
            injection_to: Vec::new(),
        },
        GrammarContribution {
            language: Some("badplist".into()),
            scope_name: "source.badplist".into(),
            path: bad_plist,
            embedded_languages: Default::default(),
            injection_to: Vec::new(),
        },
        GrammarContribution {
            language: Some("missing".into()),
            scope_name: "source.missing".into(),
            path: missing,
            embedded_languages: Default::default(),
            injection_to: Vec::new(),
        },
    ]);

    assert_eq!(reg.scope_for_language("badjson"), Some("source.badjson"));
    assert!(reg.grammar("source.badjson").is_none());
    assert!(reg.grammar("source.badplist").is_none());
    assert!(reg.grammar("source.missing").is_none());
    assert!(reg.grammar("source.unknown").is_none());
}

#[test]
fn invalid_regex_and_unknown_include_do_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("broken_rules.tmLanguage.json");
    std::fs::write(
        &path,
        r##"{
            "scopeName": "source.broken",
            "patterns": [
                { "match": "[unclosed", "name": "invalid.regex" },
                { "include": "#nonexistent" },
                { "include": "source.nonexistent#repo" },
                { "match": "ok", "name": "keyword.ok" }
            ]
        }"##,
    )
    .unwrap();

    let reg = Registry::new(&[GrammarContribution {
        language: Some("broken".into()),
        scope_name: "source.broken".into(),
        path,
        embedded_languages: Default::default(),
        injection_to: Vec::new(),
    }]);
    let grammar = reg.grammar("source.broken").expect("grammar should still load");
    let res = grammar.tokenize_line(&reg, "ok", &grammar.initial_state());
    assert_eq!(res.tokens.len(), 1);
    assert_eq!(res.tokens[0].start, 0);
    let scopes: Vec<&str> = res.tokens[0].scopes.iter().map(|s| s.as_ref()).collect();
    assert_eq!(scopes, vec!["source.broken", "keyword.ok"]);
}

#[test]
fn empty_match_does_not_infinite_loop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.tmLanguage.json");
    std::fs::write(
        &path,
        r#"{
            "scopeName": "source.empty",
            "patterns": [
                { "match": "(?=a)", "name": "meta.lookahead" },
                { "begin": "(?=b)", "end": "(?=b)", "name": "meta.empty.block" }
            ]
        }"#,
    )
    .unwrap();

    let reg = Registry::new(&[GrammarContribution {
        language: Some("empty".into()),
        scope_name: "source.empty".into(),
        path,
        embedded_languages: Default::default(),
        injection_to: Vec::new(),
    }]);
    let grammar = reg.grammar("source.empty").expect("grammar loads");
    let res = grammar.tokenize_line(&reg, "abc", &grammar.initial_state());
    assert!(!res.tokens.is_empty());
}

#[test]
fn state_stack_distinguishes_dynamic_end_backrefs_and_converges() {
    let e = env();
    let rust = e
        .registry
        .grammar("source.rust")
        .expect("source.rust loads");
    let init = rust.initial_state();

    let s1 = rust.tokenize_line(&e.registry, "let a = 1;", &init).end_state;
    let s2 = rust.tokenize_line(&e.registry, "let b = 2;", &s1).end_state;
    assert_eq!(s1, s2, "root state must converge across lines");

    let raw1 = rust
        .tokenize_line(&e.registry, "let a = r#\"open", &s1)
        .end_state;
    let raw2 = rust
        .tokenize_line(&e.registry, "let b = r##\"open", &s1)
        .end_state;
    assert_ne!(
        raw1, raw2,
        "raw strings with different # counts must have distinct end states"
    );
}

#[test]
fn largest_fixture_tokenizes_well_under_one_second() {
    let e = env();
    let scss = e
        .registry
        .grammar("source.css.scss")
        .expect("source.css.scss loads");
    let content = std::fs::read_to_string(e.fixtures_dir.join("test.scss")).unwrap();
    let lines = split_lines(&content);

    let start = std::time::Instant::now();
    let mut state = scss.initial_state();
    for line in &lines {
        state = scss.tokenize_line(&e.registry, line, &state).end_state;
    }
    let elapsed = start.elapsed();
    assert!(
        elapsed.as_millis() < 1000,
        "test.scss took {elapsed:?} in debug, expected well under 1s"
    );
}

#[test]
fn injection_priority_orders_left_local_default_right() {
    let dir = tempfile::tempdir().unwrap();
    let host_path = dir.path().join("host.tmLanguage.json");
    let left_path = dir.path().join("left.tmLanguage.json");
    std::fs::write(
        &host_path,
        r#"{
            "scopeName": "source.host",
            "patterns": [
                { "match": "alpha|beta", "name": "local.hit" }
            ],
            "injections": {
                "R:source.host": {
                    "patterns": [
                        { "match": "gamma|delta", "name": "right.hit" }
                    ]
                },
                "source.host": {
                    "patterns": [
                        { "match": "beta|gamma", "name": "default.hit" }
                    ]
                }
            }
        }"#,
    )
    .unwrap();
    std::fs::write(
        &left_path,
        r#"{
            "scopeName": "source.left",
            "injectionSelector": "L:source.host",
            "patterns": [
                { "match": "alpha", "name": "left.hit" }
            ]
        }"#,
    )
    .unwrap();

    let reg = Registry::new(&[
        GrammarContribution {
            language: Some("host".into()),
            scope_name: "source.host".into(),
            path: host_path,
            embedded_languages: Default::default(),
            injection_to: Vec::new(),
        },
        GrammarContribution {
            language: None,
            scope_name: "source.left".into(),
            path: left_path,
            embedded_languages: Default::default(),
            injection_to: vec!["source.host".into()],
        },
    ]);
    let grammar = reg.grammar("source.host").expect("host grammar loads");
    let line = "alpha beta gamma delta";
    let res = grammar.tokenize_line(&reg, line, &grammar.initial_state());
    let hits: Vec<(&str, &str)> = res
        .tokens
        .iter()
        .enumerate()
        .filter_map(|(i, tok)| {
            let end = res.tokens.get(i + 1).map_or(line.len(), |n| n.start);
            let text = line[tok.start..end].trim();
            if text.is_empty() {
                None
            } else {
                Some((text, tok.scopes.last().unwrap().as_ref()))
            }
        })
        .collect();
    assert_eq!(
        hits,
        vec![
            ("alpha", "left.hit"),
            ("beta", "local.hit"),
            ("gamma", "default.hit"),
            ("delta", "right.hit"),
        ]
    );
}

#[test]
fn begin_while_backrefs_distinguish_states_and_terminate_when_while_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("quote.tmLanguage.json");
    std::fs::write(
        &path,
        r#"{
            "scopeName": "source.quote",
            "patterns": [
                {
                    "name": "markup.quote",
                    "begin": "^(>+)\\s*",
                    "while": "^\\1\\s*",
                    "whileCaptures": {
                        "0": { "name": "punctuation.quote.cont" }
                    },
                    "patterns": [
                        { "match": "hi", "name": "keyword.hi" }
                    ]
                }
            ]
        }"#,
    )
    .unwrap();

    let reg = Registry::new(&[GrammarContribution {
        language: Some("quote".into()),
        scope_name: "source.quote".into(),
        path,
        embedded_languages: Default::default(),
        injection_to: Vec::new(),
    }]);
    let grammar = reg.grammar("source.quote").expect("quote grammar loads");
    let init = grammar.initial_state();

    let s_one = grammar.tokenize_line(&reg, "> a", &init).end_state;
    let s_two = grammar.tokenize_line(&reg, ">> a", &init).end_state;
    assert_ne!(s_one, s_two, "different while backrefs must produce distinct states");

    let cont = grammar.tokenize_line(&reg, ">> hi", &s_two);
    assert_eq!(cont.end_state, s_two);
    let cont_scopes: Vec<&str> = cont.tokens.last().unwrap().scopes.iter().map(|s| s.as_ref()).collect();
    assert_eq!(cont_scopes, vec!["source.quote", "markup.quote", "keyword.hi"]);

    // Only one `>` fails the `>>` while condition and pops back to root.
    let ended = grammar.tokenize_line(&reg, "plain", &s_two);
    assert_eq!(ended.end_state, grammar.tokenize_line(&reg, "plain", &init).end_state);
}

#[test]
fn invalid_while_and_injection_rules_do_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("broken_t6.tmLanguage.json");
    std::fs::write(
        &path,
        r#"{
            "scopeName": "source.broken6",
            "patterns": [
                { "begin": "^go", "while": "[unclosed", "name": "meta.broken" },
                { "match": "ok", "name": "keyword.ok" }
            ],
            "injections": {
                "((invalid": { "patterns": [{ "match": "x", "name": "x" }] },
                "L:source.broken6": { "patterns": [{ "match": "[bad", "name": "bad" }] }
            }
        }"#,
    )
    .unwrap();

    let reg = Registry::new(&[GrammarContribution {
        language: Some("broken6".into()),
        scope_name: "source.broken6".into(),
        path,
        embedded_languages: Default::default(),
        injection_to: vec!["source.broken6".into()],
    }]);
    let grammar = reg.grammar("source.broken6").expect("grammar still loads");
    let s1 = grammar.tokenize_line(&reg, "go", &grammar.initial_state()).end_state;
    let l2 = grammar.tokenize_line(&reg, "ok", &s1);
    let scopes: Vec<&str> = l2.tokens[0].scopes.iter().map(|s| s.as_ref()).collect();
    assert_eq!(scopes, vec!["source.broken6", "keyword.ok"]);
}
