//! `Content-Length` framing of JSON-RPC messages.

use serde_json::Value;

/// Serialize `msg` with its header.
pub fn encode(msg: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(msg).unwrap_or_default();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(&body);
    out
}

#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The header block had no usable `Content-Length` (its bytes are dropped).
    BadHeader(String),
    /// The body was not JSON (the frame is dropped).
    BadBody(String),
}

/// Accumulates bytes from the server and yields whole messages.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder::default()
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next complete message; `Ok(None)` when more bytes are needed.
    pub fn next_message(&mut self) -> Result<Option<Value>, FrameError> {
        let Some(end) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") else {
            return Ok(None);
        };
        let header = String::from_utf8_lossy(&self.buf[..end]).into_owned();
        let len = header.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok())?
        });
        let Some(len) = len else {
            self.buf.drain(..end + 4);
            return Err(FrameError::BadHeader(header));
        };
        let start = end + 4;
        if self.buf.len() < start + len {
            return Ok(None);
        }
        let body: Vec<u8> = self.buf.drain(..start + len).skip(start).collect();
        serde_json::from_slice(&body).map(Some).map_err(|e| FrameError::BadBody(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encode_has_exact_length() {
        let m = json!({"jsonrpc": "2.0", "method": "ö"});
        let bytes = encode(&m);
        let s = String::from_utf8(bytes.clone()).unwrap();
        let (head, body) = s.split_once("\r\n\r\n").unwrap();
        assert_eq!(head, format!("Content-Length: {}", body.len()));
        assert_eq!(serde_json::from_str::<Value>(body).unwrap(), m);
    }

    #[test]
    fn decodes_split_reads() {
        let m = json!({"id": 1, "result": "héllo"});
        let bytes = encode(&m);
        let mut d = Decoder::new();
        for b in &bytes[..bytes.len() - 1] {
            d.feed(std::slice::from_ref(b));
            assert_eq!(d.next_message().unwrap(), None);
        }
        d.feed(&bytes[bytes.len() - 1..]);
        assert_eq!(d.next_message().unwrap(), Some(m));
        assert_eq!(d.next_message().unwrap(), None);
    }

    #[test]
    fn decodes_several_messages_in_one_read() {
        let a = json!({"id": 1});
        let b = json!({"method": "x", "params": [1, 2]});
        let c = json!({"id": 3, "result": null});
        let mut bytes = encode(&a);
        bytes.extend(encode(&b));
        bytes.extend(encode(&c));
        let mut d = Decoder::new();
        d.feed(&bytes);
        assert_eq!(d.next_message().unwrap(), Some(a));
        assert_eq!(d.next_message().unwrap(), Some(b));
        assert_eq!(d.next_message().unwrap(), Some(c));
        assert_eq!(d.next_message().unwrap(), None);
    }

    #[test]
    fn extra_headers_and_case_are_tolerated() {
        let mut d = Decoder::new();
        d.feed(b"content-length: 2\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}");
        assert_eq!(d.next_message().unwrap(), Some(json!({})));
    }

    #[test]
    fn bad_frames_are_dropped_and_decoding_continues() {
        let mut d = Decoder::new();
        d.feed(b"Nonsense: 1\r\n\r\n");
        assert!(matches!(d.next_message(), Err(FrameError::BadHeader(_))));
        d.feed(b"Content-Length: 3\r\n\r\nabc");
        assert!(matches!(d.next_message(), Err(FrameError::BadBody(_))));
        d.feed(&encode(&json!(1)));
        assert_eq!(d.next_message().unwrap(), Some(json!(1)));
    }
}
