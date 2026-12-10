//! Fixture-output tests for the per-spec hooks: no real tools or network.

use std::fs;
use std::path::Path;

use serde_json::Value;

use super::generators::{
    GeneratorContext, GeneratorSuggestion, GeneratorTrigger, TriggerRule, has_alias_hook,
    has_custom_hook, has_post_process_hook, has_script_hook, run_custom_hook,
    run_post_process_hook, should_trigger,
};
use super::{
    CompletionKind, generators_apt, generators_azd, generators_chown, generators_docker_compose,
    generators_echo, generators_env, generators_gh, generators_npm, generators_ssh, generators_yarn,
};

fn ctx(line: &str) -> GeneratorContext<'static> {
    GeneratorContext {
        cwd: Path::new("."),
        path_env: None,
        tokens: line.split(' ').map(str::to_string).collect(),
        existing_suggestions: Vec::new(),
    }
}

fn pp(id: &str, line: &str, stdout: &str) -> Vec<GeneratorSuggestion> {
    run_post_process_hook(id, stdout, &ctx(line)).unwrap_or_else(|| panic!("no hook for {id}"))
}

fn custom(id: &str, line: &str) -> Vec<GeneratorSuggestion> {
    run_custom_hook(id, &ctx(line)).unwrap_or_else(|| panic!("no hook for {id}"))
}

/// Non-empty names, as the completion list would show them.
fn names(items: &[GeneratorSuggestion]) -> Vec<&str> {
    items
        .iter()
        .map(|s| s.name.as_str())
        .filter(|n| !n.is_empty())
        .collect()
}

fn desc(item: &GeneratorSuggestion) -> &str {
    item.description.as_deref().unwrap_or("")
}

fn check_hooks(node: &Value, missing: &mut Vec<String>) {
    match node {
        Value::Array(list) => list.iter().for_each(|n| check_hooks(n, missing)),
        Value::Object(map) => {
            for g in map.get("generators").and_then(Value::as_array).into_iter().flatten() {
                let id = g["id"].as_str().unwrap_or_default();
                // With `splitOn` the engine never calls `postProcess`.
                let split = g["splitOn"].is_string();
                for (field, found) in [
                    ("postProcess", split || has_post_process_hook(id)),
                    ("custom", has_custom_hook(id)),
                    ("scriptFn", has_script_hook(id)),
                ] {
                    if !g[field].is_null() && !found {
                        missing.push(format!("{field} {id}"));
                    }
                }
            }
            if let Some(id) = map.get("aliasFn").and_then(Value::as_str)
                && !has_alias_hook(id)
            {
                missing.push(format!("aliasFn {id}"));
            }
            map.values().for_each(|n| check_hooks(n, missing));
        }
        _ => {}
    }
}

#[test]
fn every_generator_function_in_the_specs_has_a_hook() {
    let mut missing = Vec::new();
    for entry in fs::read_dir(super::spec_engine::specs_dir()).expect("specs dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().is_some_and(|e| e == "json") {
            let raw = fs::read_to_string(&path).expect("read spec");
            check_hooks(&serde_json::from_str(&raw).expect("parse spec"), &mut missing);
        }
    }
    missing.sort();
    missing.dedup();
    assert!(missing.is_empty(), "generators without a hook:\n{}", missing.join("\n"));
}

#[test]
fn apt_hooks() {
    let listing = "Listing...\nvim/stable 9.0 amd64 [installed]\nvlc/stable 3.0 amd64\n";
    for id in ["apt:installedPackages", "apt:upgradablePackages"] {
        let items = pp(id, "apt remove ", listing);
        assert_eq!(names(&items), ["vim", "vlc"]);
        assert_eq!(desc(&items[1]), "Package");
    }
    assert_eq!(names(&generators_apt::parse_packages(listing, "vl")), ["vlc"]);
    assert!(custom("apt:packages", "apt install ").is_empty());
}

