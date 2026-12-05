mod frame;
mod host;
mod initdata;
mod rpc;
mod uri;

use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

fn abs(p: &Path) -> Result<PathBuf> {
    Ok(std::path::absolute(p)?)
}

#[tokio::main]
async fn main() -> Result<()> {
    let (mut code_oss, mut ext, mut node) = (None, None, PathBuf::from("node"));
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let v = args.next();
        match (a.as_str(), v) {
            ("--code-oss", Some(v)) => code_oss = Some(PathBuf::from(v)),
            ("--extension", Some(v)) => ext = Some(PathBuf::from(v)),
            ("--node", Some(v)) => node = PathBuf::from(v),
            _ => bail!("usage: spike-exthost --code-oss <dir> --extension <dir> [--node <exe>]"),
        }
    }
    let (Some(code_oss), Some(ext)) = (code_oss, ext) else { bail!("--code-oss and --extension are required") };
    let work = abs(Path::new(".cache/exthost-run"))?;
    let init_data = initdata::build(&abs(&ext)?, &work.join("storage"), &work.join("logs"))?;
    let _host = host::Host::start(host::HostConfig { node, code_oss: abs(&code_oss)?, init_data }).await?;
    Ok(())
}
