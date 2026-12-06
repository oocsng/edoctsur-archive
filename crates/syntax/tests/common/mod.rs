use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use edoctsur_extensions::{LanguageRegistry, ThemeContribution, contributions, scan};
use edoctsur_syntax::Registry;
use serde_json::Value;

#[allow(dead_code)]
pub struct TestEnv {
    pub languages: LanguageRegistry,
    pub registry: Registry,
    pub themes: Vec<ThemeContribution>,
    pub fixtures_dir: PathBuf,
    pub results_dir: PathBuf,
    pub golden_dir: PathBuf,
}

pub fn env() -> &'static TestEnv {
    static ENV: OnceLock<TestEnv> = OnceLock::new();
    ENV.get_or_init(|| {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir
            .parent()
            .and_then(Path::parent)
            .expect("crates/syntax lives two levels below repo root");
        let ext_dir = repo_root.join("assets").join("extensions");
        let (exts, warnings) = scan(&[(ext_dir, true)]);
        assert!(
            warnings.is_empty(),
            "unexpected extension scan warnings: {warnings:?}"
        );
        let contribs = contributions(&exts);
        let languages = LanguageRegistry::new(&contribs.languages);
        let registry = Registry::new(&contribs.grammars);
        let golden_dir = manifest_dir.join("tests/golden");
        let colorize = golden_dir.join("colorize");
        TestEnv {
            languages,
            registry,
            themes: contribs.themes,
            fixtures_dir: colorize.join("fixtures"),
            results_dir: colorize.join("results"),
            golden_dir,
        }
    })
}

pub fn split_lines(content: &str) -> Vec<&str> {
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
pub struct FlatToken {
    pub line: usize,
    pub text: String,
    pub scopes: Vec<Arc<str>>,
    pub scopes_joined: String,
}

pub fn tokenize_fixture(fixture: &str) -> (String, String, Vec<FlatToken>, Vec<Value>) {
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
    let lang_id = e.languages.detect(fixture, first_line).to_owned();
    let scope = e
        .registry
        .scope_for_language(&lang_id)
        .unwrap_or_else(|| panic!("{fixture}: no grammar scope for detected language {lang_id:?}"))
        .to_owned();
    let grammar = e
        .registry
        .grammar(&scope)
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
            let scopes_joined = tok
                .scopes
                .iter()
                .map(|s| s.as_ref())
                .collect::<Vec<_>>()
                .join(" ");
            if let Some(prev) = line_tokens.last_mut()
                && prev.scopes_joined == scopes_joined
            {
                prev.text.push_str(text);
            } else {
                line_tokens.push(FlatToken {
                    line: line_idx + 1,
                    text: text.to_owned(),
                    scopes: tok.scopes.clone(),
                    scopes_joined,
                });
            }
        }
        actual.extend(line_tokens.into_iter().filter(|t| !t.text.is_empty()));
    }

    (lang_id, scope, actual, expected_json)
}

#[allow(dead_code)]
pub const ALL_FIXTURES: &[&str] = &[
    "12750.html",
    "13448.html",
    "14119.less",
    "25920.html",
    "COMMIT_EDITMSG",
    "Dockerfile",
    "basic.java",
    "git-rebase-todo",
    "issue-1550.yaml",
    "issue-224862.yaml",
    "issue-279576.md",
    "issue-28354.php",
    "issue-4008.yaml",
    "issue-6303.yaml",
    "issue-76997.php",
    "makefile",
    "md-math.md",
    "test-13777.go",
    "test-166781.rs",
    "test-173216.sh",
    "test-173224.sh",
    "test-173336.sh",
    "test-23630.cpp",
    "test-23850.cpp",
    "test-241001.ts",
    "test-33886.md",
    "test-4287.pug",
    "test-6611.rs",
    "test-7115.xml",
    "test-78769.cpp",
    "test-80644.cpp",
    "test-brackets.tsx",
    "test-cssvariables.less",
    "test-cssvariables.scss",
    "test-embedding.html",
    "test-freeze-56377.py",
    "test-freeze-56476.ps1",
    "test-function-inv.ts",
    "test-issue11.ts",
    "test-issue241715.ts",
    "test-issue5431.ts",
    "test-issue5465.ts",
    "test-issue5566.ts",
    "test-jsdoc-multiline-type.ts",
    "test-keywords.ts",
    "test-members.ts",
    "test-object-literals.ts",
    "test-regex.coffee",
    "test-strings.ts",
    "test-this.ts",
    "test-variables.css",
    "test.bat",
    "test.bib",
    "test.c",
    "test.cc",
    "test.clj",
    "test.code-snippets",
    "test.coffee",
    "test.cpp",
    "test.cs",
    "test.cshtml",
    "test.css",
    "test.cu",
    "test.dart",
    "test.diff",
    "test.env",
    "test.fs",
    "test.go",
    "test.groovy",
    "test.handlebars",
    "test.hbs",
    "test.hlsl",
    "test.html",
    "test.ini",
    "test.jl",
    "test.js",
    "test.json",
    "test.jsx",
    "test.less",
    "test.log",
    "test.lua",
    "test.m",
    "test.md",
    "test.mm",
    "test.p6",
    "test.php",
    "test.pl",
    "test.ps1",
    "test.pug",
    "test.py",
    "test.r",
    "test.rb",
    "test.regexp.ts",
    "test.rs",
    "test.rst",
    "test.scss",
    "test.sh",
    "test.shader",
    "test.sql",
    "test.sty",
    "test.swift",
    "test.tex",
    "test.ts",
    "test.vb",
    "test.xml",
    "test.yaml",
    "test2.pl",
    "test6916.js",
    "tsconfig_off.json",
];
