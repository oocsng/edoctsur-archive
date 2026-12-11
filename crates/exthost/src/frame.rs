//! Wire framing for Code-OSS's persistent IPC protocol: 13-byte header + payload.

use std::fmt;

pub const HEADER_LEN: usize = 13;
pub const MAX_FRAME: u32 = 64 * 1024 * 1024;

#[repr(u8)]
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum FrameKind {
    Regular = 1,
    Control = 2,
    Ack = 3,
    Disconnect = 5,
    ReplayRequest = 6,
    Pause = 7,
    Resume = 8,
    KeepAlive = 9,
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Frame {
    pub kind: FrameKind,
    pub id: u32,
    pub ack: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum FrameError {
    UnknownKind(u8),
    TooLarge(u32),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKind(k) => write!(f, "unknown frame kind {k}"),
            Self::TooLarge(len) => write!(f, "frame length {len} exceeds maximum {MAX_FRAME}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl FrameKind {
    fn from_u8(b: u8) -> Result<Self, FrameError> {
        match b {
            1 => Ok(Self::Regular),
            2 => Ok(Self::Control),
            3 => Ok(Self::Ack),
            5 => Ok(Self::Disconnect),
            6 => Ok(Self::ReplayRequest),
            7 => Ok(Self::Pause),
            8 => Ok(Self::Resume),
            9 => Ok(Self::KeepAlive),
            other => Err(FrameError::UnknownKind(other)),
        }
    }
}

pub fn encode_frame(f: &Frame) -> Vec<u8> {
    let len = u32::try_from(f.data.len()).expect("frame payload exceeds u32::MAX");
    let mut out = Vec::with_capacity(HEADER_LEN + f.data.len());
    out.push(f.kind as u8);
    out.extend_from_slice(&f.id.to_be_bytes());
    out.extend_from_slice(&f.ack.to_be_bytes());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&f.data);
    out
}

/// Reassembles frames from arbitrary read chunks.
#[derive(Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Frame>, FrameError> {
        self.buf.extend_from_slice(bytes);
        let mut frames = Vec::new();
        let mut pos = 0;
        while self.buf.len() - pos >= HEADER_LEN {
            let h = &self.buf[pos..pos + HEADER_LEN];
            let kind = match FrameKind::from_u8(h[0]) {
                Ok(k) => k,
                Err(e) => {
                    self.buf.clear();
                    return Err(e);
                }
            };
            let id = u32::from_be_bytes(h[1..5].try_into().unwrap());
            let ack = u32::from_be_bytes(h[5..9].try_into().unwrap());
            let len = u32::from_be_bytes(h[9..13].try_into().unwrap());
            if len > MAX_FRAME {
                self.buf.clear();
                return Err(FrameError::TooLarge(len));
            }
            let len = len as usize;
            if self.buf.len() - pos - HEADER_LEN < len {
                break;
            }
            let start = pos + HEADER_LEN;
            frames.push(Frame { kind, id, ack, data: self.buf[start..start + len].to_vec() });
            pos = start + len;
        }
        self.buf.drain(..pos);
        Ok(frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_split_across_pushes() {
        let f = Frame { kind: FrameKind::Regular, id: 7, ack: 3, data: b"hi".to_vec() };
        let bytes = encode_frame(&f);
        let mut d = FrameDecoder::new();
        for b in &bytes[..bytes.len() - 1] {
            assert!(d.push(std::slice::from_ref(b)).unwrap().is_empty());
        }
        assert_eq!(d.push(&bytes[bytes.len() - 1..]).unwrap(), vec![f]);
    }

    #[test]
    fn three_frames_in_one_push() {
        let a = Frame { kind: FrameKind::Regular, id: 1, ack: 0, data: b"one".to_vec() };
        let b = Frame { kind: FrameKind::Ack, id: 0, ack: 1, data: vec![] };
        let c = Frame { kind: FrameKind::KeepAlive, id: 0, ack: 1, data: vec![] };
        let mut bytes = encode_frame(&a);
        bytes.extend(encode_frame(&b));
        bytes.extend(encode_frame(&c));
        let mut d = FrameDecoder::new();
        assert_eq!(d.push(&bytes).unwrap(), vec![a, b, c]);
    }

    #[test]
    fn oversized_frame_is_an_error() {
        let mut header = Vec::with_capacity(HEADER_LEN);
        header.push(FrameKind::Regular as u8);
        header.extend_from_slice(&1u32.to_be_bytes());
        header.extend_from_slice(&0u32.to_be_bytes());
        header.extend_from_slice(&(MAX_FRAME + 1).to_be_bytes());
        let mut d = FrameDecoder::new();
        assert_eq!(d.push(&header), Err(FrameError::TooLarge(MAX_FRAME + 1)));
    }

    #[test]
    fn rejects_unknown_kind() {
        let mut d = FrameDecoder::new();
        assert_eq!(
            d.push(&[4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            Err(FrameError::UnknownKind(4))
        );
    }
}
