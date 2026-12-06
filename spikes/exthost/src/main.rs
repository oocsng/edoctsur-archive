mod frame;
mod host;
mod initdata;
mod rpc;
mod uri;

use anyhow::{bail, Context, Result};
use rpc::{Args, RpcMessage};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const IDS: &str = include_str!("../rpc-ids.json");
const WAIT: Duration = Duration::from_secs(60);

fn abs(p: &Path) -> Result<PathBuf> {
    Ok(std::path::absolute(p)?)
}

/// First `n` chars (not bytes: args hold Vietnamese and emoji).
fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn range(l1: u32, c1: u32, l2: u32, c2: u32) -> Value {
    json!({ "startLineNumber": l1, "startColumn": c1, "endLineNumber": l2, "endColumn": c2 })
}

fn empty_model() -> Value {
    json!({ "contents": {}, "keys": [], "overrides": [] })
}

/// True when a decoration call carries a range that starts on 1-based `line`.
fn decorates_line(method: &str, args: &[Value], line: u64) -> bool {
    let Some(ranges) = args.get(2) else { return false };
    match method {
        // [id, key, [{ range: {startLineNumber, ...}, ... }]]
        "$trySetDecorations" => ranges
            .as_array()
            .is_some_and(|a| a.iter().any(|d| d["range"]["startLineNumber"].as_u64() == Some(line))),
        // [id, key, [startLine, startCol, endLine, endCol, ...]]
        "$trySetDecorationsFast" => ranges
            .as_array()
            .is_some_and(|a| a.chunks(4).any(|r| r.first().and_then(Value::as_u64) == Some(line))),
        _ => false,
    }
}

/// The few main-thread calls whose result the ext host reads during startup.
fn reply_value(method: &str) -> Option<Value> {
    match method {
        "MainThreadWindow.$getInitialState" => Some(json!({ "isFocused": true, "isActive": true })),
        "MainThreadChatSkills.$getTools" => Some(json!([])),
        _ => None,
    }
}

struct Driver {
    host: host::Host,
    next_req: u32,
    ext_ids: HashMap<String, u8>,
    main_names: HashMap<u8, String>,
}

impl Driver {
    fn new(host: host::Host) -> Result<Self> {
        let ids: Value = serde_json::from_str(IDS)?;
        let table = |k: &str| ids[k].as_object().cloned().unwrap_or_default();
        Ok(Driver {
            host,
            next_req: 0,
            ext_ids: table("extHost").into_iter().map(|(k, v)| (k, v.as_u64().unwrap() as u8)).collect(),
            main_names: table("main").into_iter().map(|(k, v)| (v.as_u64().unwrap() as u8, k)).collect(),
        })
    }

    /// Sends a JSON-args request to an ext host actor; the reply is read (and logged) by the pump.
    async fn call(&mut self, actor: &str, method: &str, args: Value) -> Result<()> {
        let rpc_id = *self.ext_ids.get(actor).with_context(|| format!("unknown actor {actor}"))?;
        self.next_req += 1;
        let msg = RpcMessage::Request { req: self.next_req, rpc_id, method: method.into(), args: Args::Json(args.to_string()), cancellable: false };
        eprintln!("-> {actor}.{method}");
        self.host.send(rpc::encode(&msg)).await
    }

    async fn drive(&mut self, doc_uri: Value, ext_events: Vec<String>) -> Result<()> {
        self.call("ExtHostWorkspace", "$initializeWorkspace", json!([null, true])).await?;
        let cfg = json!({
            "defaults": empty_model(), "policy": empty_model(), "application": empty_model(),
            "userLocal": empty_model(), "userRemote": empty_model(), "workspace": empty_model(),
            "folders": [], "configurationScopes": [],
        });
        self.call("ExtHostConfiguration", "$initializeConfiguration", json!([cfg])).await?;
        let delta = json!({
            "addedDocuments": [{
                "uri": doc_uri, "versionId": 1, "EOL": "\n", "languageId": "rust",
                "lines": ["fn main() {", "    fn tiếng_việt() {}", "}"], "isDirty": false, "encoding": "utf8",
            }],
            "addedEditors": [{
                "id": "e1", "documentUri": doc_uri,
                "options": { "tabSize": 4, "indentSize": 4, "originalIndentSize": 4, "insertSpaces": true, "cursorStyle": 1, "lineNumbers": 1 },
                "selections": [{ "selectionStartLineNumber": 1, "selectionStartColumn": 1, "positionLineNumber": 1, "positionColumn": 1 }],
                "visibleRanges": [range(1, 1, 3, 1)],
                "editorPosition": 1,
            }],
            "newActiveEditor": "e1",
        });
        self.call("ExtHostDocumentsAndEditors", "$acceptDocumentsAndEditorsDelta", json!([delta])).await?;
        for ev in std::iter::once("*".to_string()).chain(ext_events) {
            self.call("ExtHostExtensionService", "$activateByEvent", json!([ev, 0])).await?;
        }
        Ok(())
    }