#[test]
fn azd_hooks() {
    let envs = pp(
        "azd:listEnvironments",
        "azd env select ",
        r#"[{"Name":"dev","IsDefault":true},{"Name":"prod","IsDefault":false}]"#,
    );
    assert_eq!(names(&envs), ["dev", "prod"]);
    assert_eq!(envs[0].display_name.as_deref(), Some("Default"));
    assert_eq!(envs[1].display_name, None);

    let vars = pp("azd:listEnvironmentVariables", "azd ", r#"{"B":"1","A":"2"}"#);
    assert_eq!(names(&vars), ["B", "A"]);

    let templates = r#"[{"name":"Todo","repositoryPath":"o/todo","tags":["web","api"]},
        {"name":"Chat","repositoryPath":"o/chat","tags":["api","ai"]}]"#;
    let listed = pp("azd:listTemplates", "azd ", templates);
    assert_eq!(names(&listed), ["o/todo", "o/chat"]);
    assert_eq!(desc(&listed[0]), "Todo");
    assert_eq!(names(&pp("azd:listTemplateTags", "azd ", templates)), ["ai", "api", "web"]);
    assert_eq!(names(&generators_azd::parse_templates(templates)), ["o/todo", "o/chat"]);
    assert_eq!(
        generators_azd::filtered_args(&ctx("azd init --filter web -t ").tokens),
        ["template", "list", "--output", "json", "--filter", "web"]
    );

    let extensions = r#"[{"id":"x","name":"X"},{"id":"x","name":"X old"},{"id":"y","name":"Y"}]"#;
    for id in ["azd:listExtensions", "azd:listInstalledExtensions"] {
        let items = pp(id, "azd ", extensions);
        assert_eq!(names(&items), ["x", "y"]);
        assert_eq!(desc(&items[0]), "X");
    }
    let keys = pp(
        "azd:listConfigKeys",
        "azd ",
        r#"[{"Key":"a.b","Description":"AB","Type":"string"},{"Key":"E","Type":"envvar"}]"#,
    );
    assert_eq!(names(&keys), ["a.b"]);
    assert!(pp("azd:listTemplates", "azd ", "ERROR: not logged in").is_empty());
}

#[test]
fn brew_hooks() {
    let out = "wget\nHOMEBREW=1\njq";
    let installed = pp("brew:formulaeGenerator", "brew rm ", out);
    assert_eq!(names(&installed), ["wget", "jq"]);
    assert_eq!(desc(&installed[0]), "Installed formula");
    for (id, label) in [
        ("brew:outdatedformulaeGenerator", "Outdated formula"),
        ("brew:generateAllFormulae", "Formula"),
        ("brew:generateAllCasks", "Cask"),
        ("brew:cask:uninstall", "Installed formula"),
    ] {
        let items = pp(id, "brew ", "a\nb");
        assert_eq!(names(&items), ["a", "b"]);
        assert_eq!(desc(&items[0]), label);
    }
    let services = pp("brew:servicesGenerator", "brew services restart ", "redis\nunbound\n");
    assert_eq!(names(&services), ["redis"]);
    assert_eq!(desc(&services[0]), "Restart redis");
    assert_eq!(names(&pp("brew:repositoriesGenerator", "brew untap ", "a/b\nc/d")), ["a/b", "c/d"]);
    let aliases = pp("brew:generateAliases", "brew ", "up\n  \n");
    assert_eq!(names(&aliases), ["up"]);
    assert_eq!(desc(&aliases[0]), "Execute alias up");
    assert_eq!(
        names(&custom("brew:abv:--category", "brew info --category ")),
        ["cask-install", "os-version"]
    );
    assert_eq!(
        names(&custom("brew:abv:--category", "brew info wget --category ")),
        ["install", "install-on-request", "build-error"]
    );
}

#[test]
fn bundle_hook() {
    let gems = pp("bundle:gemfileGemsGenerator", "bundle update ", "rake\nrails");
    assert_eq!(names(&gems), ["rake", "rails"]);
    assert_eq!(desc(&gems[0]), "Gem");
}

#[test]
fn chown_hook() {
    let users = generators_chown::parse_table("root 0\ndaemon 1", &ctx("chown ").tokens);
    assert_eq!(names(&users), ["root", "daemon"]);
    assert_eq!(desc(&users[0]), "User - uid: 0");
    let gids = generators_chown::parse_table("wheel 0", &ctx("chown -n root:").tokens);
    assert_eq!(names(&gids), ["0"]);
    assert_eq!(desc(&gids[0]), "Group - wheel");
}

