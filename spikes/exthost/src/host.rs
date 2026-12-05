//! Renderer side of the ext host connection: spawn node, accept its pipe, speak the frame protocol.
use crate::frame::{encode, Decoder, Frame, FrameKind};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::process::{Child, Command};

const IDLE: Duration = Duration::from_secs(60);
const READY: u8 = 2;
const INITIALIZED: u8 = 1;
const TERMINATE: u8 = 3;

pub struct HostConfig {
    pub node: PathBuf,
    pub code_oss: PathBuf,
    pub init_data: serde_json::Value,
}

pub struct Host {
    pipe: NamedPipeServer,
    child: Child,
    decoder: Decoder,
    queue: VecDeque<Frame>,
    next_out_id: u32,
    last_in_id: u32,
    output: Arc<Mutex<VecDeque<String>>>,
}

fn capture(r: impl tokio::io::AsyncRead + Unpin + Send + 'static, tag: &'static str, out: Arc<Mutex<VecDeque<String>>>) {
    tokio::spawn(async move {
        let mut lines = BufReader::new(r).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            eprintln!("[exthost {tag}] {line}");
            let mut o = out.lock().unwrap();
            if o.len() >= 50 { o.pop_front(); }
            o.push_back(line);
        }
    });
}

impl Host {
    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    pub async fn start(cfg: HostConfig) -> Result<Host> {
        let t0 = std::time::Instant::now();
        let pipe_name = format!(r"\\.\pipe\edoctsur-exthost-{}", std::process::id());
        let pipe = ServerOptions::new().first_pipe_instance(true).create(&pipe_name).context("create named pipe")?;

        let entry = cfg.code_oss.join("out").join("bootstrap-fork.js");
        let mut child = Command::new(&cfg.node)
            .arg(entry)
            .arg("--type=extensionHost")
            .current_dir(&cfg.code_oss)
            .env("VSCODE_ESM_ENTRYPOINT", "vs/workbench/api/node/extensionHostProcess")
            .env("VSCODE_HANDLES_UNCAUGHT_ERRORS", "true")
            .env("VSCODE_EXTHOST_IPC_HOOK", &pipe_name)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("spawn node")?;
        let output = Arc::new(Mutex::new(VecDeque::new()));
        capture(child.stdout.take().unwrap(), "out", output.clone());
        capture(child.stderr.take().unwrap(), "err", output.clone());

        let mut host = Host { pipe, child, decoder: Decoder::default(), queue: VecDeque::new(), next_out_id: 0, last_in_id: 0, output };
        tokio::select! {
            r = host.pipe.connect() => r.context("accept ext host connection")?,
            s = host.child.wait() => return Err(failure(s.ok().and_then(|s| s.code()), &host.output, "ext host exited before connecting").await),
            _ = tokio::time::sleep(IDLE) => return Err(failure(None, &host.output, "timed out waiting for the ext host to connect").await),
        }

        let ready = host.recv().await?;
        if ready != [READY] { bail!("expected Ready [2], got {ready:?}"); }
        eprintln!("ready ({:?})", t0.elapsed());
        host.send(serde_json::to_vec(&cfg.init_data)?).await?;
        let init = host.recv().await?;
        if init != [INITIALIZED] { bail!("expected Initialized [1], got {init:?}"); }
        eprintln!("initialized ({:?})", t0.elapsed());
        Ok(host)
    }

    /// One Regular frame. Outgoing ids start at 1; ack = last Regular id seen.
    pub async fn send(&mut self, payload: Vec<u8>) -> Result<()> {
        self.next_out_id += 1;
        let f = Frame { kind: FrameKind::Regular, id: self.next_out_id, ack: self.last_in_id, data: payload };
        self.pipe.write_all(&encode(&f)).await.context("write to ext host")
    }

    /// Asks the ext host to exit.
    pub async fn terminate(&mut self) -> Result<()> {
        self.send(vec![TERMINATE]).await
    }

    /// The pipe closed: give the child a moment to exit so its code can be reported.
    async fn exit_failure(&mut self, what: &str) -> anyhow::Error {
        let code = tokio::time::timeout(Duration::from_secs(3), self.child.wait()).await.ok().and_then(|s| s.ok()).and_then(|s| s.code());
        failure(code, &self.output, what).await
    }

    /// Next Regular payload. Acks it; ignores keep-alives, acks and resume frames.
    pub async fn recv(&mut self) -> Result<Vec<u8>> {
        let deadline = tokio::time::Instant::now() + IDLE;
        loop {
            while let Some(f) = self.queue.pop_front() {
                match f.kind {
                    FrameKind::Regular => {
                        if f.id > self.last_in_id { self.last_in_id = f.id; }
                        let ack = Frame { kind: FrameKind::Ack, id: 0, ack: self.last_in_id, data: vec![] };
                        self.pipe.write_all(&encode(&ack)).await?;
                        return Ok(f.data);
                    }
                    FrameKind::Disconnect => bail!("ext host sent Disconnect"),
                    _ => {}
                }
            }
            let mut buf = vec![0u8; 64 * 1024];
            tokio::select! {
                n = self.pipe.read(&mut buf) => {
                    let n = n.context("read from ext host")?;
                    if n == 0 { return Err(self.exit_failure("ext host closed the pipe").await); }
                    self.queue.extend(self.decoder.push(&buf[..n])?);
                }
                s = self.child.wait() => return Err(failure(s.ok().and_then(|s| s.code()), &self.output, "ext host exited").await),
                _ = tokio::time::sleep_until(deadline) => return Err(failure(None, &self.output, "nothing received for 60 s").await),
            }
        }
    }
}

/// Error with the exit code (if the process ended) and the last output lines.
async fn failure(code: Option<i32>, output: &Mutex<VecDeque<String>>, what: &str) -> anyhow::Error {
    tokio::time::sleep(Duration::from_millis(200)).await; // let the capture tasks drain
    let tail = output.lock().unwrap().iter().cloned().collect::<Vec<_>>().join("\n");
    let code = code.map_or("no exit code".to_string(), |c| format!("exit code {c} (55 = version mismatch, 81 = unexpected error)"));
    anyhow!("{what}: {code}\n--- last output ---\n{tail}")
}
