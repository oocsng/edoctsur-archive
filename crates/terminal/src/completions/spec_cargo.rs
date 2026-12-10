//! Declarative command spec for `cargo`, ported from Code-OSS's Fig spec
//! (`extensions/terminal-suggest/src/completions/upstream/cargo.ts`).
//!
//! Static generators ported:
//! - `configGenerator` keys (`cargo.ts:371-503`) for `--config`
//!
//! Skipped generators (subprocess or network):
//! - `packageGenerator` (`cargo.ts:130-144`): runs `cargo metadata --format-version 1 --no-deps`
//! - `directDependencyGenerator` (`cargo.ts:146-159`): runs `cargo metadata --format-version 1`
//! - `targetGenerator` (`cargo.ts:161-187`): runs `cargo metadata --format-version 1 --no-deps`
//! - `dependencyGenerator` (`cargo.ts:189-198`): runs `cargo metadata --format-version 1`
//! - `featuresGenerator` (`cargo.ts:200-210`): runs `cargo read-manifest`
//! - `makeTasksGenerator` (`cargo.ts:212-238`): only used inside `generateSpec`
//! - `searchGenerator` (`cargo.ts:265-348`): queries `crates.io` via `curl` and `cargo metadata`
//! - `tripleGenerator` (`cargo.ts:350-360`): runs `rustc --print target-list`
//! - `generateSpec` (`cargo.ts:5831-7558`): runs `rustup toolchain list` and `cargo --list`

use std::path::Path;

use super::specs::{
    OptSpec, PathTemplate, SpecResult, SubcmdSpec, SuggestionSpec, push_opt_specs,
    push_subcmd_specs, push_suggestions, resolve_spec_tree,
};
use super::tokens::ParsedLine;
use super::CompletionKind;

/// Static `--config` keys ported from
/// `extensions/terminal-suggest/src/completions/upstream/cargo.ts:371-487`.
const CARGO_CONFIG_KEYS: &[SuggestionSpec] = &[
    SuggestionSpec { name: "build.jobs", description: "Sets the maximum number of compiler processes to run in parallel" },
    SuggestionSpec { name: "build.rustc", description: "Path to the rustc compiler" },
    SuggestionSpec { name: "build.rustc-wrapper", description: "Sets a wrapper to execute instead of rustc" },
    SuggestionSpec { name: "build.target", description: "The default target platform triples to compile to" },
    SuggestionSpec { name: "build.target-dir", description: "The path to where all compiler output is placed" },
    SuggestionSpec { name: "build.rustflags", description: "Extra command-line flags to pass to rustc" },
    SuggestionSpec { name: "build.rustdocflags", description: "Extra command-line flags to pass to rustdoc" },
    SuggestionSpec { name: "build.incremental", description: "Whether or not to perform incremental compilation" },
    SuggestionSpec { name: "build.dep-info-basedir", description: "Strips the given path prefix from dep info file paths" },
    SuggestionSpec { name: "doc.browser", description: "This option sets the browser to be used by cargo doc, overriding the BROWSER environment variable when opening documentation with the --open option" },
    SuggestionSpec { name: "cargo-new.vcs", description: "Specifies the source control system to use for initializing a new repository" },
    SuggestionSpec { name: "future-incompat-report.frequency", description: "Controls how often we display a notification to the terminal when a future incompat report is available" },
    SuggestionSpec { name: "http.debug", description: "If true, enables debugging of HTTP requests" },
    SuggestionSpec { name: "http.proxy", description: "Sets an HTTP and HTTPS proxy to use" },
    SuggestionSpec { name: "http.timeout", description: "Sets the timeout for each HTTP request, in seconds" },
    SuggestionSpec { name: "http.cainfo", description: "Sets the path to a CA certificate bundle" },
    SuggestionSpec { name: "http.check-revoke", description: "This determines whether or not TLS certificate revocation checks should be performed. This only works on Windows" },
    SuggestionSpec { name: "http.ssl-version", description: "This sets the minimum TLS version to use" },
    SuggestionSpec { name: "http.low-speed-limit", description: "This setting controls timeout behavior for slow connections" },
    SuggestionSpec { name: "http.multiplexing", description: "When `true`, Cargo will attempt to use the HTTP2 protocol with multiplexing" },
    SuggestionSpec { name: "http.user-agent", description: "Specifies a custom user-agent header to use" },
    SuggestionSpec { name: "install.root", description: "Sets the path to the root directory for installing executables for `cargo install`" },
    SuggestionSpec { name: "net.retry", description: "Number of times to retry possibly spurious network errors" },
    SuggestionSpec { name: "net.git-fetch-with-cli", description: "If this is `true`, then Cargo will use the git executable to fetch registry indexes and git dependencies. If `false`, then it uses a built-in git library" },
    SuggestionSpec { name: "net.offline", description: "If this is true, then Cargo will avoid accessing the network, and attempt to proceed with locally cached data" },
];

/// Evaluates the `cargo` command spec in argument position (`cargo.ts:505-5830`).
pub(super) fn complete_cargo(parsed: &ParsedLine<'_>, _cwd: Option<&Path>) -> SpecResult {
    let resolved = resolve_spec_tree(CARGO_SUBCOMMANDS, CARGO_TOP_OPTIONS, &parsed.args);
    let mut items = Vec::new();

    if let Some(opt) = resolved.pending_option
        && !parsed.current_token.starts_with('-')
    {
        push_suggestions(
            opt.values,
            CompletionKind::OptionValue,
            parsed.replacement_start,
            parsed.replacement_len,
            &mut items,
        );
        if opt.names.contains(&"--config") {
            push_suggestions(
                CARGO_CONFIG_KEYS,
                CompletionKind::OptionValue,
                parsed.replacement_start,
                parsed.replacement_len,
                &mut items,
            );
        }
        return SpecResult {
            items,
            show_files: opt.template == PathTemplate::Files,
            show_directories: matches!(opt.template, PathTemplate::Files | PathTemplate::Folders),
            is_cd_command: false,
        };
    }

    if parsed.current_token.starts_with('-') {
        push_opt_specs(
            resolved.options,
            &parsed.args,
            parsed.replacement_start,
            parsed.replacement_len,
            &mut items,
        );
        return SpecResult {
            items,
            show_files: false,
            show_directories: false,
            is_cd_command: false,
        };
    }

    push_subcmd_specs(
        resolved.subcommands,
        parsed.replacement_start,
        parsed.replacement_len,
        &mut items,
    );
    push_opt_specs(
        resolved.options,
        &parsed.args,
        parsed.replacement_start,
        parsed.replacement_len,
        &mut items,
    );

    SpecResult {
        items,
        show_files: resolved.template == PathTemplate::Files,
        show_directories: matches!(
            resolved.template,
            PathTemplate::Files | PathTemplate::Folders
        ),
        is_cd_command: false,
    }
}