#[test]
fn code_hooks() {
    for cli in ["code", "code-insiders", "code-tunnel", "code-tunnel-insiders"] {
        let items = pp(
            &format!("{cli}:createCodeGenerators"),
            "code --uninstall-extension ",
            "pub.one@1.2.3\n\npub.two@0.1.0",
        );
        assert_eq!(names(&items), ["pub.one", "pub.two"]);
        assert_eq!(desc(&items[0]), "Version: 1.2.3");
    }
}

#[test]
fn dd_hook() {
    let values = custom("dd:conv", "dd conv ");
    assert_eq!(values.len(), 16);
    assert_eq!(values[0].name, "ascii");
    assert_eq!(desc(&values[8]), "Do not stop processing on an input error");
}

#[test]
fn docker_compose_scripts() {
    let argv = generators_docker_compose::resolve_script(
        "docker-compose:servicesGenerator",
        &ctx("docker compose -f a.yml -f b.yml up "),
    );
    assert_eq!(
        argv.unwrap(),
        ["docker", "compose", "-f", "a.yml", "-f", "b.yml", "config", "--services"]
    );
    let argv = generators_docker_compose::resolve_script(
        "docker-compose:profilesGenerator",
        &ctx("docker-compose --profile "),
    );
    assert_eq!(argv.unwrap(), ["docker-compose", "config", "--profiles"]);
}

#[test]
fn echo_and_env_hooks() {
    let env = || vec![("HOME".to_string(), "/h".to_string())];
    let vars = generators_echo::variables(&ctx("echo ").tokens, env());
    assert_eq!(names(&vars), ["$HOME"]);
    assert_eq!(desc(&vars[0]), "Environment Variable");
    assert!(generators_echo::variables(&ctx("echo a b").tokens, env()).is_empty());
    assert_eq!(names(&generators_echo::variables(&ctx("echo a $H").tokens, env())), ["$HOME"]);
    let values = generators_env::variables(env());
    assert_eq!(names(&values), ["/h"]);
    assert_eq!(desc(&values[0]), "Environment variable");
}

