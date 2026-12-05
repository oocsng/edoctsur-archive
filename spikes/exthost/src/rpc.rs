//! Request/reply messages carried inside Regular frames (the ext host's RPC layer).
use anyhow::{bail, Result};

#[derive(Debug, PartialEq, Clone)]
pub enum MixedArg {
    String(Vec<u8>),
    Buffer(Vec<u8>),
    SerializedWithBuffers { json: Vec<u8>, buffers: Vec<Vec<u8>> },
    Undefined,
}

#[derive(Debug, PartialEq, Clone)]
pub enum Args {
    Json(String),
    Mixed(Vec<MixedArg>),
}

#[derive(Debug, PartialEq, Clone)]
pub enum RpcMessage {
    Request { req: u32, rpc_id: u8, method: String, args: Args, cancellable: bool },
    Acknowledged { req: u32 },
    Cancel { req: u32 },
    ReplyOkEmpty { req: u32 },
    ReplyOkBuffer { req: u32, data: Vec<u8> },
    ReplyOkJson { req: u32, json: String },
    ReplyOkJsonWithBuffers { req: u32, json: String, buffers: Vec<Vec<u8>> },
    ReplyErrError { req: u32, json: String },
    ReplyErrEmpty { req: u32 },
}

fn put_long(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(&(b.len() as u32).to_be_bytes());
    out.extend_from_slice(b);
}

fn put_mixed(out: &mut Vec<u8>, args: &[MixedArg]) {
    assert!(args.len() <= 255, "too many mixed args");
    out.push(args.len() as u8);
    for a in args {
        match a {
            MixedArg::String(b) => { out.push(1); put_long(out, b); }
            MixedArg::Buffer(b) => { out.push(2); put_long(out, b); }
            MixedArg::SerializedWithBuffers { json, buffers } => {
                out.push(3);
                out.extend_from_slice(&(buffers.len() as u32).to_be_bytes());
                put_long(out, json);
                for b in buffers { put_long(out, b); }
            }
            MixedArg::Undefined => out.push(4),
        }
    }
}

pub fn encode(msg: &RpcMessage) -> Vec<u8> {
    let mut out = Vec::new();
    let head = |out: &mut Vec<u8>, ty: u8, req: u32| {
        out.push(ty);
        out.extend_from_slice(&req.to_be_bytes());
    };
    match msg {
        RpcMessage::Request { req, rpc_id, method, args, cancellable } => {
            let ty = match (args, cancellable) {
                (Args::Json(_), false) => 1,
                (Args::Json(_), true) => 2,
                (Args::Mixed(_), false) => 3,
                (Args::Mixed(_), true) => 4,
            };
            head(&mut out, ty, *req);
            out.push(*rpc_id);
            assert!(method.len() <= 255, "method name too long");
            out.push(method.len() as u8);
            out.extend_from_slice(method.as_bytes());
            match args {
                Args::Json(s) => put_long(&mut out, s.as_bytes()),
                Args::Mixed(a) => put_mixed(&mut out, a),
            }
        }
        RpcMessage::Acknowledged { req } => head(&mut out, 5, *req),
        RpcMessage::Cancel { req } => head(&mut out, 6, *req),
        RpcMessage::ReplyOkEmpty { req } => head(&mut out, 7, *req),
        RpcMessage::ReplyOkBuffer { req, data } => { head(&mut out, 8, *req); put_long(&mut out, data); }
        RpcMessage::ReplyOkJson { req, json } => { head(&mut out, 9, *req); put_long(&mut out, json.as_bytes()); }
        RpcMessage::ReplyOkJsonWithBuffers { req, json, buffers } => {
            head(&mut out, 10, *req);
            out.extend_from_slice(&(buffers.len() as u32).to_be_bytes());
            put_long(&mut out, json.as_bytes());
            for b in buffers { put_long(&mut out, b); }
        }
        RpcMessage::ReplyErrError { req, json } => { head(&mut out, 11, *req); put_long(&mut out, json.as_bytes()); }
        RpcMessage::ReplyErrEmpty { req } => head(&mut out, 12, *req),
    }
    out
}

/// Bounds-checked reader over a message body.
struct Reader<'a> { b: &'a [u8], pos: usize }

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).filter(|e| *e <= self.b.len());
        let Some(end) = end else { bail!("truncated rpc message") };
        let s = &self.b[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> { Ok(self.take(1)?[0]) }
    fn u32(&mut self) -> Result<u32> { Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap())) }
    fn long(&mut self) -> Result<Vec<u8>> {
        let n = self.u32()? as usize;
        Ok(self.take(n)?.to_vec())
    }
    fn long_str(&mut self) -> Result<String> { Ok(String::from_utf8(self.long()?)?) }
    fn mixed(&mut self) -> Result<Vec<MixedArg>> {
        let n = self.u8()?;
        let mut v = Vec::new();
        for _ in 0..n {
            v.push(match self.u8()? {
                1 => MixedArg::String(self.long()?),
                2 => MixedArg::Buffer(self.long()?),
                3 => {
                    let count = self.u32()?;
                    let json = self.long()?;
                    let mut buffers = Vec::new();
                    for _ in 0..count { buffers.push(self.long()?); }
                    MixedArg::SerializedWithBuffers { json, buffers }
                }
                4 => MixedArg::Undefined,
                t => bail!("unknown mixed arg type {t}"),
            });
        }
        Ok(v)
    }
}

