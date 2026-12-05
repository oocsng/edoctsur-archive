//! Wire format of the ext host's persistent protocol: 13-byte header then payload.
use anyhow::{bail, Result};

pub const HEADER_LEN: usize = 13;

#[repr(u8)]
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum FrameKind {
    None = 0,
    Regular = 1,
    Control = 2,
    Ack = 3,
    Disconnect = 5,
    ReplayRequest = 6,
    Pause = 7,
    Resume = 8,
    KeepAlive = 9,
}

impl FrameKind {
    fn from_u8(b: u8) -> Result<Self> {
        Ok(match b {
            0 => Self::None,
            1 => Self::Regular,
            2 => Self::Control,
            3 => Self::Ack,
            5 => Self::Disconnect,
            6 => Self::ReplayRequest,
            7 => Self::Pause,
            8 => Self::Resume,
            9 => Self::KeepAlive,
            other => bail!("unknown frame kind {other}"),
        })
    }
}

#[derive(Debug, PartialEq, Clone)]
pub struct Frame {
    pub kind: FrameKind,
    pub id: u32,
    pub ack: u32,
    pub data: Vec<u8>,
}

pub fn encode(frame: &Frame) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + frame.data.len());
    out.push(frame.kind as u8);
    out.extend_from_slice(&frame.id.to_be_bytes());
    out.extend_from_slice(&frame.ack.to_be_bytes());
    out.extend_from_slice(&(frame.data.len() as u32).to_be_bytes());
    out.extend_from_slice(&frame.data);
    out
}

/// Reassembles frames from arbitrary read chunks.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Frame>> {
        self.buf.extend_from_slice(bytes);
        let mut frames = Vec::new();
        let mut pos = 0;
        while self.buf.len() - pos >= HEADER_LEN {
            let h = &self.buf[pos..pos + HEADER_LEN];
            let kind = FrameKind::from_u8(h[0])?;
            let id = u32::from_be_bytes(h[1..5].try_into().unwrap());
            let ack = u32::from_be_bytes(h[5..9].try_into().unwrap());
            let len = u32::from_be_bytes(h[9..13].try_into().unwrap()) as usize;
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
    fn encodes_header_big_endian() {
        let f = Frame { kind: FrameKind::Regular, id: 7, ack: 3, data: b"hi".to_vec() };
        assert_eq!(encode(&f), vec![1, 0, 0, 0, 7, 0, 0, 0, 3, 0, 0, 0, 2, b'h', b'i']);
    }

    #[test]
    fn decodes_header_split_across_pushes() {
        let bytes = encode(&Frame { kind: FrameKind::Ack, id: 0, ack: 9, data: vec![] });
        let mut d = Decoder::default();
        assert!(d.push(&bytes[..5]).unwrap().is_empty());
        assert_eq!(
            d.push(&bytes[5..]).unwrap(),
            vec![Frame { kind: FrameKind::Ack, id: 0, ack: 9, data: vec![] }]
        );
    }

    #[test]
    fn decodes_two_frames_in_one_push() {
        let a = Frame { kind: FrameKind::Regular, id: 1, ack: 0, data: b"one".to_vec() };
        let b = Frame { kind: FrameKind::KeepAlive, id: 0, ack: 1, data: vec![] };
        let mut bytes = encode(&a);
        bytes.extend(encode(&b));
        let mut d = Decoder::default();
        assert_eq!(d.push(&bytes).unwrap(), vec![a, b]);
    }

    #[test]
    fn rejects_unknown_kind() {
        let mut d = Decoder::default();
        assert!(d.push(&[4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_err());
    }

    #[test]
    fn round_trips_one_mebibyte() {
        let f = Frame { kind: FrameKind::Regular, id: 2, ack: 1, data: vec![0xAB; 1 << 20] };
        let bytes = encode(&f);
        let mut d = Decoder::default();
        let mut out = Vec::new();
        for chunk in bytes.chunks(4096) {
            out.extend(d.push(chunk).unwrap());
        }
        assert_eq!(out, vec![f]);
    }
}