#[test]
fn gh_hooks() {
    let branches = pp(
        "gh:remoteBranches",
        "gh pr create --base ",
        "  origin/main\n  fork/feat/x\n* topic branch",
    );
    assert_eq!(names(&branches), ["main", "feat/x", "topic branch"]);
    assert_eq!(branches[0].kind, Some(CompletionKind::Branch));
    assert_eq!(desc(&branches[2]), "Current branch");
    assert!(pp("gh:remoteBranches", "gh ", "fatal: not a git repository").is_empty());

    let repos = pp(
        "gh:listRepositories",
        "gh repo clone ",
        concat!(
            r#"{"nameWithOwner":"o/a","description":"A","isPrivate":true}"#,
            "\n",
            r#"{"nameWithOwner":"o/b","description":null,"isPrivate":false}"#,
        ),
    );
    assert_eq!(names(&repos), ["o/a", "o/b"]);
    assert_eq!(desc(&repos[0]), "A");
    assert_eq!(repos[1].description, None);
    assert_eq!(
        names(&generators_gh::parse_repositories(r#"[{"nameWithOwner":"o/c"}]"#)),
        ["o/c"]
    );
    assert!(custom("gh:listCustomRepositories", "gh repo clone /").is_empty());

    let prs = pp(
        "gh:listPR",
        "gh pr checkout ",
        r#"[{"number":7,"title":"Fix","headRefName":"fix","state":"OPEN"},
            {"number":6,"title":"Old","headRefName":"old","state":"MERGED"}]"#,
    );
    assert_eq!(names(&prs), ["7", "6"]);
    assert_eq!(prs[0].display_name.as_deref(), Some("Fix"));
    assert_eq!(desc(&prs[0]), "#7 | fix");
    assert_eq!(prs[0].kind, Some(CompletionKind::PullRequest));
    assert_eq!(prs[1].kind, Some(CompletionKind::PullRequestDone));

    let aliases = pp("gh:listAlias", "gh ", "co:\tpr checkout\npv:\tpr view");
    assert_eq!(names(&aliases), ["co", "pv"]);
    assert_eq!(desc(&aliases[0]), "Alias for 'pr checkout'");
    assert!(pp("gh:listAlias", "gh ", "").is_empty());
    assert_eq!(
        generators_gh::parse_alias("co:\tpr checkout\npv:\tpr view", "pv").as_deref(),
        Some("pr view")
    );
    assert_eq!(generators_gh::parse_alias("co:\tpr checkout", "c"), None);
}

#[test]
fn id_kill_and_killall_hooks() {
    assert_eq!(names(&pp("id:", "id ", "root\nnobody\n")), ["root", "nobody"]);
    assert_eq!(names(&pp("killall:-u", "killall -u ", "root\n")), ["root"]);

    let procs = pp("kill:", "kill ", "    1 /sbin/launchd\n  42 bash");
    assert_eq!(names(&procs), ["1", "42"]);
    assert_eq!(procs[0].display_name.as_deref(), Some("1 (launchd)"));
    assert_eq!(desc(&procs[0]), "/sbin/launchd");
    let signals = pp("kill:-s", "kill -s ", "HUP INT\nQUIT");
    assert_eq!(names(&signals), ["HUP", "INT", "QUIT"]);
    assert_eq!(desc(&signals[0]), "Send HUP instead of TERM");

    let all = pp("killall:", "killall ", "/Applications/A.app/Contents/MacOS/A\nsshd");
    assert_eq!(names(&all), ["A", "sshd"]);
    assert_eq!(desc(&all[0]), "/Applications/A.app/Contents/MacOS/A");
}

#[test]
fn lsof_hooks() {
    assert_eq!(names(&pp("lsof:-i#0", "lsof -i ", "")), ["4", "6"]);
    assert_eq!(names(&pp("lsof:-i#1", "lsof -i4", ""))[0], "-i4tcp");
    assert_eq!(names(&pp("lsof:-i#1", "lsof -i ", ""))[0], "tcp");
    let ifconfig = "lo0: flags\n\tinet 127.0.0.1 netmask\n\tinet6 ::1";
    assert_eq!(names(&pp("lsof:-i#2", "lsof tcp@", ifconfig)), ["tcp@127.0.0.1"]);
    assert_eq!(
        names(&pp("lsof:-i#3", "lsof tcp:", "")),
        ["tcp:http", "tcp:https", "tcp:who", "tcp:time"]
    );
}

#[test]
fn mount_hooks() {
    let partitions = "major minor  #blocks  name\n\n   8        0  1000 sda\n   8        1   999 sda1";
    let disks = pp("mount:#0", "mount ", partitions);
    assert_eq!(names(&disks), ["/dev/sda", "/dev/sda1"]);
    assert_eq!(desc(&disks[0]), "Block device");
    let mapped = pp("mount:#1", "mount ", "control\nluks-root");
    assert_eq!(names(&mapped), ["/dev/mapper/control", "/dev/mapper/luks-root"]);
    assert_eq!(desc(&mapped[0]), "Mapped block device");
}

#[test]
fn npm_hooks() {
    let pkg = r#"{"scripts":{"z":"run z","a":"run a"},"fig":{"a":{"description":"A!"}},
        "dependencies":{"react":"18"},"devDependencies":{"vitest":"1"},"workspaces":["w/a"]}"#;
    let scripts = pp("npm:npmScriptsGenerator", "npm run ", pkg);
    assert_eq!(names(&scripts), ["z", "a"]);
    assert_eq!(desc(&scripts[0]), "run z");
    assert_eq!(desc(&scripts[1]), "A!");
    assert!(pp("npm:npmScriptsGenerator", "npm run ", "").is_empty());
    assert_eq!(names(&generators_npm::parse_workspaces(pkg)), ["w/a"]);
    let deps = generators_npm::parse_dependencies(pkg, &ctx("npm uninstall react ").tokens);
    assert_eq!(names(&deps), ["vitest"]);
    assert_eq!(desc(&deps[0]), "dependency");
    assert_eq!(names(&generators_npm::parse_global_dependencies("npm\npnpm")), ["npm", "pnpm"]);
}