pub fn decode(bytes: &[u8]) -> Result<RpcMessage> {
    let mut r = Reader { b: bytes, pos: 0 };
    let ty = r.u8()?;
    let req = r.u32()?;
    let msg = match ty {
        1..=4 => {
            let rpc_id = r.u8()?;
            let n = r.u8()? as usize;
            let method = String::from_utf8(r.take(n)?.to_vec())?;
            let args = if ty <= 2 { Args::Json(r.long_str()?) } else { Args::Mixed(r.mixed()?) };
            RpcMessage::Request { req, rpc_id, method, args, cancellable: ty % 2 == 0 }
        }
        5 => RpcMessage::Acknowledged { req },
        6 => RpcMessage::Cancel { req },
        7 => RpcMessage::ReplyOkEmpty { req },
        8 => RpcMessage::ReplyOkBuffer { req, data: r.long()? },
        9 => RpcMessage::ReplyOkJson { req, json: r.long_str()? },
        10 => {
            let count = r.u32()?;
            let json = r.long_str()?;
            let mut buffers = Vec::new();
            for _ in 0..count { buffers.push(r.long()?); }
            RpcMessage::ReplyOkJsonWithBuffers { req, json, buffers }
        }
        11 => RpcMessage::ReplyErrError { req, json: r.long_str()? },
        12 => RpcMessage::ReplyErrEmpty { req },
        t => bail!("unknown rpc message type {t}"),
    };
    if r.pos != bytes.len() { bail!("trailing bytes in rpc message"); }
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_json_request_exactly() {
        let m = RpcMessage::Request { req: 1, rpc_id: 5, method: "$x".into(), args: Args::Json("[1]".into()), cancellable: false };
        assert_eq!(encode(&m), vec![1, 0, 0, 0, 1, 5, 2, b'$', b'x', 0, 0, 0, 3, b'[', b'1', b']']);
    }

    #[test]
    fn cancellable_request_uses_type_2() {
        let m = RpcMessage::Request { req: 1, rpc_id: 5, method: "$x".into(), args: Args::Json("[]".into()), cancellable: true };
        assert_eq!(encode(&m)[0], 2);
    }

    fn every_variant() -> Vec<RpcMessage> {
        let mixed = Args::Mixed(vec![
            MixedArg::String(b"[1,2]".to_vec()),
            MixedArg::Buffer(vec![1, 2, 3]),
            MixedArg::SerializedWithBuffers { json: b"{\"a\":1}".to_vec(), buffers: vec![vec![9], vec![]] },
            MixedArg::Undefined,
        ]);
        vec![
            RpcMessage::Request { req: 1, rpc_id: 2, method: "$a".into(), args: Args::Json("[]".into()), cancellable: false },
            RpcMessage::Request { req: 2, rpc_id: 2, method: "$a".into(), args: Args::Json("[]".into()), cancellable: true },
            RpcMessage::Request { req: 3, rpc_id: 7, method: "$b".into(), args: mixed.clone(), cancellable: false },
            RpcMessage::Request { req: 4, rpc_id: 7, method: "$b".into(), args: mixed, cancellable: true },
            RpcMessage::Acknowledged { req: 5 },
            RpcMessage::Cancel { req: 6 },
            RpcMessage::ReplyOkEmpty { req: 7 },
            RpcMessage::ReplyOkBuffer { req: 8, data: vec![4, 5, 6] },
            RpcMessage::ReplyOkJson { req: 9, json: "{\"ok\":true}".into() },
            RpcMessage::ReplyOkJsonWithBuffers { req: 10, json: "[]".into(), buffers: vec![vec![1], vec![2, 3]] },
            RpcMessage::ReplyErrError { req: 11, json: "{\"message\":\"x\"}".into() },
            RpcMessage::ReplyErrEmpty { req: 12 },
        ]
    }

    #[test]
    fn round_trips_every_variant() {
        for m in every_variant() {
            assert_eq!(decode(&encode(&m)).unwrap(), m);
        }
    }

    #[test]
    fn round_trips_non_ascii_and_large_json() {
        for json in ["[\"Tiếng Việt 🦀\"]".to_string(), format!("[\"{}\"]", "x".repeat(1 << 20))] {
            let m = RpcMessage::Request { req: 1, rpc_id: 1, method: "$m".into(), args: Args::Json(json.clone()), cancellable: false };
            assert_eq!(decode(&encode(&m)).unwrap(), m);
            let r = RpcMessage::ReplyOkJson { req: 2, json };
            assert_eq!(decode(&encode(&r)).unwrap(), r);
        }
    }

    #[test]
    fn rejects_truncated_message() {
        for m in every_variant() {
            let bytes = encode(&m);
            if bytes.len() > 5 {
                assert!(decode(&bytes[..bytes.len() - 1]).is_err(), "{m:?}");
            }
        }
        assert!(decode(&[]).is_err());
        assert!(decode(&[1, 0, 0]).is_err());
    }
}
