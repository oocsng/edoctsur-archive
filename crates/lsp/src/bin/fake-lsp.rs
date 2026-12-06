use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::PathBuf;

use edoctsur_lsp::transport::{read_message, write_message};
use serde_json::{Value, json};

fn log_msg(log: &mut BufWriter<File>, msg: &Value) {
    let _ = serde_json::to_writer(&mut *log, msg);
    let _ = writeln!(log);
    let _ = log.flush();
}

fn main() -> anyhow::Result<()> {
    let script_path = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("usage: fake-lsp <script.json>"))?,
    );
    let script_text = std::fs::read_to_string(&script_path)?;
    let steps: Vec<Value> = serde_json::from_str(&script_text)?;

    let mut log_path = script_path.into_os_string();
    log_path.push(".log");
    let log_file = File::create(&log_path)?;
    let mut log = BufWriter::new(log_file);

    let stdin = io::stdin();
    let stdout = io::stdout();
    let stderr = io::stderr();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    let mut err_writer = stderr.lock();

    let mut last_id: Option<Value> = None;

    for step in steps {
        if let Some(method) = step.get("expect").and_then(|v| v.as_str()) {
            loop {
                match read_message(&mut reader) {
                    Ok(Some(msg)) => {
                        log_msg(&mut log, &msg);
                        if msg.get("method").and_then(|v| v.as_str()) == Some(method) {
                            if let Some(id) = msg.get("id") {
                                last_id = Some(id.clone());
                            }
                            break;
                        }
                    }
                    Ok(None) | Err(_) => return Ok(()),
                }
            }
        } else if let Some(result) = step.get("reply") {
            if let Some(id) = last_id.take() {
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": result,
                });
                if write_message(&mut writer, &resp).is_err() {
                    return Ok(());
                }
            }
        } else if let Some(err) = step.get("reply_error") {
            if let Some(id) = last_id.take() {
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": err,
                });
                if write_message(&mut writer, &resp).is_err() {
                    return Ok(());
                }
            }
        } else if let Some(msg) = step.get("send") {
            if write_message(&mut writer, msg).is_err() {
                return Ok(());
            }
        } else if let Some(line) = step.get("stderr").and_then(|v| v.as_str()) {
            let _ = writeln!(err_writer, "{line}");
            let _ = err_writer.flush();
        } else if let Some(code) = step.get("exit").and_then(|v| v.as_i64()) {
            let _ = log.flush();
            let _ = writer.flush();
            let _ = err_writer.flush();
            std::process::exit(code as i32);
        }
    }

    // Drain any remaining client messages until EOF so all sent messages are logged.
    while let Ok(Some(msg)) = read_message(&mut reader) {
        log_msg(&mut log, &msg);
    }
    Ok(())
}
