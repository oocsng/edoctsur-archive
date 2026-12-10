//! Declarative command spec for `npm`, ported from Code-OSS's Fig spec
//! (`extensions/terminal-suggest/src/completions/npm.ts`).
//!
//! Local file generators ported (reading `package.json` without spawning processes):
//! - `npmScriptsGenerator` (`npm.ts:206-252`) for `npm run` / `npm run-script`
//! - `dependenciesGenerator` local branch (`npm.ts:161-191`) for `uninstall`/`explain`/`explore`
//! - `workspaceGenerator` (`npm.ts:123-158`) for `-w` / `--workspace`
//!
//! Skipped generators (network or subprocess):
//! - `npmSearchGenerator` (`npm.ts:102-121`): queries `api.npms.io` / `registry.npmjs.org` via `curl`
//! - `dependenciesGenerator` global branch (`npm.ts:192-201`): runs `npm root -g`

use std::fs;
use std::path::{Path, PathBuf};

use super::specs::{
    OptSpec, PathTemplate, SpecResult, SubcmdSpec, SuggestionSpec, push_opt_specs,
    push_subcmd_specs, push_suggestions, resolve_spec_tree,
};
use super::tokens::ParsedLine;
use super::{Completion, CompletionKind};

/// Walks up from `cwd` to locate the nearest `package.json`, matching
/// `npmScriptsGenerator` (`extensions/terminal-suggest/src/completions/npm.ts:211-215`).
fn find_package_json(cwd: &Path) -> Option<PathBuf> {
    let mut cur = Some(cwd);
    while let Some(dir) = cur {
        let candidate = dir.join("package.json");
        if candidate.is_file() {
            return Some(candidate);
        }
        cur = dir.parent();
    }
    None
}