    /// Reads ext host messages until a decoration lands on line 2. Returns every method seen.
    async fn pump(&mut self, seen: &mut Vec<String>) -> Result<()> {
        let capture = abs(Path::new(".cache/rpc-capture"))?;
        let _ = std::fs::remove_dir_all(&capture);
        std::fs::create_dir_all(&capture)?;
        let mut n = 0;
        loop {
            let payload = self.host.recv().await?;
            std::fs::write(capture.join(format!("{n}.bin")), &payload)?;
            n += 1;
            match rpc::decode(&payload)? {
                RpcMessage::Request { req, rpc_id, method, args, .. } => {
                    let name = self.main_names.get(&rpc_id).cloned().unwrap_or_else(|| format!("#{rpc_id}"));
                    let full = format!("{name}.{method}");
                    let preview = if let Args::Json(s) = &args { head(s, 240) } else { String::new() };
                    eprintln!("<- {full} {preview}");
                    seen.push(full.clone());
                    // Every call gets an ack then an empty OK reply; spike implements no services.
                    self.host.send(rpc::encode(&RpcMessage::Acknowledged { req })).await?;
                    let reply = match reply_value(&full) {
                        Some(v) => RpcMessage::ReplyOkJson { req, json: v.to_string() },
                        None => RpcMessage::ReplyOkEmpty { req },
                    };
                    self.host.send(rpc::encode(&reply)).await?;
                    if full.ends_with("$onExtensionActivationError") {
                        bail!("extension activation failed: {preview}");
                    }
                    if let Args::Json(s) = args {
                        let args: Vec<Value> = serde_json::from_str(&s)?;
                        if decorates_line(&method, &args, 2) {
                            eprintln!("   decoration on the indented line: {}", head(&s, 300));
                            return Ok(());
                        }
                    }
                }
                other => eprintln!("<- {other:?}"),
            }
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let (mut code_oss, mut ext, mut node, mut hold) = (None, None, PathBuf::from("node"), 0u64);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let v = args.next();
        match (a.as_str(), v) {
            ("--code-oss", Some(v)) => code_oss = Some(PathBuf::from(v)),
            ("--extension", Some(v)) => ext = Some(PathBuf::from(v)),
            ("--node", Some(v)) => node = PathBuf::from(v),
            ("--hold-secs", Some(v)) => hold = v.parse()?, // keep the host alive after success, to measure it
            _ => bail!("usage: spike-exthost --code-oss <dir> --extension <dir> [--node <exe>] [--hold-secs <n>]"),
        }
    }
    let (Some(code_oss), Some(ext)) = (code_oss, ext) else { bail!("--code-oss and --extension are required") };
    let ext = abs(&ext)?;
    let work = abs(Path::new(".cache/exthost-run"))?;
    let init_data = initdata::build(&ext, &work.join("storage"), &work.join("logs"))?;
    let events: Vec<String> = serde_json::from_slice::<Value>(&std::fs::read(ext.join("package.json"))?)?["activationEvents"]
        .as_array()
        .map(|a| a.iter().filter_map(|e| e.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();

    let t0 = Instant::now();
    let host = host::Host::start(host::HostConfig { node, code_oss: abs(&code_oss)?, init_data }).await?;
    let mut d = Driver::new(host)?;
    d.drive(uri::file_uri(&work.join("sample.rs")), events).await?;

    let mut seen = Vec::new();
    match tokio::time::timeout(WAIT, d.pump(&mut seen)).await {
        Ok(Ok(())) => {
            eprintln!("spike passed ({:?} from spawn)", t0.elapsed());
            if hold > 0 {
                eprintln!("holding {hold}s, node pid {:?}", d.host.pid());
                tokio::time::sleep(Duration::from_secs(hold)).await;
            }
            d.host.terminate().await?;
            tokio::time::sleep(Duration::from_millis(300)).await;
            Ok(())
        }
        Ok(Err(e)) => {
            eprintln!("methods seen: {seen:#?}");
            Err(e)
        }
        Err(_) => {
            eprintln!("no decoration after 60 s; methods seen:\n{}", seen.join("\n"));
            std::process::exit(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_cuts_on_char_boundaries() {
        assert_eq!(head("tiếng 🦀 việt", 7), "tiếng 🦀");
        assert_eq!(head("ab", 9), "ab");
    }

    #[test]
    fn detects_decoration_on_line_2() {
        let full = vec![json!("e1"), json!("k"), json!([{ "range": range(2, 1, 2, 5) }])];
        assert!(decorates_line("$trySetDecorations", &full, 2));
        assert!(!decorates_line("$trySetDecorations", &full, 3));
        let fast = vec![json!("e1"), json!("k"), json!([1, 1, 1, 2, 2, 1, 2, 5])];
        assert!(decorates_line("$trySetDecorationsFast", &fast, 2));
        assert!(!decorates_line("$trySetDecorationsFast", &fast, 3));
        assert!(!decorates_line("$other", &full, 2));
    }
}