#[test]
fn npm_registry_search() {
    assert_eq!(
        generators_npm::search_args("reac")[3],
        "https://api.npms.io/v2/search/suggestions?q=reac&size=20"
    );
    assert_eq!(generators_npm::search_args("@a/b@")[3], "https://registry.npmjs.org/@a/b");
    let found = generators_npm::parse_search(
        r#"[{"package":{"name":"react","description":"UI"}}]"#,
        "reac",
    );
    assert_eq!(names(&found), ["react"]);
    assert_eq!(desc(&found[0]), "UI");
    let versions = generators_npm::parse_search(
        r#"{"dist-tags":{"latest":"2.0.0"},"versions":{"1.0.0":{},"2.0.0":{}}}"#,
        "react@",
    );
    assert_eq!(names(&versions), ["latest", "2.0.0", "1.0.0"]);
    assert_eq!(desc(&versions[0]), "2.0.0");
    // A scoped name without a second `@` is still a package search.
    let scoped = generators_npm::parse_search(r#"[{"package":{"name":"@a/b"}}]"#, "@a/b");
    assert_eq!(names(&scoped), ["@a/b"]);
    for id in ["npm:npmSearchGenerator", "yarn:npmSearchGenerator", "pnpm:npmSearchGenerator"] {
        assert!(custom(id, "npm install ").is_empty());
    }
}

#[test]
fn npx_hook() {
    assert_eq!(names(&pp("npx:", "npx ", "tsc\nvite")), ["tsc", "vite"]);
}

#[test]
fn pnpm_hooks() {
    let branches = pp("pnpm:searchBranches", "pnpm ", "* main\n+ other\n  topic");
    assert_eq!(names(&branches), ["main", "other", "topic"]);
    assert_eq!(desc(&branches[0]), "Current branch");
    let ls = "Legend: production dependency\n\n/p/demo (PRIVATE)\n\ndependencies:\nlodash 4.17.21\nfoo link:packages/foo\n\ndevDependencies:\ntypescript 4.7.4";
    assert_eq!(
        names(&pp("pnpm:generatorInstalledPackages", "pnpm rm ", ls)),
        ["lodash@4.17.21", "typescript@4.7.4"]
    );
    let pkg = r#"{"scripts":{"dev":"vite"},"dependencies":{"vue":"3"}}"#;
    assert_eq!(names(&pp("pnpm:npmScriptsGenerator", "pnpm run ", pkg)), ["dev"]);
    assert_eq!(names(&pp("pnpm:dependenciesGenerator", "pnpm rm ", pkg)), ["vue"]);
}

#[test]
fn ssh_hooks() {
    let known = "github.com ssh-ed25519 AAAA\n192.168.0.1 ssh-rsa BBBB\ngithub.com ssh-rsa CCCC\nlocalhost x";
    let hosts = generators_ssh::parse_known_hosts(known, "me@");
    assert_eq!(names(&hosts), ["me@github.com", "me@192.168.0.1"]);
    assert_eq!(desc(&hosts[0]), "SSH host");

    let cat = |path: &str| match path {
        "/h/.ssh/config" => "Include extra\nHost web\n  User a\nHost *".to_string(),
        "/h/.ssh/extra" => "host db".to_string(),
        _ => String::new(),
    };
    let lines = generators_ssh::config_lines("config", "/h", &cat, 0);
    assert_eq!(names(&generators_ssh::parse_config_hosts(&lines)), ["web", "db"]);
    // A self-including config terminates.
    let cycle = |_: &str| "Include config".to_string();
    assert!(generators_ssh::config_lines("config", "/h", &cycle, 0).len() < 20);
    for id in ["scp:knownHosts", "scp:configHosts", "rsync:knownHosts", "rsync:configHosts"] {
        assert!(has_custom_hook(id));
    }
}

#[test]
fn which_and_yo_hooks() {
    let programs = pp("which:programGenerator", "which ", "/usr/bin/ls\n/bin/sh");
    assert_eq!(names(&programs), ["ls", "sh"]);
    assert_eq!(desc(&programs[0]), "Executable file");
    let yo = pp("yo:yeomanGeneratorList", "yo ", "Available Generators:\n\n  my WEB:app\n");
    assert_eq!(names(&yo), ["my WEB:app"]);
    assert_eq!(yo[0].display_name.as_deref(), Some("My Web:app"));
    assert_eq!(desc(&yo[0]), "My Web:app Generator");
}

#[test]
fn yarn_hooks() {
    let all = pp(
        "yarn:allDependenciesGenerator",
        "yarn why ",
        r#"{"type":"tree","data":{"trees":[{"name":"react@18.0.0"},{"name":"vite@5"}]}}"#,
    );
    assert_eq!(names(&all), ["react", "vite"]);
    assert_eq!(
        names(&pp("yarn:configList", "yarn config get ", r#"info { "version-tag-prefix": "v" }"#)),
        ["version-tag-prefix"]
    );
    let pkg = r#"{"scripts":{"dev":"vite --host"},"dependencies":{"a":"1"},"devDependencies":{"b":"1"}}"#;
    assert_eq!(names(&pp("yarn:dependenciesGenerator", "yarn remove a ", pkg)), ["b"]);
    assert_eq!(names(&pp("yarn:npmScriptsGenerator", "yarn ", pkg)), ["dev"]);
    assert_eq!(
        names(&generators_yarn::parse_global_packages(pkg, &ctx("yarn global remove b ").tokens)),
        ["a"]
    );
    let clis = pp(
        "yarn:createCLIsGenerator",
        "yarn create re",
        r#"{"results":[{"package":{"name":"create-react-app","description":"CRA"}}]}"#,
    );
    assert_eq!(names(&clis), ["react-app"]);
    assert_eq!(desc(&clis[0]), "CRA");
    let argv = generators_yarn::resolve_script("yarn:createCLIsGenerator", &ctx("yarn create re"));
    assert_eq!(argv.unwrap()[4], "https://api.npms.io/v2/search?q=create-re&size=20");
    assert!(
        generators_yarn::resolve_script("yarn:createCLIsGenerator", &ctx("yarn create ")).is_none()
    );
    assert_eq!(
        generators_yarn::parse_script_alias(pkg, "dev").as_deref(),
        Some("vite --host")
    );
    assert_eq!(generators_yarn::parse_script_alias(pkg, "nope"), None);
}

#[test]
fn script_alias_expands_once_into_the_command_it_runs() {
    let parsed = super::tokens::parse_line_for_shell(
        "yarn docker ",
        12,
        super::shell_globals::SuggestShell::GitBash,
    );
    let dir = std::env::temp_dir().join(format!("edoctsur_yarn_alias_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    // Fake `npm prefix` and `cat`: the script `docker` runs `docker compose`.
    fs::write(dir.join("pkg.json"), r#"{"scripts":{"docker":"docker compose"}}"#).unwrap();
    #[cfg(windows)]
    {
        fs::write(dir.join("npm.cmd"), "@echo off\r\necho .\r\n").unwrap();
        fs::write(dir.join("cat.cmd"), "@type \"%~dp0pkg.json\"\r\n").unwrap();
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        for (name, body) in [("npm", "echo ."), ("cat", "/bin/cat \"${0%/*}/pkg.json\"")] {
            fs::write(dir.join(name), format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let path = dir.to_string_lossy().into_owned();
    let result = super::specs::complete_spec_with_env(&parsed, Some(&dir), Some(&path)).unwrap();
    let _ = fs::remove_dir_all(&dir);
    // Expanded once: the second `docker` is the command, so `compose` subcommands follow.
    // Expanding it again would give `docker compose compose ...`.
    assert!(result.items.iter().any(|c| c.label == "up"));
}

/// Each npx suggestion's `loadSpec` is its own name (`npx.ts:18-27`), which `isCommand` on the
/// arg already loads.
#[test]
fn npx_command_loads_the_spec_of_the_chosen_binary() {
    let parsed = super::tokens::parse_line_for_shell(
        "npx docker ",
        11,
        super::shell_globals::SuggestShell::GitBash,
    );
    let result = super::specs::complete_spec_with_env(&parsed, None, None).unwrap();
    assert!(result.items.iter().any(|c| c.label == "compose"));
}

#[test]
fn trigger_functions_for_apt_and_npm() {
    let rule = GeneratorTrigger::Rule(TriggerRule::Fn);
    let fires = |id: &str, new: &str, old: &str| should_trigger(Some(&rule), id, new, old);
    assert!(fires("apt:packages", "v", ""));
    assert!(!fires("apt:packages", "vi", "v"));
    assert!(fires("npm:npmSearchGenerator", "react@", "react"));
    assert!(!fires("npm:npmSearchGenerator", "react@1", "react@"));
    assert!(fires("npm:dependenciesGenerator", "-g", ""));
    assert!(!fires("npm:dependenciesGenerator", "re", "r"));
}