fn read_package_json(cwd: &Path) -> Option<serde_json::Value> {
    let path = find_package_json(cwd)?;
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Lists scripts from `package.json` (respecting optional `fig` description overrides),
/// matching `npmScriptsGenerator` (`extensions/terminal-suggest/src/completions/npm.ts:206-252`).
fn read_npm_scripts(cwd: &Path) -> Vec<(String, String)> {
    let Some(pkg) = read_package_json(cwd) else {
        return Vec::new();
    };
    let Some(scripts) = pkg.get("scripts").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    let fig = pkg.get("fig").and_then(|v| v.as_object());
    scripts
        .iter()
        .map(|(name, val)| {
            let default_desc = val.as_str().unwrap_or("");
            let override_desc = fig
                .and_then(|f| f.get(name))
                .and_then(|entry| entry.get("description"))
                .and_then(|d| d.as_str());
            let desc = override_desc.unwrap_or(default_desc).to_string();
            (name.clone(), desc)
        })
        .collect()
}

/// Lists local dependencies from `package.json`, matching the non-global branch of
/// `dependenciesGenerator` (`extensions/terminal-suggest/src/completions/npm.ts:161-191`).
fn read_npm_dependencies(cwd: &Path, used_args: &[&str]) -> Vec<(String, &'static str)> {
    let Some(pkg) = read_package_json(cwd) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (field, label) in [
        ("dependencies", "dependency"),
        ("devDependencies", "devDependency"),
        ("optionalDependencies", "optionalDependency"),
    ] {
        if let Some(obj) = pkg.get(field).and_then(|v| v.as_object()) {
            for name in obj.keys() {
                if !used_args.contains(&name.as_str())
                    && !out.iter().any(|(existing, _)| existing == name)
                {
                    out.push((name.clone(), label));
                }
            }
        }
    }
    out
}

/// Lists configured `workspaces` from `package.json`, matching `workspaceGenerator`
/// (`extensions/terminal-suggest/src/completions/npm.ts:123-158`).
fn read_npm_workspaces(cwd: &Path) -> Vec<String> {
    let Some(pkg) = read_package_json(cwd) else {
        return Vec::new();
    };
    let Some(arr) = pkg.get("workspaces").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// Positional arg suggestions for `npm profile set` (`npm.ts:1101-1108`).
const PROFILE_SET_PROPS: &[SuggestionSpec] = &[
    SuggestionSpec { name: "email", description: "" },
    SuggestionSpec { name: "fullname", description: "" },
    SuggestionSpec { name: "homepage", description: "" },
    SuggestionSpec { name: "freenode", description: "" },
    SuggestionSpec { name: "twitter", description: "" },
    SuggestionSpec { name: "github", description: "" },
];

/// Positional arg suggestions for `npm profile enable-2fa` (`npm.ts:1132-1143`).
const PROFILE_2FA_MODES: &[SuggestionSpec] = &[
    SuggestionSpec {
        name: "auth-only",
        description: "Require an OTP when logging in or making changes to your account's authentication",
    },
    SuggestionSpec {
        name: "auth-and-writes",
        description: "Requires an OTP at all the times auth-only does, and also requires one when publishing a module, setting the latest dist-tag, or changing access via npm access and npm owner",
    },
];

/// Evaluates the `npm` command spec in argument position (`npm.ts:397-1623`).
pub(super) fn complete_npm(parsed: &ParsedLine<'_>, cwd: Option<&Path>) -> SpecResult {
    let resolved = resolve_spec_tree(NPM_SUBCOMMANDS, &[], &parsed.args);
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
        if opt.names.contains(&"--workspace")
            && let Some(cwd) = cwd
        {
            for ws in read_npm_workspaces(cwd) {
                items.push(Completion {
                    label: ws,
                    detail: Some("Workspaces".to_string()),
                    documentation: Some("Workspaces".to_string()),
                    kind: CompletionKind::OptionValue,
                    replacement_start: parsed.replacement_start,
                    replacement_len: parsed.replacement_len,
                });
            }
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

    match resolved.subcommand_path.as_slice() {
        ["run"] => {
            if let Some(cwd) = cwd {
                for (name, desc) in read_npm_scripts(cwd) {
                    let doc = (!desc.is_empty()).then_some(desc);
                    items.push(Completion {
                        label: name,
                        detail: doc.clone(),
                        documentation: doc,
                        kind: CompletionKind::Argument,
                        replacement_start: parsed.replacement_start,
                        replacement_len: parsed.replacement_len,
                    });
                }
            }
        }
        ["uninstall" | "r" | "un" | "remove" | "unlink" | "explain" | "explore"] => {
            if !parsed.args.contains(&"-g")
                && !parsed.args.contains(&"--global")
                && let Some(cwd) = cwd
            {
                for (name, kind_desc) in read_npm_dependencies(cwd, &parsed.args) {
                    items.push(Completion {
                        label: name,
                        detail: Some(kind_desc.to_string()),
                        documentation: Some(kind_desc.to_string()),
                        kind: CompletionKind::Argument,
                        replacement_start: parsed.replacement_start,
                        replacement_len: parsed.replacement_len,
                    });
                }
            }
        }
        ["profile", "set"] => {
            push_suggestions(
                PROFILE_SET_PROPS,
                CompletionKind::Argument,
                parsed.replacement_start,
                parsed.replacement_len,
                &mut items,
            );
        }
        ["profile", "enable-2fa"] => {
            push_suggestions(
                PROFILE_2FA_MODES,
                CompletionKind::Argument,
                parsed.replacement_start,
                parsed.replacement_len,
                &mut items,
            );
        }
        _ => {}
    }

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

// Options ported from `extensions/terminal-suggest/src/completions/npm.ts:254-1622`.
const NPM_OPT_0: OptSpec = OptSpec { names: &["-P", "--save-prod"], description: "Package will appear in your `dependencies`. This is the default unless `-D` or `-O` are present", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_1: OptSpec = OptSpec { names: &["-D", "--save-dev"], description: "Package will appear in your `devDependencies`", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_2: OptSpec = OptSpec { names: &["-O", "--save-optional"], description: "Package will appear in your `optionalDependencies`", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_3: OptSpec = OptSpec { names: &["--no-save"], description: "Prevents saving to `dependencies`", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_4: OptSpec = OptSpec { names: &["-E", "--save-exact"], description: "Saved dependencies will be configured with an exact version rather than using npm's default semver range operator", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_5: OptSpec = OptSpec { names: &["-B", "--save-bundle"], description: "Saved dependencies will also be added to your bundleDependencies list", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_6: OptSpec = OptSpec { names: &["-g", "--global"], description: "Operates in 'global' mode, so that packages are installed into the prefix folder instead of the current working directory", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_7: OptSpec = OptSpec { names: &["--global-style"], description: "Causes npm to install the package into your local node_modules folder with the same layout it uses with the global node_modules folder", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_8: OptSpec = OptSpec { names: &["--legacy-bundling"], description: "Causes npm to install the package such that versions of npm prior to 1.4, such as the one included with node 0.8, can install the package", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_9: OptSpec = OptSpec { names: &["--legacy-peer-deps"], description: "Bypass peerDependency auto-installation. Emulate install behavior of NPM v4 through v6", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_10: OptSpec = OptSpec { names: &["--package-lock-only"], description: "Only update the `package-lock.json`, instead of checking `node_modules` and downloading dependencies.", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_11: OptSpec = OptSpec { names: &["--strict-peer-deps"], description: "If set to true, and --legacy-peer-deps is not set, then any conflicting peerDependencies will be treated as an install failure", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_12: OptSpec = OptSpec { names: &["--no-package-lock"], description: "Ignores package-lock.json files when installing", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_13: OptSpec = OptSpec { names: &["--registry"], description: "The base URL of the npm registry", arg_name: Some("registry"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_14: OptSpec = OptSpec { names: &["--verbose"], description: "Show extra information", arg_name: Some("verbose"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_15: OptSpec = OptSpec { names: &["--omit"], description: "Dependency types to omit from the installation tree on disk", arg_name: Some("Package type"), repeatable: true, values: &[SuggestionSpec { name: "dev", description: "" }, SuggestionSpec { name: "optional", description: "" }, SuggestionSpec { name: "peer", description: "" }], template: PathTemplate::None };
const NPM_OPT_16: OptSpec = OptSpec { names: &["--ignore-scripts"], description: "If true, npm does not run scripts specified in package.json files", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_17: OptSpec = OptSpec { names: &["--no-audit"], description: "Submit audit reports alongside the current npm command to the default registry and all registries configured for scopes", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_18: OptSpec = OptSpec { names: &["--no-bin-links"], description: "Tells npm to not create symlinks (or .cmd shims on Windows) for package executables", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_19: OptSpec = OptSpec { names: &["--no-fund"], description: "Hides the message at the end of each npm install acknowledging the number of dependencies looking for funding", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_20: OptSpec = OptSpec { names: &["--dry-run"], description: "Indicates that you don't want npm to make any changes and that it should only report what it would have done", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_21: OptSpec = OptSpec { names: &["-w", "--workspace"], description: "Enable running a command in the context of the configured workspaces of the current project", arg_name: Some("workspace"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_22: OptSpec = OptSpec { names: &["-ws", "--workspaces"], description: "Enable running a command in the context of all the configured workspaces", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_23: OptSpec = OptSpec { names: &["--if-present"], description: "Npm will not exit with an error code when run-script is invoked for a script that isn't defined in the scripts section of package.json", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_24: OptSpec = OptSpec { names: &["--silent"], description: "", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_25: OptSpec = OptSpec { names: &["--script-shell"], description: "The shell to use for scripts run with the npm exec, npm run and npm init <pkg> commands", arg_name: Some("script-shell"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_26: OptSpec = OptSpec { names: &["--"], description: "", arg_name: Some("args"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_27: OptSpec = OptSpec { names: &["-y", "--yes"], description: "Automatically answer 'yes' to any prompts that npm might print on the command line", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_28: OptSpec = OptSpec { names: &["-w"], description: "Create the folders and boilerplate expected while also adding a reference to your project workspaces property", arg_name: Some("dir"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_29: OptSpec = OptSpec { names: &["--scope"], description: "Associate an operation with a scope for a scoped registry", arg_name: Some("scope"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_30: OptSpec = OptSpec { names: &["--audit-level"], description: "The minimum level of vulnerability for npm audit to exit with a non-zero exit code", arg_name: Some("audit"), repeatable: false, values: &[SuggestionSpec { name: "info", description: "" }, SuggestionSpec { name: "low", description: "" }, SuggestionSpec { name: "moderate", description: "" }, SuggestionSpec { name: "high", description: "" }, SuggestionSpec { name: "critical", description: "" }, SuggestionSpec { name: "none", description: "" }], template: PathTemplate::None };
const NPM_OPT_31: OptSpec = OptSpec { names: &["--package-lock-only"], description: "Current operation will only use the package-lock.json, ignoring node_modules", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_32: OptSpec = OptSpec { names: &["--json"], description: "Show output in json format", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_33: OptSpec = OptSpec { names: &["-f", "--force"], description: "Removes various protections against unfortunate side effects, common mistakes, unnecessary performance degradation, and malicious input", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_34: OptSpec = OptSpec { names: &["--no-browser"], description: "Display in command line instead of browser", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_35: OptSpec = OptSpec { names: &["--browser"], description: "The browser that is called by the npm bugs command to open websites", arg_name: Some("browser"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_36: OptSpec = OptSpec { names: &["--cache"], description: "The location of npm's cache directory", arg_name: Some("cache"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_37: OptSpec = OptSpec { names: &["--audit"], description: "When 'true' submit audit reports alongside the current npm command to the default registry and all registries configured for scopes", arg_name: Some("audit"), repeatable: false, values: &[SuggestionSpec { name: "true", description: "" }, SuggestionSpec { name: "false", description: "" }], template: PathTemplate::None };
const NPM_OPT_38: OptSpec = OptSpec { names: &["--no-audit"], description: "Do not submit audit reports alongside the current npm command", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_39: OptSpec = OptSpec { names: &["-g", "--global"], description: "Sets it globally", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_40: OptSpec = OptSpec { names: &["-g"], description: "Lists globally installed packages", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_41: OptSpec = OptSpec { names: &["-l"], description: "Also shows defaults", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_42: OptSpec = OptSpec { names: &["--global"], description: "Edits the global config", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_43: OptSpec = OptSpec { names: &["--browser"], description: "The browser that is called by the npm docs command to open websites", arg_name: Some("browser"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_44: OptSpec = OptSpec { names: &["--editor"], description: "The command to run for npm edit or npm config edit", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_45: OptSpec = OptSpec { names: &["--viewer"], description: "The program to use to view help content", arg_name: Some("viewer"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_46: OptSpec = OptSpec { names: &["-l", "--long"], description: "Show extended information", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_47: OptSpec = OptSpec { names: &["-a", "-all"], description: "Show all outdated or installed packages", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_48: OptSpec = OptSpec { names: &["-p", "--parseable"], description: "Output parseable results from commands that write to standard output", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_49: OptSpec = OptSpec { names: &["--depth"], description: "The depth to go when recursing packages", arg_name: Some("depth"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_50: OptSpec = OptSpec { names: &["--link"], description: "Limits output to only those packages that are linked", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_51: OptSpec = OptSpec { names: &["--no-unicode"], description: "Uses unicode characters in the tree output", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_52: OptSpec = OptSpec { names: &["--otp"], description: "One-time password from a two-factor authenticator", arg_name: Some("otp"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_53: OptSpec = OptSpec { names: &["-g"], description: "Checks globally", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_54: OptSpec = OptSpec { names: &["--pack-destination"], description: "Directory in which npm pack will save tarballs", arg_name: Some("pack-destination"), repeatable: false, values: &[], template: PathTemplate::Folders };
const NPM_OPT_55: OptSpec = OptSpec { names: &["-f", "--force"], description: "Removes various protections against unfortunate side effects, common mistakes, unnecessary performance degradation, and malicious input. Allow clobbering existing values in npm pkg", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_56: OptSpec = OptSpec { names: &["-g", "--global"], description: "Print the global prefix to standard out", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_57: OptSpec = OptSpec { names: &["--production"], description: "Remove the packages specified in your devDependencies", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_58: OptSpec = OptSpec { names: &["--tag"], description: "Registers the published package with the given tag", arg_name: Some("tag"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_59: OptSpec = OptSpec { names: &["--access"], description: "Sets scoped package to be publicly viewable if set to 'public'", arg_name: None, repeatable: false, values: &[SuggestionSpec { name: "restricted", description: "" }, SuggestionSpec { name: "public", description: "" }], template: PathTemplate::None };
const NPM_OPT_60: OptSpec = OptSpec { names: &["--browser"], description: "The browser that is called by the npm repo command to open websites", arg_name: Some("browser"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_61: OptSpec = OptSpec { names: &["--"], description: "", arg_name: Some("arg"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_62: OptSpec = OptSpec { names: &["-g", "--global"], description: "Print the effective global node_modules folder to standard out", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_63: OptSpec = OptSpec { names: &["--color"], description: "Show colors", arg_name: Some("always"), repeatable: false, values: &[SuggestionSpec { name: "always", description: "" }], template: PathTemplate::None };
const NPM_OPT_64: OptSpec = OptSpec { names: &["--no-color"], description: "Do not show colors", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_65: OptSpec = OptSpec { names: &["--no-description"], description: "Do not show descriptions", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_66: OptSpec = OptSpec { names: &["--searchopts"], description: "Space-separated options that are always passed to search", arg_name: Some("searchopts"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_67: OptSpec = OptSpec { names: &["--searchexclude"], description: "Space-separated options that limit the results from search", arg_name: Some("searchexclude"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_68: OptSpec = OptSpec { names: &["--prefer-online"], description: "If true, staleness checks for cached data will be forced, making the CLI look for updates immediately even for fresh package data", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_69: OptSpec = OptSpec { names: &["--prefer-offline"], description: "If true, staleness checks for cached data will be bypassed, but missing data will be requested from the server", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_70: OptSpec = OptSpec { names: &["--offline"], description: "Force offline mode: no network requests will be done during install", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_71: OptSpec = OptSpec { names: &["--no-unicode"], description: "Do not use unicode characters in the tree output", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_72: OptSpec = OptSpec { names: &["--read-only"], description: "This is used to mark a token as unable to publish when configuring limited access tokens with the npm token create command", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_73: OptSpec = OptSpec { names: &["--cidr"], description: "This is a list of CIDR address to be used when configuring limited access tokens with the npm token create command", arg_name: Some("cidr"), repeatable: true, values: &[], template: PathTemplate::None };
const NPM_OPT_74: OptSpec = OptSpec { names: &["-S", "--save"], description: "Package will be removed from your dependencies", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_75: OptSpec = OptSpec { names: &["-g"], description: "Uninstall global package", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_76: OptSpec = OptSpec { names: &["-f", "--force"], description: "Allow unpublishing all versions of a published package. Removes various protections against unfortunate side effects, common mistakes, unnecessary performance degradation, and malicious input", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_77: OptSpec = OptSpec { names: &["-g"], description: "Update global package", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_78: OptSpec = OptSpec { names: &["--save"], description: "Update the semver values of direct dependencies in your project package.json", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_79: OptSpec = OptSpec { names: &["--allow-same-version"], description: "Prevents throwing an error when npm version is used to set the new version to the same value as the current version", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_80: OptSpec = OptSpec { names: &["--no-commit-hooks"], description: "Do not run git commit hooks when using the npm version command", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_81: OptSpec = OptSpec { names: &["--no-git-tag-version"], description: "Do not tag the commit when using the npm version command", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_82: OptSpec = OptSpec { names: &["--preid"], description: "The 'prerelease identifier' to use as a prefix for the 'prerelease' part of a semver. Like the rc in 1.2.0-rc.8", arg_name: Some("prerelease-id"), repeatable: false, values: &[], template: PathTemplate::None };
const NPM_OPT_83: OptSpec = OptSpec { names: &["--sign-git-tag"], description: "If set to true, then the npm version command will tag the version using -s to add a signature", arg_name: None, repeatable: false, values: &[], template: PathTemplate::None };

/// Top-level `npm` subcommands ported from
/// `extensions/terminal-suggest/src/completions/npm.ts:403-1622`.
const NPM_SUBCOMMANDS: &[SubcmdSpec] = &[
    SubcmdSpec {
        names: &["install", "i", "add"],
        description: "Install a package and its dependencies",
        subcommands: &[],
        options: &[&NPM_OPT_0, &NPM_OPT_1, &NPM_OPT_2, &NPM_OPT_3, &NPM_OPT_4, &NPM_OPT_5, &NPM_OPT_6, &NPM_OPT_7, &NPM_OPT_8, &NPM_OPT_9, &NPM_OPT_10, &NPM_OPT_11, &NPM_OPT_12, &NPM_OPT_13, &NPM_OPT_14, &NPM_OPT_15, &NPM_OPT_16, &NPM_OPT_17, &NPM_OPT_18, &NPM_OPT_19, &NPM_OPT_20, &NPM_OPT_21, &NPM_OPT_22],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["run", "run-script"],
        description: "Run arbitrary package scripts",
        subcommands: &[],
        options: &[&NPM_OPT_21, &NPM_OPT_22, &NPM_OPT_23, &NPM_OPT_24, &NPM_OPT_16, &NPM_OPT_25, &NPM_OPT_26],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["init"],
        description: "Trigger the initialization",
        subcommands: &[],
        options: &[&NPM_OPT_27, &NPM_OPT_28],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["access"],
        description: "Set access controls on private packages",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["adduser", "login"],
        description: "Add a registry user account",
        subcommands: &[],
        options: &[&NPM_OPT_13, &NPM_OPT_29],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["audit"],
        description: "Run a security audit",
        subcommands: &[
            SubcmdSpec {
                names: &["fix"],
                description: "If the fix argument is provided, then remediations will be applied to the package tree",
                subcommands: &[],
                options: &[&NPM_OPT_20, &NPM_OPT_33, &NPM_OPT_21, &NPM_OPT_22],
                template: PathTemplate::None,
            }
        ],
        options: &[&NPM_OPT_21, &NPM_OPT_22, &NPM_OPT_30, &NPM_OPT_31, &NPM_OPT_32, &NPM_OPT_15],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["bin"],
        description: "Print the folder where npm will install executables",
        subcommands: &[],
        options: &[&NPM_OPT_6],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["bugs", "issues"],
        description: "Report bugs for a package in a web browser",
        subcommands: &[],
        options: &[&NPM_OPT_34, &NPM_OPT_35, &NPM_OPT_13],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["cache"],
        description: "Manipulates packages cache",
        subcommands: &[
            SubcmdSpec {
                names: &["add"],
                description: "Add the specified packages to the local cache",
                subcommands: &[],
                options: &[],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["clean"],
                description: "Delete all data out of the cache folder",
                subcommands: &[],
                options: &[],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["verify"],
                description: "Verify the contents of the cache folder, garbage collecting any unneeded data, and verifying the integrity of the cache index and all cached data",
                subcommands: &[],
                options: &[],
                template: PathTemplate::None,
            }
        ],
        options: &[&NPM_OPT_36],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["ci", "clean-install", "install-clean"],
        description: "Install a project with a clean slate",
        subcommands: &[],
        options: &[&NPM_OPT_37, &NPM_OPT_38, &NPM_OPT_16, &NPM_OPT_25, &NPM_OPT_14, &NPM_OPT_13],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["cit"],
        description: "Install a project with a clean slate and run tests",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["clean-install-test"],
        description: "Install a project with a clean slate and run tests",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["completion"],
        description: "Tab completion for npm",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["config", "c"],
        description: "Manage the npm configuration files",
        subcommands: &[
            SubcmdSpec {
                names: &["set"],
                description: "Sets the config key to the value",
                subcommands: &[],
                options: &[&NPM_OPT_39],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["get"],
                description: "Echo the config value to stdout",
                subcommands: &[],
                options: &[],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["list"],
                description: "Show all the config settings",
                subcommands: &[],
                options: &[&NPM_OPT_40, &NPM_OPT_41, &NPM_OPT_32],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["delete"],
                description: "Deletes the key from all configuration files",
                subcommands: &[],
                options: &[],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["edit"],
                description: "Opens the config file in an editor",
                subcommands: &[],
                options: &[&NPM_OPT_42],
                template: PathTemplate::None,
            }
        ],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["create"],
        description: "Create a package.json file",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["dedupe", "ddp"],
        description: "Reduce duplication in the package tree",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["deprecate"],
        description: "Deprecate a version of a package",
        subcommands: &[],
        options: &[&NPM_OPT_13],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["dist-tag"],
        description: "Modify package distribution tags",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["docs", "home"],
        description: "Open documentation for a package in a web browser",
        subcommands: &[],
        options: &[&NPM_OPT_21, &NPM_OPT_22, &NPM_OPT_13, &NPM_OPT_34, &NPM_OPT_43],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["doctor"],
        description: "Check your npm environment",
        subcommands: &[],
        options: &[&NPM_OPT_13],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["edit"],
        description: "Edit an installed package",
        subcommands: &[],
        options: &[&NPM_OPT_44],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["explain", "why"],
        description: "Explain installed packages",
        subcommands: &[],
        options: &[&NPM_OPT_32, &NPM_OPT_21, &NPM_OPT_22],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["explore"],
        description: "Browse an installed package",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["fund"],
        description: "Retrieve funding information",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["get"],
        description: "Echo the config value to stdout",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["help"],
        description: "Get help on npm",
        subcommands: &[],
        options: &[&NPM_OPT_45],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["help-search"],
        description: "Search npm help documentation",
        subcommands: &[],
        options: &[&NPM_OPT_46],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["hook"],
        description: "Manage registry hooks",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["install-ci-test"],
        description: "Install a project with a clean slate and run tests",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["install-test"],
        description: "Install package(s) and run tests",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["it"],
        description: "Install package(s) and run tests",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["link"],
        description: "Symlink a package folder",
        subcommands: &[],
        options: &[],
        template: PathTemplate::Files,
    },
    SubcmdSpec {
        names: &["ln"],
        description: "Symlink a package folder",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["logout"],
        description: "Log out of the registry",
        subcommands: &[],
        options: &[&NPM_OPT_13, &NPM_OPT_29],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["ls", "list"],
        description: "List installed packages",
        subcommands: &[],
        options: &[&NPM_OPT_47, &NPM_OPT_32, &NPM_OPT_46, &NPM_OPT_48, &NPM_OPT_49, &NPM_OPT_50, &NPM_OPT_31, &NPM_OPT_51, &NPM_OPT_6, &NPM_OPT_15, &NPM_OPT_21, &NPM_OPT_22],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["org"],
        description: "Manage orgs",
        subcommands: &[
            SubcmdSpec {
                names: &["set"],
                description: "Add a user to an org or manage roles",
                subcommands: &[],
                options: &[&NPM_OPT_13, &NPM_OPT_52],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["rm"],
                description: "Remove a user from an org",
                subcommands: &[],
                options: &[&NPM_OPT_13, &NPM_OPT_52],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["ls"],
                description: "List users in an org or see what roles a particular user has in an org",
                subcommands: &[],
                options: &[&NPM_OPT_13, &NPM_OPT_52, &NPM_OPT_32, &NPM_OPT_48],
                template: PathTemplate::None,
            }
        ],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["outdated"],
        description: "Check for outdated packages",
        subcommands: &[],
        options: &[&NPM_OPT_47, &NPM_OPT_32, &NPM_OPT_46, &NPM_OPT_48, &NPM_OPT_53, &NPM_OPT_21, &NPM_OPT_22],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["owner", "author"],
        description: "Manage package owners",
        subcommands: &[
            SubcmdSpec {
                names: &["ls"],
                description: "List all the users who have access to modify a package and push new versions. Handy when you need to know who to bug for help",
                subcommands: &[],
                options: &[&NPM_OPT_13],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["add"],
                description: "Add a new user as a maintainer of a package. This user is enabled to modify metadata, publish new versions, and add other owners",
                subcommands: &[],
                options: &[&NPM_OPT_13, &NPM_OPT_52],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["rm"],
                description: "Remove a user from the package owner list. This immediately revokes their privileges",
                subcommands: &[],
                options: &[&NPM_OPT_13, &NPM_OPT_52],
                template: PathTemplate::None,
            }
        ],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["pack"],
        description: "Create a tarball from a package",
        subcommands: &[],
        options: &[&NPM_OPT_32, &NPM_OPT_20, &NPM_OPT_21, &NPM_OPT_22, &NPM_OPT_54],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["ping"],
        description: "Ping npm registry",
        subcommands: &[],
        options: &[&NPM_OPT_13],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["pkg"],
        description: "Manages your package.json",
        subcommands: &[
            SubcmdSpec {
                names: &["get"],
                description: "Retrieves a value key, defined in your package.json file. It is possible to get multiple values and values for child fields",
                subcommands: &[],
                options: &[&NPM_OPT_32, &NPM_OPT_21, &NPM_OPT_22],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["set"],
                description: "Sets a value in your package.json based on the field value. It is possible to set multiple values and values for child fields",
                subcommands: &[],
                options: &[&NPM_OPT_32, &NPM_OPT_21, &NPM_OPT_22, &NPM_OPT_55],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["delete"],
                description: "Deletes a key from your package.json",
                subcommands: &[],
                options: &[&NPM_OPT_21, &NPM_OPT_22, &NPM_OPT_55],
                template: PathTemplate::None,
            }
        ],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["prefix"],
        description: "Display prefix",
        subcommands: &[],
        options: &[&NPM_OPT_56],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["profile"],
        description: "Change settings on your registry profile",
        subcommands: &[
            SubcmdSpec {
                names: &["get"],
                description: "Display all of the properties of your profile, or one or more specific properties",
                subcommands: &[],
                options: &[&NPM_OPT_13, &NPM_OPT_32, &NPM_OPT_48, &NPM_OPT_52],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["set"],
                description: "Set the value of a profile property",
                subcommands: &[
                    SubcmdSpec {
                        names: &["password"],
                        description: "Change your password. This is interactive, you'll be prompted for your current password and a new password",
                        subcommands: &[],
                        options: &[],
                        template: PathTemplate::None,
                    }
                ],
                options: &[&NPM_OPT_13, &NPM_OPT_32, &NPM_OPT_48, &NPM_OPT_52],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["enable-2fa"],
                description: "Enables two-factor authentication",
                subcommands: &[],
                options: &[&NPM_OPT_13, &NPM_OPT_52],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["disable-2fa"],
                description: "Disables two-factor authentication",
                subcommands: &[],
                options: &[&NPM_OPT_13, &NPM_OPT_52],
                template: PathTemplate::None,
            }
        ],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["prune"],
        description: "Remove extraneous packages",
        subcommands: &[],
        options: &[&NPM_OPT_15, &NPM_OPT_20, &NPM_OPT_32, &NPM_OPT_57, &NPM_OPT_21, &NPM_OPT_22],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["publish"],
        description: "Publish a package",
        subcommands: &[],
        options: &[&NPM_OPT_58, &NPM_OPT_21, &NPM_OPT_22, &NPM_OPT_59, &NPM_OPT_20, &NPM_OPT_52],
        template: PathTemplate::Folders,
    },
    SubcmdSpec {
        names: &["rebuild", "rb"],
        description: "Rebuild a package",
        subcommands: &[],
        options: &[&NPM_OPT_6, &NPM_OPT_21, &NPM_OPT_22, &NPM_OPT_16, &NPM_OPT_18],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["repo"],
        description: "Open package repository page in the browser",
        subcommands: &[],
        options: &[&NPM_OPT_21, &NPM_OPT_22, &NPM_OPT_34, &NPM_OPT_60],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["restart"],
        description: "Restart a package",
        subcommands: &[],
        options: &[&NPM_OPT_16, &NPM_OPT_25, &NPM_OPT_61],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["root"],
        description: "Display npm root",
        subcommands: &[],
        options: &[&NPM_OPT_62],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["search", "s", "se", "find"],
        description: "Search for packages",
        subcommands: &[],
        options: &[&NPM_OPT_46, &NPM_OPT_32, &NPM_OPT_63, &NPM_OPT_64, &NPM_OPT_48, &NPM_OPT_65, &NPM_OPT_66, &NPM_OPT_67, &NPM_OPT_13, &NPM_OPT_68, &NPM_OPT_69, &NPM_OPT_70],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["set"],
        description: "Sets the config key to the value",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["set-script"],
        description: "Set tasks in the scripts section of package.json",
        subcommands: &[],
        options: &[&NPM_OPT_21, &NPM_OPT_22],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["shrinkwrap"],
        description: "Lock down dependency versions for publication",
        subcommands: &[],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["star"],
        description: "Mark your favorite packages",
        subcommands: &[],
        options: &[&NPM_OPT_13, &NPM_OPT_71],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["stars"],
        description: "View packages marked as favorites",
        subcommands: &[],
        options: &[&NPM_OPT_13],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["start"],
        description: "Start a package",
        subcommands: &[],
        options: &[&NPM_OPT_16, &NPM_OPT_25, &NPM_OPT_61],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["stop"],
        description: "Stop a package",
        subcommands: &[],
        options: &[&NPM_OPT_16, &NPM_OPT_25, &NPM_OPT_61],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["team"],
        description: "Manage organization teams and team memberships",
        subcommands: &[
            SubcmdSpec {
                names: &["create"],
                description: "",
                subcommands: &[],
                options: &[&NPM_OPT_13, &NPM_OPT_52],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["destroy"],
                description: "",
                subcommands: &[],
                options: &[&NPM_OPT_13, &NPM_OPT_52],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["add"],
                description: "",
                subcommands: &[],
                options: &[&NPM_OPT_13, &NPM_OPT_52],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["rm"],
                description: "",
                subcommands: &[],
                options: &[&NPM_OPT_13, &NPM_OPT_52],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["ls"],
                description: "",
                subcommands: &[],
                options: &[&NPM_OPT_13, &NPM_OPT_32, &NPM_OPT_48],
                template: PathTemplate::None,
            }
        ],
        options: &[],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["test", "tst", "t"],
        description: "Test a package",
        subcommands: &[],
        options: &[&NPM_OPT_16, &NPM_OPT_25],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["token"],
        description: "Manage your authentication tokens",
        subcommands: &[
            SubcmdSpec {
                names: &["list"],
                description: "Shows a table of all active authentication tokens",
                subcommands: &[],
                options: &[&NPM_OPT_32, &NPM_OPT_48],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["create"],
                description: "Create a new authentication token",
                subcommands: &[],
                options: &[&NPM_OPT_72, &NPM_OPT_73],
                template: PathTemplate::None,
            },
            SubcmdSpec {
                names: &["revoke"],
                description: "Immediately removes an authentication token from the registry. You will no longer be able to use it",
                subcommands: &[],
                options: &[],
                template: PathTemplate::None,
            }
        ],
        options: &[&NPM_OPT_13, &NPM_OPT_52],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["uninstall"],
        description: "Uninstall a package",
        subcommands: &[],
        options: &[&NPM_OPT_74, &NPM_OPT_1, &NPM_OPT_2, &NPM_OPT_3, &NPM_OPT_75, &NPM_OPT_21, &NPM_OPT_22],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["r", "rm"],
        description: "Uninstall a package",
        subcommands: &[],
        options: &[&NPM_OPT_74, &NPM_OPT_1, &NPM_OPT_2, &NPM_OPT_3, &NPM_OPT_75, &NPM_OPT_21, &NPM_OPT_22],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["un"],
        description: "Uninstall a package",
        subcommands: &[],
        options: &[&NPM_OPT_74, &NPM_OPT_1, &NPM_OPT_2, &NPM_OPT_3, &NPM_OPT_75, &NPM_OPT_21, &NPM_OPT_22],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["remove"],
        description: "Uninstall a package",
        subcommands: &[],
        options: &[&NPM_OPT_74, &NPM_OPT_1, &NPM_OPT_2, &NPM_OPT_3, &NPM_OPT_75, &NPM_OPT_21, &NPM_OPT_22],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["unlink"],
        description: "Uninstall a package",
        subcommands: &[],
        options: &[&NPM_OPT_74, &NPM_OPT_1, &NPM_OPT_2, &NPM_OPT_3, &NPM_OPT_75, &NPM_OPT_21, &NPM_OPT_22],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["unpublish"],
        description: "Remove a package from the registry",
        subcommands: &[],
        options: &[&NPM_OPT_20, &NPM_OPT_76, &NPM_OPT_21, &NPM_OPT_22],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["unstar"],
        description: "Remove an item from your favorite packages",
        subcommands: &[],
        options: &[&NPM_OPT_13, &NPM_OPT_52, &NPM_OPT_71],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["update", "upgrade", "up"],
        description: "Update a package",
        subcommands: &[],
        options: &[&NPM_OPT_77, &NPM_OPT_7, &NPM_OPT_8, &NPM_OPT_11, &NPM_OPT_12, &NPM_OPT_15, &NPM_OPT_16, &NPM_OPT_17, &NPM_OPT_18, &NPM_OPT_19, &NPM_OPT_78, &NPM_OPT_20, &NPM_OPT_21, &NPM_OPT_22],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["version"],
        description: "Bump a package version",
        subcommands: &[],
        options: &[&NPM_OPT_21, &NPM_OPT_22, &NPM_OPT_32, &NPM_OPT_79, &NPM_OPT_80, &NPM_OPT_81, &NPM_OPT_82, &NPM_OPT_83],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["view", "v", "info", "show"],
        description: "View registry info",
        subcommands: &[],
        options: &[&NPM_OPT_21, &NPM_OPT_22, &NPM_OPT_32],
        template: PathTemplate::None,
    },
    SubcmdSpec {
        names: &["whoami"],
        description: "Display npm username",
        subcommands: &[],
        options: &[&NPM_OPT_13],
        template: PathTemplate::None,
    }
];
