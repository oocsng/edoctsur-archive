//! `azd` spec generator hooks ported from Code-OSS
//! `extensions/terminal-suggest/src/completions/azd.ts`.

use std::collections::{BTreeSet, HashSet};

use serde_json::Value;

use super::generators::{GeneratorContext, GeneratorSuggestion};

pub(super) fn has_post_process(id: &str) -> bool {
    matches!(
        id,
        "azd:listEnvironments"
            | "azd:listEnvironmentVariables"
            | "azd:listTemplates"
            | "azd:listTemplateTags"
            | "azd:listExtensions"
            | "azd:listInstalledExtensions"
            | "azd:listConfigKeys"
    )
}

pub(super) fn has_custom(id: &str) -> bool {
    id == "azd:listTemplatesFiltered"
}

/// `azdGenerators.*.postProcess` (`azd.ts:41-111,147-210`). Unparsable output yields nothing.
pub(super) fn post_process(id: &str, stdout: &str) -> Option<Vec<GeneratorSuggestion>> {
    if !has_post_process(id) {
        return None;
    }
    let Ok(json) = serde_json::from_str::<Value>(stdout) else {
        return Some(Vec::new());
    };
    let list = json.as_array().map_or(&[][..], Vec::as_slice);
    Some(match id {
        // `azd.ts:42-55`
        "azd:listEnvironments" => list
            .iter()
            .map(|env| GeneratorSuggestion {
                name: text(env, "Name"),
                display_name: (env["IsDefault"] == true).then(|| "Default".to_string()),
                ..GeneratorSuggestion::default()
            })
            .collect(),
        // `azd.ts:56-68`
        "azd:listEnvironmentVariables" => json
            .as_object()
            .into_iter()
            .flat_map(|vars| vars.keys())
            .map(GeneratorSuggestion::simple)
            .collect(),
        // `azd.ts:69-84`
        "azd:listTemplates" => templates(list),
        // `azd.ts:85-110`
        "azd:listTemplateTags" => list
            .iter()
            .filter_map(|t| t["tags"].as_array())
            .flatten()
            .filter_map(Value::as_str)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(GeneratorSuggestion::simple)
            .collect(),
        // `azd.ts:147-193`: first entry per id.
        "azd:listExtensions" | "azd:listInstalledExtensions" => {
            let mut seen = HashSet::new();
            list.iter()
                .filter(|ext| seen.insert(text(ext, "id")))
                .map(|ext| GeneratorSuggestion::described(text(ext, "id"), text(ext, "name")))
                .collect()
        }
        // `azd.ts:194-209`: environment-only options are excluded.
        _ => list
            .iter()
            .filter(|opt| opt["Type"] != "envvar")
            .map(|opt| GeneratorSuggestion::described(text(opt, "Key"), text(opt, "Description")))
            .collect(),
    })
}

/// `listTemplatesFiltered` (`azd.ts:112-146`).
pub(super) fn custom(id: &str, ctx: &GeneratorContext<'_>) -> Option<Vec<GeneratorSuggestion>> {
    if !has_custom(id) {
        return None;
    }
    let args = filtered_args(&ctx.tokens);
    let out = ctx.execute("azd", &args)?;
    Some(parse_templates(&out.stdout))
}

pub(super) fn filtered_args(tokens: &[String]) -> Vec<&str> {
    let mut args = vec!["template", "list", "--output", "json"];
    if let Some(pair) = tokens.windows(2).find(|w| w[0] == "-f" || w[0] == "--filter")
        && !pair[1].is_empty()
    {
        args.extend(["--filter", pair[1].as_str()]);
    }
    args
}

pub(super) fn parse_templates(stdout: &str) -> Vec<GeneratorSuggestion> {
    serde_json::from_str::<Vec<Value>>(stdout)
        .map(|list| templates(&list))
        .unwrap_or_default()
}

fn templates(list: &[Value]) -> Vec<GeneratorSuggestion> {
    list.iter()
        .map(|t| GeneratorSuggestion::described(text(t, "repositoryPath"), text(t, "name")))
        .collect()
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}
