//! Request/reply RPC messages carried inside Regular frames.

use std::fmt;

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum MixedArg {
    String(Vec<u8>),
    Buffer(Vec<u8>),
    SerializedObjectWithBuffers { json: String, buffers: Vec<Vec<u8>> },
    Undefined,
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum Args {
    Json(String),
    Mixed(Vec<MixedArg>),
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum Message {
    Request {
        req: u32,
        rpc_id: u8,
        method: String,
        args: Args,
        cancellable: bool,
    },
    Acknowledged {
        req: u32,
    },
    Cancel {
        req: u32,
    },
    ReplyOkEmpty {
        req: u32,
    },
    ReplyOkBuffer {
        req: u32,
        data: Vec<u8>,
    },
    ReplyOkJson {
        req: u32,
        json: String,
    },
    ReplyOkJsonWithBuffers {
        req: u32,
        json: String,
        buffers: Vec<Vec<u8>>,
    },
    ReplyErrError {
        req: u32,
        json: String,
    },
    ReplyErrEmpty {
        req: u32,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum RpcError {
    Truncated,
    UnknownMessageType(u8),
    UnknownArgType(u8),
    InvalidUtf8(std::string::FromUtf8Error),
    TrailingBytes(usize),
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "truncated rpc message"),
            Self::UnknownMessageType(t) => write!(f, "unknown rpc message type {t}"),
            Self::UnknownArgType(t) => write!(f, "unknown mixed arg type {t}"),
            Self::InvalidUtf8(e) => write!(f, "invalid utf-8 in rpc message: {e}"),
            Self::TrailingBytes(n) => write!(f, "{n} trailing bytes in rpc message"),
        }
    }
}

impl std::error::Error for RpcError {}

impl From<std::string::FromUtf8Error> for RpcError {
    fn from(e: std::string::FromUtf8Error) -> Self {
        Self::InvalidUtf8(e)
    }
}

fn put_long(out: &mut Vec<u8>, b: &[u8]) {
    let len = u32::try_from(b.len()).expect("rpc field exceeds u32::MAX");
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(b);
}

fn put_mixed(out: &mut Vec<u8>, args: &[MixedArg]) {
    let count = u8::try_from(args.len()).expect("too many mixed args");
    out.push(count);
    for a in args {
        match a {
            MixedArg::String(b) => {
                out.push(1);
                put_long(out, b);
            }
            MixedArg::Buffer(b) => {
                out.push(2);
                put_long(out, b);
            }
            MixedArg::SerializedObjectWithBuffers { json, buffers } => {
                out.push(3);
                let n = u32::try_from(buffers.len()).expect("too many buffers");
                out.extend_from_slice(&n.to_be_bytes());
                put_long(out, json.as_bytes());
                for b in buffers {
                    put_long(out, b);
                }
            }
            MixedArg::Undefined => out.push(4),
        }
    }
}

pub fn encode(m: &Message) -> Vec<u8> {
    let mut out = Vec::new();
    let head = |out: &mut Vec<u8>, ty: u8, req: u32| {
        out.push(ty);
        out.extend_from_slice(&req.to_be_bytes());
    };
    match m {
        Message::Request { req, rpc_id, method, args, cancellable } => {
            let ty = match (args, cancellable) {
                (Args::Json(_), false) => 1,
                (Args::Json(_), true) => 2,
                (Args::Mixed(_), false) => 3,
                (Args::Mixed(_), true) => 4,
            };
            head(&mut out, ty, *req);
            out.push(*rpc_id);
            let method_len = u8::try_from(method.len()).expect("method name too long");
            out.push(method_len);
            out.extend_from_slice(method.as_bytes());
            match args {
                Args::Json(s) => put_long(&mut out, s.as_bytes()),
                Args::Mixed(a) => put_mixed(&mut out, a),
            }
        }
        Message::Acknowledged { req } => head(&mut out, 5, *req),
        Message::Cancel { req } => head(&mut out, 6, *req),
        Message::ReplyOkEmpty { req } => head(&mut out, 7, *req),
        Message::ReplyOkBuffer { req, data } => {
            head(&mut out, 8, *req);
            put_long(&mut out, data);
        }
        Message::ReplyOkJson { req, json } => {
            head(&mut out, 9, *req);
            put_long(&mut out, json.as_bytes());
        }
        Message::ReplyOkJsonWithBuffers { req, json, buffers } => {
            head(&mut out, 10, *req);
            let n = u32::try_from(buffers.len()).expect("too many buffers");
            out.extend_from_slice(&n.to_be_bytes());
            put_long(&mut out, json.as_bytes());
            for b in buffers {
                put_long(&mut out, b);
            }
        }
        Message::ReplyErrError { req, json } => {
            head(&mut out, 11, *req);
            put_long(&mut out, json.as_bytes());
        }
        Message::ReplyErrEmpty { req } => head(&mut out, 12, *req),
    }
    out
}

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], RpcError> {
        let end = self.pos.checked_add(n).filter(|e| *e <= self.b.len()).ok_or(RpcError::Truncated)?;
        let s = &self.b[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, RpcError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, RpcError> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn long(&mut self) -> Result<Vec<u8>, RpcError> {
        let n = self.u32()? as usize;
        Ok(self.take(n)?.to_vec())
    }

    fn long_str(&mut self) -> Result<String, RpcError> {
        Ok(String::from_utf8(self.long()?)?)
    }

    fn mixed(&mut self) -> Result<Vec<MixedArg>, RpcError> {
        let n = self.u8()?;
        let mut v = Vec::with_capacity(n as usize);
        for _ in 0..n {
            v.push(match self.u8()? {
                1 => MixedArg::String(self.long()?),
                2 => MixedArg::Buffer(self.long()?),
                3 => {
                    let count = self.u32()?;
                    let json = self.long_str()?;
                    let mut buffers = Vec::with_capacity(count as usize);
                    for _ in 0..count {
                        buffers.push(self.long()?);
                    }
                    MixedArg::SerializedObjectWithBuffers { json, buffers }
                }
                4 => MixedArg::Undefined,
                t => return Err(RpcError::UnknownArgType(t)),
            });
        }
        Ok(v)
    }
}

pub fn decode(b: &[u8]) -> Result<Message, RpcError> {
    let mut r = Reader { b, pos: 0 };
    let ty = r.u8()?;
    let req = r.u32()?;
    let msg = match ty {
        1..=4 => {
            let rpc_id = r.u8()?;
            let n = r.u8()? as usize;
            let method = String::from_utf8(r.take(n)?.to_vec())?;
            let args = if ty <= 2 { Args::Json(r.long_str()?) } else { Args::Mixed(r.mixed()?) };
            Message::Request { req, rpc_id, method, args, cancellable: ty.is_multiple_of(2) }
        }
        5 => Message::Acknowledged { req },
        6 => Message::Cancel { req },
        7 => Message::ReplyOkEmpty { req },
        8 => Message::ReplyOkBuffer { req, data: r.long()? },
        9 => Message::ReplyOkJson { req, json: r.long_str()? },
        10 => {
            let count = r.u32()?;
            let json = r.long_str()?;
            let mut buffers = Vec::with_capacity(count as usize);
            for _ in 0..count {
                buffers.push(r.long()?);
            }
            Message::ReplyOkJsonWithBuffers { req, json, buffers }
        }
        11 => Message::ReplyErrError { req, json: r.long_str()? },
        12 => Message::ReplyErrEmpty { req },
        t => return Err(RpcError::UnknownMessageType(t)),
    };
    if r.pos != b.len() {
        return Err(RpcError::TrailingBytes(b.len() - r.pos));
    }
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::fs;
    use std::path::Path;

    fn message_to_json(m: &Message) -> Value {
        match m {
            Message::Request { req, rpc_id, method, args, cancellable } => json!({
                "type": "Request",
                "req": req,
                "rpc_id": rpc_id,
                "method": method,
                "cancellable": cancellable,
                "args": match args {
                    Args::Json(s) => json!({ "kind": "Json", "json": s }),
                    Args::Mixed(items) => json!({
                        "kind": "Mixed",
                        "items": items.iter().map(|item| match item {
                            MixedArg::String(b) => json!({ "kind": "String", "bytes": b }),
                            MixedArg::Buffer(b) => json!({ "kind": "Buffer", "bytes": b }),
                            MixedArg::SerializedObjectWithBuffers { json, buffers } => json!({
                                "kind": "SerializedObjectWithBuffers",
                                "json": json,
                                "buffers": buffers,
                            }),
                            MixedArg::Undefined => json!({ "kind": "Undefined" }),
                        }).collect::<Vec<_>>(),
                    }),
                },
            }),
            Message::Acknowledged { req } => json!({ "type": "Acknowledged", "req": req }),
            Message::Cancel { req } => json!({ "type": "Cancel", "req": req }),
            Message::ReplyOkEmpty { req } => json!({ "type": "ReplyOkEmpty", "req": req }),
            Message::ReplyOkBuffer { req, data } => {
                json!({ "type": "ReplyOkBuffer", "req": req, "data": data })
            }
            Message::ReplyOkJson { req, json: s } => {
                json!({ "type": "ReplyOkJson", "req": req, "json": s })
            }
            Message::ReplyOkJsonWithBuffers { req, json: s, buffers } => json!({
                "type": "ReplyOkJsonWithBuffers",
                "req": req,
                "json": s,
                "buffers": buffers,
            }),
            Message::ReplyErrError { req, json: s } => {
                json!({ "type": "ReplyErrError", "req": req, "json": s })
            }
            Message::ReplyErrEmpty { req } => json!({ "type": "ReplyErrEmpty", "req": req }),
        }
    }

    #[test]
    fn golden_fixtures_decode() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
        let mut bins: Vec<_> = fs::read_dir(&dir)
            .expect("fixtures dir")
            .filter_map(|e| {
                let path = e.ok()?.path();
                (path.extension().and_then(|s| s.to_str()) == Some("bin")).then_some(path)
            })
            .collect();
        bins.sort();
        assert_eq!(bins.len(), 12, "expected one fixture per MessageType");

        for bin_path in bins {
            let json_path = bin_path.with_extension("json");
            let raw = fs::read(&bin_path).expect("read .bin");
            let expected: Value =
                serde_json::from_str(&fs::read_to_string(&json_path).expect("read .json"))
                    .expect("parse .json");
            let decoded = decode(&raw).unwrap_or_else(|e| panic!("{}: {e}", bin_path.display()));
            assert_eq!(
                message_to_json(&decoded),
                expected,
                "decoded mismatch for {}",
                bin_path.display()
            );
            assert_eq!(
                encode(&decoded),
                raw,
                "re-encode mismatch for {}",
                bin_path.display()
            );
        }
    }

    #[test]
    fn rejects_truncated_and_trailing_bytes() {
        assert_eq!(decode(&[]), Err(RpcError::Truncated));
        assert_eq!(decode(&[1, 0, 0]), Err(RpcError::Truncated));
        assert_eq!(decode(&[99, 0, 0, 0, 1]), Err(RpcError::UnknownMessageType(99)));
        assert_eq!(decode(&[5, 0, 0, 0, 1, 0]), Err(RpcError::TrailingBytes(1)));
    }
}
