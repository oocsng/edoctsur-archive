use std::io::{self, BufRead, Write};

use serde_json::Value;

pub fn write_message(w: &mut impl Write, msg: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(msg).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write!(w, "Content-Length: {}\r\n\r\n", body.len())?;
    w.write_all(&body)?;
    w.flush()
}

pub fn read_message(r: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut line = String::new();
    let mut saw_header = false;
    let mut content_length: Option<usize> = None;

    loop {
        line.clear();
        let n = r.read_line(&mut line)?;
        if n == 0 {
            if !saw_header {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected EOF in headers",
            ));
        }

        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            if !saw_header {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "missing Content-Length header",
                ));
            }
            break;
        }

        saw_header = true;
        let Some((name, value)) = trimmed.split_once(':') else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "malformed header line",
            ));
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            let len = value
                .trim()
                .parse::<usize>()
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            content_length = Some(len);
        }
    }

    let len = content_length.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length header")
    })?;
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    let msg =
        serde_json::from_slice(&buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Some(msg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, ErrorKind};
    use serde_json::json;

    #[test]
    fn round_trips_a_message_and_reads_two_back_to_back() {
        let mut buf = Vec::new();
        let m1 = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"});
        let m2 = json!({"jsonrpc": "2.0", "method": "initialized", "params": {}});
        write_message(&mut buf, &m1).unwrap();
        write_message(&mut buf, &m2).unwrap();

        let mut reader = Cursor::new(buf);
        assert_eq!(read_message(&mut reader).unwrap(), Some(m1));
        assert_eq!(read_message(&mut reader).unwrap(), Some(m2));
        assert_eq!(read_message(&mut reader).unwrap(), None);
    }

    #[test]
    fn bad_content_length_is_invalid_data() {
        let mut reader = Cursor::new(b"Content-Length: x\r\n\r\n".to_vec());
        let err = read_message(&mut reader).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    }
}
