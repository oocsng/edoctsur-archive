//! Variable substitution for tasks (`${workspaceFolder}`, `${file}`, `${env:...}`, `${input:...}`, etc.).
//! Ported from Code-OSS `src/vs/workbench/services/configurationResolver/common/variableResolver.ts`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct VariableContext {
    pub workspace_folder: Option<PathBuf>,
    pub active_file: Option<PathBuf>,
    pub line_number: Option<u32>,
    pub selected_text: Option<String>,
    pub default_build_task: Option<String>,
    pub cwd: Option<PathBuf>,
    pub env_override: Option<HashMap<String, String>>,
    pub config: HashMap<String, String>,
    pub inputs: HashMap<String, String>,
}

/// Returns the distinct `${input:<id>}` IDs referenced in `text`, in order of first appearance.
pub fn collect_input_ids(text: &str, out: &mut Vec<String>) {
    let mut rest = text;
    while let Some(start) = rest.find("${input:") {
        let after = &rest[start + "${input:".len()..];
        let Some(end) = after.find('}') else { break };
        let id = &after[..end];
        if !id.is_empty() && !out.iter().any(|x| x == id) {
            out.push(id.to_string());
        }
        rest = &after[end + 1..];
    }
}

/// Substitutes VS Code variables in `input` (`variableResolver.ts:120-260`).
pub fn substitute_variables(input: &str, ctx: &VariableContext) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let expr = &after[..end];
        if let Some(val) = resolve_var(expr, ctx) {
            out.push_str(&val);
        } else {
            // Preserve unknown variables verbatim, as VS Code does.
            out.push_str("${");
            out.push_str(expr);
            out.push('}');
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn resolve_var(expr: &str, ctx: &VariableContext) -> Option<String> {
    if let Some(name) = expr.strip_prefix("env:") {
        if let Some(map) = &ctx.env_override {
            return Some(map.get(name).cloned().unwrap_or_default());
        }
        return Some(std::env::var(name).unwrap_or_default());
    }
    if let Some(name) = expr.strip_prefix("config:") {
        return ctx.config.get(name).cloned();
    }
    if let Some(id) = expr.strip_prefix("input:") {
        return ctx.inputs.get(id).cloned();
    }

    let ws = ctx.workspace_folder.as_deref();
    let file = ctx.active_file.as_deref();

    match expr {
        "workspaceFolder" | "workspaceRoot" => ws.map(path_str),
        "workspaceFolderBasename" | "workspaceRootFolderName" => {
            ws.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned())
        }
        "file" => file.map(path_str),
        "fileWorkspaceFolder" => ws.map(path_str),
        "relativeFile" => match (file, ws) {
            (Some(f), Some(w)) => Some(f.strip_prefix(w).map(path_str).unwrap_or_else(|_| path_str(f))),
            (Some(f), None) => Some(path_str(f)),
            _ => None,
        },
        "relativeFileDirname" => match (file.and_then(Path::parent), ws) {
            (Some(p), Some(w)) => Some(p.strip_prefix(w).map(path_str).unwrap_or_else(|_| path_str(p))),
            (Some(p), None) => Some(path_str(p)),
            _ => None,
        },
        "fileBasename" => file.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()),
        "fileBasenameNoExtension" => file.and_then(Path::file_stem).map(|n| n.to_string_lossy().into_owned()),
        "fileDirname" => file.and_then(Path::parent).map(path_str),
        "fileDirnameBasename" => file
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned()),
        "fileExtname" => file
            .and_then(Path::extension)
            .map(|e| format!(".{}", e.to_string_lossy())),
        "cwd" => ctx
            .cwd
            .as_deref()
            .or(ws)
            .map(path_str)
            .or_else(|| std::env::current_dir().ok().map(|p| path_str(&p))),
        "lineNumber" => ctx.line_number.map(|n| n.to_string()),
        "selectedText" => ctx.selected_text.clone(),
        "execPath" => std::env::current_exe().ok().map(|p| path_str(&p)),
        "defaultBuildTask" => ctx.default_build_task.clone(),
        "pathSeparator" | "/" => Some(std::path::MAIN_SEPARATOR.to_string()),
        _ => None,
    }
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}