// Deduplicated options ported from
// `extensions/terminal-suggest/src/completions/upstream/cargo.ts:512-5830`.
const CARGO_OPT_0: OptSpec = OptSpec { names: &["--explain"], description: "Run `rustc --explain CODE`", arg_name: Some("explain"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_1: OptSpec = OptSpec { names: &["--color"], description: "Coloring: auto, always, never", arg_name: Some("color"), repeatable: false, values: &[SuggestionSpec { name: "always", description: "" }, SuggestionSpec { name: "never", description: "" }, SuggestionSpec { name: "auto", description: "" }], template: PathTemplate::None };
const CARGO_OPT_2: OptSpec = OptSpec { names: &["--config"], description: "Override a configuration value", arg_name: Some("config"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_3: OptSpec = OptSpec { names: &["-Z"], description: "Unstable (nightly-only) flags to Cargo, see 'cargo -Z help' for details", arg_name: Some("unstable-features"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_4: OptSpec = OptSpec { names: &["-h", "--help"], description: "Print help information", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_5: OptSpec = OptSpec { names: &["-V", "--version"], description: "Print version info and exit", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_6: OptSpec = OptSpec { names: &["--list"], description: "List installed commands", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_7: OptSpec = OptSpec { names: &["-v", "--verbose"], description: "Use verbose output (-vv very verbose/build.rs output)", arg_name: None, repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_8: OptSpec = OptSpec { names: &["-q", "--quiet"], description: "Do not print cargo log messages", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_9: OptSpec = OptSpec { names: &["--frozen"], description: "Require Cargo.lock and cache are up to date", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_10: OptSpec = OptSpec { names: &["--locked"], description: "Require Cargo.lock is up to date", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_11: OptSpec = OptSpec { names: &["--offline"], description: "Run without accessing the network", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_12: OptSpec = OptSpec { names: &["--bin"], description: "Benchmark only the specified binary", arg_name: Some("bin"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_13: OptSpec = OptSpec { names: &["--example"], description: "Benchmark only the specified example", arg_name: Some("example"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_14: OptSpec = OptSpec { names: &["--test"], description: "Benchmark only the specified test target", arg_name: Some("test"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_15: OptSpec = OptSpec { names: &["--bench"], description: "Benchmark only the specified bench target", arg_name: Some("bench"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_16: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to run benchmarks for", arg_name: Some("package"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_17: OptSpec = OptSpec { names: &["--exclude"], description: "Exclude packages from the benchmark", arg_name: Some("exclude"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_18: OptSpec = OptSpec { names: &["-j", "--jobs"], description: "Number of parallel jobs, defaults to # of CPUs", arg_name: Some("jobs"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_19: OptSpec = OptSpec { names: &["--profile"], description: "Build artifacts with the specified profile", arg_name: Some("profile"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_20: OptSpec = OptSpec { names: &["--features"], description: "Space or comma separated list of features to activate", arg_name: Some("features"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_21: OptSpec = OptSpec { names: &["--target"], description: "Build for the target triple", arg_name: Some("target"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_22: OptSpec = OptSpec { names: &["--target-dir"], description: "Directory for all generated artifacts", arg_name: Some("target-dir"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_23: OptSpec = OptSpec { names: &["--manifest-path"], description: "Path to Cargo.toml", arg_name: Some("manifest-path"), repeatable: false, values: &[], template: PathTemplate::Files };
const CARGO_OPT_24: OptSpec = OptSpec { names: &["--message-format"], description: "Error format", arg_name: Some("message-format"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_25: OptSpec = OptSpec { names: &["--color"], description: "Coloring: auto, always, never", arg_name: Some("color"), repeatable: false, values: &[SuggestionSpec { name: "auto", description: "" }, SuggestionSpec { name: "always", description: "" }, SuggestionSpec { name: "never", description: "" }], template: PathTemplate::None };
const CARGO_OPT_26: OptSpec = OptSpec { names: &["--lib"], description: "Benchmark only this package's library", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_27: OptSpec = OptSpec { names: &["--bins"], description: "Benchmark all binaries", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_28: OptSpec = OptSpec { names: &["--examples"], description: "Benchmark all examples", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_29: OptSpec = OptSpec { names: &["--tests"], description: "Benchmark all tests", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_30: OptSpec = OptSpec { names: &["--benches"], description: "Benchmark all benches", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_31: OptSpec = OptSpec { names: &["--all-targets"], description: "Benchmark all targets", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_32: OptSpec = OptSpec { names: &["--no-run"], description: "Compile, but don't run benchmarks", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_33: OptSpec = OptSpec { names: &["--workspace"], description: "Benchmark all packages in the workspace", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_34: OptSpec = OptSpec { names: &["--all"], description: "Alias for --workspace (deprecated)", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_35: OptSpec = OptSpec { names: &["--all-features"], description: "Activate all available features", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_36: OptSpec = OptSpec { names: &["--no-default-features"], description: "Do not activate the `default` feature", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_37: OptSpec = OptSpec { names: &["--ignore-rust-version"], description: "Ignore `rust-version` specification in packages", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_38: OptSpec = OptSpec { names: &["--no-fail-fast"], description: "Run all benchmarks regardless of failure", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_39: OptSpec = OptSpec { names: &["--unit-graph"], description: "Output build graph in JSON (unstable)", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_40: OptSpec = OptSpec { names: &["--timings"], description: "Timing output formats (unstable)", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_41: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to build (see `cargo help pkgid`)", arg_name: Some("package"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_42: OptSpec = OptSpec { names: &["--exclude"], description: "Exclude packages from the build", arg_name: Some("exclude"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_43: OptSpec = OptSpec { names: &["--bin"], description: "Build only the specified binary", arg_name: Some("bin"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_44: OptSpec = OptSpec { names: &["--example"], description: "Build only the specified example", arg_name: Some("example"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_45: OptSpec = OptSpec { names: &["--test"], description: "Build only the specified test target", arg_name: Some("test"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_46: OptSpec = OptSpec { names: &["--bench"], description: "Build only the specified bench target", arg_name: Some("bench"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_47: OptSpec = OptSpec { names: &["--out-dir"], description: "Copy final artifacts to this directory (unstable)", arg_name: Some("out-dir"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_48: OptSpec = OptSpec { names: &["--workspace"], description: "Build all packages in the workspace", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_49: OptSpec = OptSpec { names: &["--lib"], description: "Build only this package's library", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_50: OptSpec = OptSpec { names: &["--bins"], description: "Build all binaries", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_51: OptSpec = OptSpec { names: &["--examples"], description: "Build all examples", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_52: OptSpec = OptSpec { names: &["--tests"], description: "Build all tests", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_53: OptSpec = OptSpec { names: &["--benches"], description: "Build all benches", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_54: OptSpec = OptSpec { names: &["--all-targets"], description: "Build all targets", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_55: OptSpec = OptSpec { names: &["-r", "--release"], description: "Build artifacts in release mode, with optimizations", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_56: OptSpec = OptSpec { names: &["--build-plan"], description: "Output the build plan in JSON (unstable)", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_57: OptSpec = OptSpec { names: &["--future-incompat-report"], description: "Outputs a future incompatibility report at the end of the build", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_58: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package(s) to check", arg_name: Some("package"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_59: OptSpec = OptSpec { names: &["--exclude"], description: "Exclude packages from the check", arg_name: Some("exclude"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_60: OptSpec = OptSpec { names: &["--bin"], description: "Check only the specified binary", arg_name: Some("bin"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_61: OptSpec = OptSpec { names: &["--example"], description: "Check only the specified example", arg_name: Some("example"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_62: OptSpec = OptSpec { names: &["--test"], description: "Check only the specified test target", arg_name: Some("test"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_63: OptSpec = OptSpec { names: &["--bench"], description: "Check only the specified bench target", arg_name: Some("bench"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_64: OptSpec = OptSpec { names: &["--profile"], description: "Check artifacts with the specified profile", arg_name: Some("profile"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_65: OptSpec = OptSpec { names: &["--target"], description: "Check for the target triple", arg_name: Some("target"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_66: OptSpec = OptSpec { names: &["--workspace"], description: "Check all packages in the workspace", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_67: OptSpec = OptSpec { names: &["--lib"], description: "Check only this package's library", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_68: OptSpec = OptSpec { names: &["--bins"], description: "Check all binaries", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_69: OptSpec = OptSpec { names: &["--examples"], description: "Check all examples", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_70: OptSpec = OptSpec { names: &["--tests"], description: "Check all tests", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_71: OptSpec = OptSpec { names: &["--benches"], description: "Check all benches", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_72: OptSpec = OptSpec { names: &["--all-targets"], description: "Check all targets", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_73: OptSpec = OptSpec { names: &["-r", "--release"], description: "Check artifacts in release mode, with optimizations", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_74: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to clean artifacts for", arg_name: Some("package"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_75: OptSpec = OptSpec { names: &["--target"], description: "Target triple to clean output for", arg_name: Some("target"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_76: OptSpec = OptSpec { names: &["--profile"], description: "Clean artifacts of the specified profile", arg_name: Some("profile"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_77: OptSpec = OptSpec { names: &["-r", "--release"], description: "Whether or not to clean release artifacts", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_78: OptSpec = OptSpec { names: &["--doc"], description: "Whether or not to clean just the documentation directory", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_79: OptSpec = OptSpec { names: &["--format"], description: "Display format", arg_name: Some("format"), repeatable: false, values: &[SuggestionSpec { name: "toml", description: "" }, SuggestionSpec { name: "json", description: "" }, SuggestionSpec { name: "json-value", description: "" }], template: PathTemplate::None };
const CARGO_OPT_80: OptSpec = OptSpec { names: &["--merged"], description: "Whether or not to merge config values", arg_name: Some("merged"), repeatable: false, values: &[SuggestionSpec { name: "yes", description: "" }, SuggestionSpec { name: "no", description: "" }], template: PathTemplate::None };
const CARGO_OPT_81: OptSpec = OptSpec { names: &["--version"], description: "Print version information", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_82: OptSpec = OptSpec { names: &["--show-origin"], description: "Display where the config value is defined", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_83: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to document", arg_name: Some("package"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_84: OptSpec = OptSpec { names: &["--bin"], description: "Document only the specified binary", arg_name: Some("bin"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_85: OptSpec = OptSpec { names: &["--example"], description: "Document only the specified example", arg_name: Some("example"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_86: OptSpec = OptSpec { names: &["--color"], description: "Coloring: auto, always, never", arg_name: Some("color"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_87: OptSpec = OptSpec { names: &["--open"], description: "Opens the docs in a browser after the operation", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_88: OptSpec = OptSpec { names: &["--workspace"], description: "Document all packages in the workspace", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_89: OptSpec = OptSpec { names: &["--no-deps"], description: "Don't build documentation for dependencies", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_90: OptSpec = OptSpec { names: &["--document-private-items"], description: "Document private items", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_91: OptSpec = OptSpec { names: &["--lib"], description: "Document only this package's library", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_92: OptSpec = OptSpec { names: &["--bins"], description: "Document all binaries", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_93: OptSpec = OptSpec { names: &["--examples"], description: "Document all examples", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_94: OptSpec = OptSpec { names: &["--target"], description: "Fetch dependencies for the target triple", arg_name: Some("target"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_95: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package(s) to fix", arg_name: Some("package"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_96: OptSpec = OptSpec { names: &["--exclude"], description: "Exclude packages from the fixes", arg_name: Some("exclude"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_97: OptSpec = OptSpec { names: &["--bin"], description: "Fix only the specified binary", arg_name: Some("bin"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_98: OptSpec = OptSpec { names: &["--example"], description: "Fix only the specified example", arg_name: Some("example"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_99: OptSpec = OptSpec { names: &["--test"], description: "Fix only the specified test target", arg_name: Some("test"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_100: OptSpec = OptSpec { names: &["--bench"], description: "Fix only the specified bench target", arg_name: Some("bench"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_101: OptSpec = OptSpec { names: &["--target"], description: "Fix for the target triple", arg_name: Some("target"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_102: OptSpec = OptSpec { names: &["--workspace"], description: "Fix all packages in the workspace", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_103: OptSpec = OptSpec { names: &["--lib"], description: "Fix only this package's library", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_104: OptSpec = OptSpec { names: &["--bins"], description: "Fix all binaries", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_105: OptSpec = OptSpec { names: &["--examples"], description: "Fix all examples", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_106: OptSpec = OptSpec { names: &["--tests"], description: "Fix all tests", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_107: OptSpec = OptSpec { names: &["--benches"], description: "Fix all benches", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_108: OptSpec = OptSpec { names: &["--all-targets"], description: "Fix all targets (default)", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_109: OptSpec = OptSpec { names: &["-r", "--release"], description: "Fix artifacts in release mode, with optimizations", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_110: OptSpec = OptSpec { names: &["--broken-code"], description: "Fix code even if it already has compiler errors", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_111: OptSpec = OptSpec { names: &["--edition"], description: "Fix in preparation for the next edition", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_112: OptSpec = OptSpec { names: &["--edition-idioms"], description: "Fix warnings to migrate to the idioms of an edition", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_113: OptSpec = OptSpec { names: &["--allow-no-vcs"], description: "Fix code even if a VCS was not detected", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_114: OptSpec = OptSpec { names: &["--allow-dirty"], description: "Fix code even if the working directory is dirty", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_115: OptSpec = OptSpec { names: &["--allow-staged"], description: "Fix code even if the working directory has staged changes", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_116: OptSpec = OptSpec { names: &["--registry"], description: "Registry to use", arg_name: Some("registry"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_117: OptSpec = OptSpec { names: &["--vcs"], description: "Initialize a new repository for the given version control system (git, hg, pijul, or fossil) or do not initialize any version control at all (none), overriding a global configuration", arg_name: Some("vcs"), repeatable: false, values: &[SuggestionSpec { name: "git", description: "Initialize with Git" }, SuggestionSpec { name: "hg", description: "Initialize with Mercurial" }, SuggestionSpec { name: "pijul", description: "Initialize with Pijul" }, SuggestionSpec { name: "fossil", description: "Initialize with Fossil" }, SuggestionSpec { name: "none", description: "Initialize with no VCS" }], template: PathTemplate::None };
const CARGO_OPT_118: OptSpec = OptSpec { names: &["--edition"], description: "Edition to set for the crate generated", arg_name: Some("edition"), repeatable: false, values: &[SuggestionSpec { name: "2015", description: "2015 edition" }, SuggestionSpec { name: "2018", description: "2018 edition" }, SuggestionSpec { name: "2021", description: "2021 edition" }], template: PathTemplate::None };
const CARGO_OPT_119: OptSpec = OptSpec { names: &["--name"], description: "Set the resulting package name, defaults to the directory name", arg_name: Some("name"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_120: OptSpec = OptSpec { names: &["--bin"], description: "Use a binary (application) template [default]", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_121: OptSpec = OptSpec { names: &["--lib"], description: "Use a library template", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_122: OptSpec = OptSpec { names: &["--version"], description: "Specify a version to install", arg_name: Some("version"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_123: OptSpec = OptSpec { names: &["--git"], description: "Git URL to install the specified crate from", arg_name: Some("git"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_124: OptSpec = OptSpec { names: &["--branch"], description: "Branch to use when installing from git", arg_name: Some("branch"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_125: OptSpec = OptSpec { names: &["--tag"], description: "Tag to use when installing from git", arg_name: Some("tag"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_126: OptSpec = OptSpec { names: &["--rev"], description: "Specific commit to use when installing from git", arg_name: Some("rev"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_127: OptSpec = OptSpec { names: &["--path"], description: "Filesystem path to local crate to install", arg_name: Some("path"), repeatable: false, values: &[], template: PathTemplate::Folders };
const CARGO_OPT_128: OptSpec = OptSpec { names: &["--profile"], description: "Install artifacts with the specified profile", arg_name: Some("profile"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_129: OptSpec = OptSpec { names: &["--bin"], description: "Install only the specified binary", arg_name: Some("bin"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_130: OptSpec = OptSpec { names: &["--example"], description: "Install only the specified example", arg_name: Some("example"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_131: OptSpec = OptSpec { names: &["--root"], description: "Directory to install packages into", arg_name: Some("root"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_132: OptSpec = OptSpec { names: &["--index"], description: "Registry index to install from", arg_name: Some("index"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_133: OptSpec = OptSpec { names: &["--list"], description: "List all installed packages and their versions", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_134: OptSpec = OptSpec { names: &["-f", "--force"], description: "Force overwriting existing crates or binaries", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_135: OptSpec = OptSpec { names: &["--no-track"], description: "Do not save tracking information", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_136: OptSpec = OptSpec { names: &["--debug"], description: "Build in debug mode instead of release mode", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_137: OptSpec = OptSpec { names: &["--bins"], description: "Install all binaries", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_138: OptSpec = OptSpec { names: &["--examples"], description: "Install all examples", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_139: OptSpec = OptSpec { names: &["--message-format"], description: "Output representation [possible values: json, plain]", arg_name: Some("message-format"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_140: OptSpec = OptSpec { names: &["--workspace"], description: "Locate Cargo.toml of the workspace root", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_141: OptSpec = OptSpec { names: &["--filter-platform"], description: "Only include resolve dependencies matching the given target-triple", arg_name: Some("filter-platform"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_142: OptSpec = OptSpec { names: &["--format-version"], description: "Format version", arg_name: Some("format-version"), repeatable: false, values: &[SuggestionSpec { name: "1", description: "" }], template: PathTemplate::None };
const CARGO_OPT_143: OptSpec = OptSpec { names: &["--no-deps"], description: "Output information only about the workspace members and don't fetch dependencies", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_144: OptSpec = OptSpec { names: &["-a", "--add"], description: "Name of a user or team to invite as an owner", arg_name: Some("add"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_145: OptSpec = OptSpec { names: &["-r", "--remove"], description: "Name of a user or team to remove as an owner", arg_name: Some("remove"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_146: OptSpec = OptSpec { names: &["--index"], description: "Registry index to modify owners for", arg_name: Some("index"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_147: OptSpec = OptSpec { names: &["--token"], description: "API token to use when authenticating", arg_name: Some("token"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_148: OptSpec = OptSpec { names: &["-l", "--list"], description: "List owners of a crate", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_149: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package(s) to assemble", arg_name: Some("package"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_150: OptSpec = OptSpec { names: &["--exclude"], description: "Don't assemble specified packages", arg_name: Some("exclude"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_151: OptSpec = OptSpec { names: &["-l", "--list"], description: "Print files included in a package without making one", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_152: OptSpec = OptSpec { names: &["--no-verify"], description: "Don't verify the contents by building them", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_153: OptSpec = OptSpec { names: &["--no-metadata"], description: "Ignore warnings about a lack of human-usable metadata", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_154: OptSpec = OptSpec { names: &["--allow-dirty"], description: "Allow dirty working directories to be packaged", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_155: OptSpec = OptSpec { names: &["--workspace"], description: "Assemble all packages in the workspace", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_156: OptSpec = OptSpec { names: &["-p", "--package"], description: "Argument to get the package ID specifier for", arg_name: Some("package"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_157: OptSpec = OptSpec { names: &["--index"], description: "Registry index URL to upload the package to", arg_name: Some("index"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_158: OptSpec = OptSpec { names: &["--token"], description: "Token to use when uploading", arg_name: Some("token"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_159: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to publish", arg_name: Some("package"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_160: OptSpec = OptSpec { names: &["--registry"], description: "Registry to publish to", arg_name: Some("registry"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_161: OptSpec = OptSpec { names: &["--dry-run"], description: "Perform all checks without uploading", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_162: OptSpec = OptSpec { names: &["--id"], description: "Identifier of the report generated by a Cargo command invocation", arg_name: Some("id"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_163: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to display a report for", arg_name: Some("package"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_164: OptSpec = OptSpec { names: &["--bin"], description: "Name of the bin target to run", arg_name: Some("bin"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_165: OptSpec = OptSpec { names: &["--example"], description: "Name of the example target to run", arg_name: Some("example"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_166: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package with the target to run", arg_name: Some("package"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_167: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to build", arg_name: Some("package"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_168: OptSpec = OptSpec { names: &["--target"], description: "Target triple which compiles will be for", arg_name: Some("target"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_169: OptSpec = OptSpec { names: &["--print"], description: "Output compiler information without compiling", arg_name: Some("print"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_170: OptSpec = OptSpec { names: &["--crate-type"], description: "Comma separated list of types of crates for the compiler to emit", arg_name: Some("crate-type"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_171: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to document", arg_name: Some("package"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_172: OptSpec = OptSpec { names: &["--limit"], description: "Limit the number of results (default: 10, max: 100)", arg_name: Some("limit"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_173: OptSpec = OptSpec { names: &["--bin"], description: "Test only the specified binary", arg_name: Some("bin"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_174: OptSpec = OptSpec { names: &["--example"], description: "Test only the specified example", arg_name: Some("example"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_175: OptSpec = OptSpec { names: &["--test"], description: "Test only the specified test target", arg_name: Some("test"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_176: OptSpec = OptSpec { names: &["--bench"], description: "Test only the specified bench target", arg_name: Some("bench"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_177: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to run tests for", arg_name: Some("package"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_178: OptSpec = OptSpec { names: &["--exclude"], description: "Exclude packages from the test", arg_name: Some("exclude"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_179: OptSpec = OptSpec { names: &["-q", "--quiet"], description: "Display one character per test instead of one line", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_180: OptSpec = OptSpec { names: &["--lib"], description: "Test only this package's library unit tests", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_181: OptSpec = OptSpec { names: &["--bins"], description: "Test all binaries", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_182: OptSpec = OptSpec { names: &["--examples"], description: "Test all examples", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_183: OptSpec = OptSpec { names: &["--tests"], description: "Test all tests", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_184: OptSpec = OptSpec { names: &["--benches"], description: "Test all benches", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_185: OptSpec = OptSpec { names: &["--all-targets"], description: "Test all targets", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_186: OptSpec = OptSpec { names: &["--doc"], description: "Test only this library's documentation", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_187: OptSpec = OptSpec { names: &["--no-run"], description: "Compile, but don't run tests", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_188: OptSpec = OptSpec { names: &["--no-fail-fast"], description: "Run all tests regardless of failure", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_189: OptSpec = OptSpec { names: &["--workspace"], description: "Test all packages in the workspace", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_190: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to be used as the root of the tree", arg_name: Some("package"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_191: OptSpec = OptSpec { names: &["--exclude"], description: "Exclude specific workspace members", arg_name: Some("exclude"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_192: OptSpec = OptSpec { names: &["--target"], description: "Filter dependencies matching the given target-triple (default host platform). Pass `all` to include all targets", arg_name: Some("target"), repeatable: true, values: &[SuggestionSpec { name: "all", description: "" }], template: PathTemplate::None };
const CARGO_OPT_193: OptSpec = OptSpec { names: &["-e", "--edges"], description: "The kinds of dependencies to display (features, normal, build, dev, all, no-normal, no-build, no-dev, no-proc-macro)", arg_name: Some("edges"), repeatable: true, values: &[SuggestionSpec { name: "features", description: "" }, SuggestionSpec { name: "normal", description: "" }, SuggestionSpec { name: "build", description: "" }, SuggestionSpec { name: "dev", description: "" }, SuggestionSpec { name: "all", description: "" }, SuggestionSpec { name: "no-normal", description: "" }, SuggestionSpec { name: "no-build", description: "" }, SuggestionSpec { name: "no-dev", description: "" }, SuggestionSpec { name: "no-proc-macro", description: "" }], template: PathTemplate::None };
const CARGO_OPT_194: OptSpec = OptSpec { names: &["-i", "--invert"], description: "Invert the tree direction and focus on the given package", arg_name: Some("invert"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_195: OptSpec = OptSpec { names: &["--prune"], description: "Prune the given package from the display of the dependency tree", arg_name: Some("prune"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_196: OptSpec = OptSpec { names: &["--depth"], description: "Maximum display depth of the dependency tree", arg_name: Some("depth"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_197: OptSpec = OptSpec { names: &["--prefix"], description: "Change the prefix (indentation) of how each entry is displayed", arg_name: Some("prefix"), repeatable: false, values: &[SuggestionSpec { name: "depth", description: "" }, SuggestionSpec { name: "indent", description: "" }, SuggestionSpec { name: "none", description: "" }], template: PathTemplate::None };
const CARGO_OPT_198: OptSpec = OptSpec { names: &["--charset"], description: "Character set to use in output: utf8, ascii", arg_name: Some("charset"), repeatable: false, values: &[SuggestionSpec { name: "utf8", description: "" }, SuggestionSpec { name: "ascii", description: "" }], template: PathTemplate::None };
const CARGO_OPT_199: OptSpec = OptSpec { names: &["-f", "--format"], description: "Format string used for printing dependencies", arg_name: Some("format"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_200: OptSpec = OptSpec { names: &["--workspace"], description: "Display the tree for all packages in the workspace", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_201: OptSpec = OptSpec { names: &["-a", "--all"], description: "", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_202: OptSpec = OptSpec { names: &["--all-targets"], description: "", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_203: OptSpec = OptSpec { names: &["--no-dev-dependencies"], description: "", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_204: OptSpec = OptSpec { names: &["--no-indent"], description: "", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_205: OptSpec = OptSpec { names: &["--prefix-depth"], description: "", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_206: OptSpec = OptSpec { names: &["--no-dedupe"], description: "Do not de-duplicate (repeats all shared dependencies)", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_207: OptSpec = OptSpec { names: &["-d", "--duplicates"], description: "Show only dependencies which come in multiple versions (implies -i)", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_208: OptSpec = OptSpec { names: &["-V", "--version"], description: "", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_209: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to uninstall", arg_name: Some("package"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_210: OptSpec = OptSpec { names: &["--bin"], description: "Only uninstall the binary NAME", arg_name: Some("bin"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_211: OptSpec = OptSpec { names: &["--root"], description: "Directory to uninstall packages from", arg_name: Some("root"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_212: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to update", arg_name: Some("package"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_213: OptSpec = OptSpec { names: &["--precise"], description: "Update a single dependency to exactly PRECISE when used with -p", arg_name: Some("precise"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_214: OptSpec = OptSpec { names: &["-w", "--workspace"], description: "Only update the workspace packages", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_215: OptSpec = OptSpec { names: &["--aggressive"], description: "Force updating all dependencies of SPEC as well when used with -p", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_216: OptSpec = OptSpec { names: &["--dry-run"], description: "Don't actually write the lockfile", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_217: OptSpec = OptSpec { names: &["-s", "--sync"], description: "Additional `Cargo.toml` to sync and vendor", arg_name: Some("tomls"), repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_218: OptSpec = OptSpec { names: &["--no-delete"], description: "Don't delete older crates in the vendor directory", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_219: OptSpec = OptSpec { names: &["--respect-source-config"], description: "Respect `[source]` config in `.cargo/config`", arg_name: None, repeatable: true, values: &[], template: PathTemplate::None };
const CARGO_OPT_220: OptSpec = OptSpec { names: &["--versioned-dirs"], description: "Always include version in subdir name", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_221: OptSpec = OptSpec { names: &["--no-merge-sources"], description: "", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_222: OptSpec = OptSpec { names: &["--relative-path"], description: "", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_223: OptSpec = OptSpec { names: &["--only-git-deps"], description: "", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_224: OptSpec = OptSpec { names: &["--disallow-duplicates"], description: "", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_225: OptSpec = OptSpec { names: &["--vers"], description: "The version to yank or un-yank", arg_name: Some("vers"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_226: OptSpec = OptSpec { names: &["--index"], description: "Registry index to yank from", arg_name: Some("index"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_227: OptSpec = OptSpec { names: &["--undo"], description: "Undo a yank, putting a version back into the index", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_228: OptSpec = OptSpec { names: &["--no-default-features"], description: "Disable the default features", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_229: OptSpec = OptSpec { names: &["--default-features"], description: "Re-enable the default features", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_230: OptSpec = OptSpec { names: &["-F", "--features"], description: "Space or comma separated list of features to activate", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_231: OptSpec = OptSpec { names: &["--optional"], description: "Mark the dependency as optional", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_232: OptSpec = OptSpec { names: &["-v", "--verbose"], description: "Use verbose output", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_233: OptSpec = OptSpec { names: &["--no-optional"], description: "Mark the dependency as required", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_234: OptSpec = OptSpec { names: &["--color"], description: "", arg_name: Some("WHEN"), repeatable: false, values: &[SuggestionSpec { name: "auto", description: "" }, SuggestionSpec { name: "always", description: "" }, SuggestionSpec { name: "never", description: "" }], template: PathTemplate::None };
const CARGO_OPT_235: OptSpec = OptSpec { names: &["--rename"], description: "Rename the dependency", arg_name: Some("NAME"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_236: OptSpec = OptSpec { names: &["--manifest-path"], description: "Path to Cargo.toml", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_237: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to modify", arg_name: Some("SPEC"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_238: OptSpec = OptSpec { names: &["--dry-run"], description: "Don't actually write the manifest", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_239: OptSpec = OptSpec { names: &["--path"], description: "Filesystem path to local crate to add", arg_name: Some("PATH"), repeatable: false, values: &[], template: PathTemplate::Folders };
const CARGO_OPT_240: OptSpec = OptSpec { names: &["--git"], description: "Git repository location", arg_name: Some("URI"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_241: OptSpec = OptSpec { names: &["--branch"], description: "Git branch to download the crate from", arg_name: Some("BRANCH"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_242: OptSpec = OptSpec { names: &["--tag"], description: "Git tag to download the crate from", arg_name: Some("TAG"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_243: OptSpec = OptSpec { names: &["--rev"], description: "Git reference to download the crate from", arg_name: Some("REV"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_244: OptSpec = OptSpec { names: &["--registry"], description: "Package registry for this dependency", arg_name: Some("NAME"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_245: OptSpec = OptSpec { names: &["--dev"], description: "Add as development dependency", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_246: OptSpec = OptSpec { names: &["--build"], description: "Add as build dependency", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_247: OptSpec = OptSpec { names: &["--target"], description: "Add as dependency to the given target platform", arg_name: Some("TARGET"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_248: OptSpec = OptSpec { names: &["--dev"], description: "Remove as development dependency", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_249: OptSpec = OptSpec { names: &["--build"], description: "Remove as build dependency", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_250: OptSpec = OptSpec { names: &["--target"], description: "Remove as dependency to the given target platform", arg_name: Some("TARGET"), repeatable: false, values: &[], template: PathTemplate::None };
const CARGO_OPT_251: OptSpec = OptSpec { names: &["-p", "--package"], description: "Package to remove from", arg_name: Some("SPEC"), repeatable: false, values: &[], template: PathTemplate::None };

/// Top-level `cargo` options ported from `cargo.ts:5763-5830`.
const CARGO_TOP_OPTIONS: &[&OptSpec] = &[&CARGO_OPT_0, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_4, &CARGO_OPT_5, &CARGO_OPT_6, &CARGO_OPT_7, &CARGO_OPT_8, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11];

/// Top-level `cargo` subcommands ported from `cargo.ts:511-5762`.
const CARGO_SUBCOMMANDS: &[SubcmdSpec] = &[
    SubcmdSpec {
        names: &["bench"],
        description: "Execute all benchmarks of a local package",
        subcommands: &[],
        options: &[&CARGO_OPT_12, &CARGO_OPT_13, &CARGO_OPT_14, &CARGO_OPT_15, &CARGO_OPT_16, &CARGO_OPT_17, &CARGO_OPT_18, &CARGO_OPT_19, &CARGO_OPT_20, &CARGO_OPT_21, &CARGO_OPT_22, &CARGO_OPT_23, &CARGO_OPT_24, &CARGO_OPT_25, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_26, &CARGO_OPT_27, &CARGO_OPT_28, &CARGO_OPT_29, &CARGO_OPT_30, &CARGO_OPT_31, &CARGO_OPT_32, &CARGO_OPT_33, &CARGO_OPT_34, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_37, &CARGO_OPT_38, &CARGO_OPT_39, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11, &CARGO_OPT_40],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["build", "b"],
        description: "Compile a local package and all of its dependencies",
        subcommands: &[],
        options: &[&CARGO_OPT_41, &CARGO_OPT_42, &CARGO_OPT_18, &CARGO_OPT_43, &CARGO_OPT_44, &CARGO_OPT_45, &CARGO_OPT_46, &CARGO_OPT_19, &CARGO_OPT_20, &CARGO_OPT_21, &CARGO_OPT_22, &CARGO_OPT_47, &CARGO_OPT_23, &CARGO_OPT_24, &CARGO_OPT_25, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_48, &CARGO_OPT_34, &CARGO_OPT_49, &CARGO_OPT_50, &CARGO_OPT_51, &CARGO_OPT_52, &CARGO_OPT_53, &CARGO_OPT_54, &CARGO_OPT_55, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_37, &CARGO_OPT_56, &CARGO_OPT_39, &CARGO_OPT_57, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11, &CARGO_OPT_40],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["check", "c"],
        description: "Check a local package and all of its dependencies for errors",
        subcommands: &[],
        options: &[&CARGO_OPT_58, &CARGO_OPT_59, &CARGO_OPT_18, &CARGO_OPT_60, &CARGO_OPT_61, &CARGO_OPT_62, &CARGO_OPT_63, &CARGO_OPT_64, &CARGO_OPT_20, &CARGO_OPT_65, &CARGO_OPT_22, &CARGO_OPT_23, &CARGO_OPT_24, &CARGO_OPT_25, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_66, &CARGO_OPT_34, &CARGO_OPT_67, &CARGO_OPT_68, &CARGO_OPT_69, &CARGO_OPT_70, &CARGO_OPT_71, &CARGO_OPT_72, &CARGO_OPT_73, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_37, &CARGO_OPT_39, &CARGO_OPT_57, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11, &CARGO_OPT_40],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["clean"],
        description: "Remove artifacts that cargo has generated in the past",
        subcommands: &[],
        options: &[&CARGO_OPT_74, &CARGO_OPT_23, &CARGO_OPT_75, &CARGO_OPT_22, &CARGO_OPT_76, &CARGO_OPT_25, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_77, &CARGO_OPT_78, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["config"],
        description: "Inspect configuration values",
        subcommands: &[
            SubcmdSpec {
                names: &["get"],
                description: "",
                subcommands: &[],
                options: &[&CARGO_OPT_79, &CARGO_OPT_80, &CARGO_OPT_25, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_81, &CARGO_OPT_82, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["help"],
                description: "Print this message or the help of the given subcommand(s)",
                subcommands: &[],
                options: &[&CARGO_OPT_25, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_81, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
                template: PathTemplate::None,
            }
        ],
        options: &[&CARGO_OPT_25, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["doc", "d"],
        description: "Build a package's documentation",
        subcommands: &[],
        options: &[&CARGO_OPT_83, &CARGO_OPT_42, &CARGO_OPT_18, &CARGO_OPT_84, &CARGO_OPT_85, &CARGO_OPT_19, &CARGO_OPT_20, &CARGO_OPT_21, &CARGO_OPT_22, &CARGO_OPT_23, &CARGO_OPT_24, &CARGO_OPT_86, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_87, &CARGO_OPT_88, &CARGO_OPT_34, &CARGO_OPT_89, &CARGO_OPT_90, &CARGO_OPT_91, &CARGO_OPT_92, &CARGO_OPT_93, &CARGO_OPT_55, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_37, &CARGO_OPT_39, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11, &CARGO_OPT_40],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["fetch"],
        description: "Fetch dependencies of a package from the network",
        subcommands: &[],
        options: &[&CARGO_OPT_23, &CARGO_OPT_94, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["fix"],
        description: "Automatically fix lint warnings reported by rustc",
        subcommands: &[],
        options: &[&CARGO_OPT_95, &CARGO_OPT_96, &CARGO_OPT_18, &CARGO_OPT_97, &CARGO_OPT_98, &CARGO_OPT_99, &CARGO_OPT_100, &CARGO_OPT_19, &CARGO_OPT_20, &CARGO_OPT_101, &CARGO_OPT_22, &CARGO_OPT_23, &CARGO_OPT_24, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_102, &CARGO_OPT_34, &CARGO_OPT_103, &CARGO_OPT_104, &CARGO_OPT_105, &CARGO_OPT_106, &CARGO_OPT_107, &CARGO_OPT_108, &CARGO_OPT_109, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_110, &CARGO_OPT_111, &CARGO_OPT_112, &CARGO_OPT_113, &CARGO_OPT_114, &CARGO_OPT_115, &CARGO_OPT_37, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11, &CARGO_OPT_40],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["generate-lockfile"],
        description: "Generate the lockfile for a package",
        subcommands: &[],
        options: &[&CARGO_OPT_23, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["git-checkout"],
        description: "This subcommand has been removed",
        subcommands: &[],
        options: &[&CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["init"],
        description: "Create a new cargo package in an existing directory",
        subcommands: &[],
        options: &[&CARGO_OPT_116, &CARGO_OPT_117, &CARGO_OPT_118, &CARGO_OPT_119, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_120, &CARGO_OPT_121, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["install"],
        description: "Install a Rust binary. Default location is $HOME/.cargo/bin",
        subcommands: &[],
        options: &[&CARGO_OPT_122, &CARGO_OPT_123, &CARGO_OPT_124, &CARGO_OPT_125, &CARGO_OPT_126, &CARGO_OPT_127, &CARGO_OPT_18, &CARGO_OPT_20, &CARGO_OPT_128, &CARGO_OPT_129, &CARGO_OPT_130, &CARGO_OPT_21, &CARGO_OPT_22, &CARGO_OPT_131, &CARGO_OPT_132, &CARGO_OPT_116, &CARGO_OPT_24, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_133, &CARGO_OPT_134, &CARGO_OPT_135, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_136, &CARGO_OPT_137, &CARGO_OPT_138, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11, &CARGO_OPT_40],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["locate-project"],
        description: "Print a JSON representation of a Cargo.toml file's location",
        subcommands: &[],
        options: &[&CARGO_OPT_23, &CARGO_OPT_139, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_140, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["login"],
        description: "Save an api token from the registry locally. If token is not specified, it will be read from stdin",
        subcommands: &[],
        options: &[&CARGO_OPT_116, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["logout"],
        description: "Remove an API token from the registry locally",
        subcommands: &[],
        options: &[&CARGO_OPT_116, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["metadata"],
        description: "Output the resolved dependencies of a package, the concrete used versions including overrides, in machine-readable format",
        subcommands: &[],
        options: &[&CARGO_OPT_20, &CARGO_OPT_141, &CARGO_OPT_23, &CARGO_OPT_142, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_143, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["new"],
        description: "Create a new cargo package at <path>",
        subcommands: &[],
        options: &[&CARGO_OPT_116, &CARGO_OPT_117, &CARGO_OPT_118, &CARGO_OPT_119, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_120, &CARGO_OPT_121, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::Folders,
    },
    SubcmdSpec {
        names: &["owner"],
        description: "Manage the owners of a crate on the registry",
        subcommands: &[],
        options: &[&CARGO_OPT_144, &CARGO_OPT_145, &CARGO_OPT_146, &CARGO_OPT_147, &CARGO_OPT_116, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_148, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["package"],
        description: "Assemble the local package into a distributable tarball",
        subcommands: &[],
        options: &[&CARGO_OPT_21, &CARGO_OPT_22, &CARGO_OPT_20, &CARGO_OPT_149, &CARGO_OPT_150, &CARGO_OPT_23, &CARGO_OPT_18, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_151, &CARGO_OPT_152, &CARGO_OPT_153, &CARGO_OPT_154, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_155, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["pkgid"],
        description: "Print a fully qualified package specification",
        subcommands: &[],
        options: &[&CARGO_OPT_156, &CARGO_OPT_23, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["publish"],
        description: "Upload a package to the registry",
        subcommands: &[],
        options: &[&CARGO_OPT_157, &CARGO_OPT_158, &CARGO_OPT_21, &CARGO_OPT_22, &CARGO_OPT_159, &CARGO_OPT_23, &CARGO_OPT_20, &CARGO_OPT_18, &CARGO_OPT_160, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_152, &CARGO_OPT_154, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_161, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["read-manifest"],
        description: "Print a JSON representation of a Cargo.toml manifest. Deprecated, use `cargo metadata --no-deps` instead",
        subcommands: &[],
        options: &[&CARGO_OPT_23, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["report"],
        description: "Generate and display various kinds of reports",
        subcommands: &[
            SubcmdSpec {
                names: &["future-incompatibilities"],
                description: "Reports any crates which will eventually stop compiling",
                subcommands: &[],
                options: &[&CARGO_OPT_162, &CARGO_OPT_163, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_81, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["help"],
                description: "Print this message or the help of the given subcommand(s)",
                subcommands: &[],
                options: &[&CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_81, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
                template: PathTemplate::None,
            }
        ],
        options: &[&CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["run", "r"],
        description: "Run a binary or example of the local package",
        subcommands: &[],
        options: &[&CARGO_OPT_164, &CARGO_OPT_165, &CARGO_OPT_166, &CARGO_OPT_18, &CARGO_OPT_19, &CARGO_OPT_20, &CARGO_OPT_21, &CARGO_OPT_22, &CARGO_OPT_23, &CARGO_OPT_24, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_55, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_39, &CARGO_OPT_37, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11, &CARGO_OPT_40],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["rustc"],
        description: "Compile a package, and pass extra options to the compiler",
        subcommands: &[],
        options: &[&CARGO_OPT_167, &CARGO_OPT_18, &CARGO_OPT_43, &CARGO_OPT_44, &CARGO_OPT_45, &CARGO_OPT_46, &CARGO_OPT_19, &CARGO_OPT_20, &CARGO_OPT_168, &CARGO_OPT_169, &CARGO_OPT_170, &CARGO_OPT_22, &CARGO_OPT_23, &CARGO_OPT_24, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_49, &CARGO_OPT_50, &CARGO_OPT_51, &CARGO_OPT_52, &CARGO_OPT_53, &CARGO_OPT_54, &CARGO_OPT_55, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_39, &CARGO_OPT_37, &CARGO_OPT_57, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11, &CARGO_OPT_40],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["rustdoc"],
        description: "Build a package's documentation, using specified custom flags",
        subcommands: &[],
        options: &[&CARGO_OPT_171, &CARGO_OPT_18, &CARGO_OPT_43, &CARGO_OPT_44, &CARGO_OPT_45, &CARGO_OPT_46, &CARGO_OPT_19, &CARGO_OPT_20, &CARGO_OPT_21, &CARGO_OPT_22, &CARGO_OPT_23, &CARGO_OPT_24, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_87, &CARGO_OPT_49, &CARGO_OPT_50, &CARGO_OPT_51, &CARGO_OPT_52, &CARGO_OPT_53, &CARGO_OPT_54, &CARGO_OPT_55, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_39, &CARGO_OPT_37, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11, &CARGO_OPT_40],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["search"],
        description: "Search packages in crates.io",
        subcommands: &[],
        options: &[&CARGO_OPT_157, &CARGO_OPT_172, &CARGO_OPT_116, &CARGO_OPT_86, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["test", "t"],
        description: "Execute all unit and integration tests and build examples of a local package",
        subcommands: &[],
        options: &[&CARGO_OPT_173, &CARGO_OPT_174, &CARGO_OPT_175, &CARGO_OPT_176, &CARGO_OPT_177, &CARGO_OPT_178, &CARGO_OPT_18, &CARGO_OPT_19, &CARGO_OPT_20, &CARGO_OPT_21, &CARGO_OPT_22, &CARGO_OPT_23, &CARGO_OPT_24, &CARGO_OPT_25, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_179, &CARGO_OPT_180, &CARGO_OPT_181, &CARGO_OPT_182, &CARGO_OPT_183, &CARGO_OPT_184, &CARGO_OPT_185, &CARGO_OPT_186, &CARGO_OPT_187, &CARGO_OPT_188, &CARGO_OPT_189, &CARGO_OPT_34, &CARGO_OPT_55, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_37, &CARGO_OPT_39, &CARGO_OPT_57, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11, &CARGO_OPT_40],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["tree"],
        description: "Display a tree visualization of a dependency graph",
        subcommands: &[],
        options: &[&CARGO_OPT_23, &CARGO_OPT_190, &CARGO_OPT_191, &CARGO_OPT_20, &CARGO_OPT_192, &CARGO_OPT_193, &CARGO_OPT_194, &CARGO_OPT_195, &CARGO_OPT_196, &CARGO_OPT_197, &CARGO_OPT_198, &CARGO_OPT_199, &CARGO_OPT_25, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_200, &CARGO_OPT_201, &CARGO_OPT_202, &CARGO_OPT_35, &CARGO_OPT_36, &CARGO_OPT_203, &CARGO_OPT_204, &CARGO_OPT_205, &CARGO_OPT_206, &CARGO_OPT_207, &CARGO_OPT_208, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["uninstall"],
        description: "Remove a Rust binary",
        subcommands: &[],
        options: &[&CARGO_OPT_209, &CARGO_OPT_210, &CARGO_OPT_211, &CARGO_OPT_25, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["update"],
        description: "Update dependencies as recorded in the local lock file",
        subcommands: &[],
        options: &[&CARGO_OPT_212, &CARGO_OPT_213, &CARGO_OPT_23, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_214, &CARGO_OPT_215, &CARGO_OPT_216, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["vendor"],
        description: "Vendor all dependencies for a project locally",
        subcommands: &[],
        options: &[&CARGO_OPT_23, &CARGO_OPT_217, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_218, &CARGO_OPT_219, &CARGO_OPT_220, &CARGO_OPT_221, &CARGO_OPT_222, &CARGO_OPT_223, &CARGO_OPT_224, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["verify-project"],
        description: "Check correctness of crate manifest",
        subcommands: &[],
        options: &[&CARGO_OPT_23, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["version"],
        description: "Show version information",
        subcommands: &[],
        options: &[&CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["yank"],
        description: "Remove a pushed crate from the index",
        subcommands: &[],
        options: &[&CARGO_OPT_225, &CARGO_OPT_226, &CARGO_OPT_147, &CARGO_OPT_116, &CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_8, &CARGO_OPT_227, &CARGO_OPT_4, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["help"],
        description: "Print this message or the help of the given subcommand(s)",
        subcommands: &[],
        options: &[&CARGO_OPT_1, &CARGO_OPT_2, &CARGO_OPT_3, &CARGO_OPT_7, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["add"],
        description: "Add dependencies to a Cargo.toml manifest file",
        subcommands: &[],
        options: &[&CARGO_OPT_228, &CARGO_OPT_229, &CARGO_OPT_230, &CARGO_OPT_231, &CARGO_OPT_232, &CARGO_OPT_233, &CARGO_OPT_234, &CARGO_OPT_235, &CARGO_OPT_9, &CARGO_OPT_236, &CARGO_OPT_10, &CARGO_OPT_237, &CARGO_OPT_11, &CARGO_OPT_8, &CARGO_OPT_238, &CARGO_OPT_4, &CARGO_OPT_239, &CARGO_OPT_240, &CARGO_OPT_241, &CARGO_OPT_242, &CARGO_OPT_243, &CARGO_OPT_244, &CARGO_OPT_245, &CARGO_OPT_246, &CARGO_OPT_247],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["remove", "rm"],
        description: "Remove dependencies from a Cargo.toml manifest file",
        subcommands: &[],
        options: &[&CARGO_OPT_248, &CARGO_OPT_249, &CARGO_OPT_250, &CARGO_OPT_251, &CARGO_OPT_236, &CARGO_OPT_8, &CARGO_OPT_238, &CARGO_OPT_232, &CARGO_OPT_234, &CARGO_OPT_9, &CARGO_OPT_10, &CARGO_OPT_11, &CARGO_OPT_4],
        template: PathTemplate::None,
    }
];
