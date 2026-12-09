//! Chrome native messaging framing on stdin/stdout: a 32-bit length in
//! native byte order (little-endian on every platform Chrome ships), then
//! that many bytes of UTF-8 JSON.

use std::io::{self, Read};

/// Largest message taken from the extension. Bigger ones are skipped whole.
pub const MAX_FROM_EXTENSION: usize = 8 * 1024 * 1024;
/// Chrome's limit for a message from the host.
pub const MAX_TO_EXTENSION: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Message(Vec<u8>),
    /// Over [`MAX_FROM_EXTENSION`]; its bytes were read and thrown away.
    TooLarge,
}

/// Next frame, or `None` at the end of the stream (a frame cut short counts
/// as the end too).
pub fn read_frame(r: &mut impl Read) -> io::Result<Option<Frame>> {
    let mut len = [0u8; 4];
    if !read_full(r, &mut len)? {
        return Ok(None);
    }
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FROM_EXTENSION {
        let skipped = io::copy(&mut r.take(len as u64), &mut io::sink())?;
        return Ok((skipped == len as u64).then_some(Frame::TooLarge));
    }
    let mut buf = vec![0u8; len];
    if !read_full(r, &mut buf)? {
        return Ok(None);
    }
    Ok(Some(Frame::Message(buf)))
}

/// Frame one message for the extension; `None` when it's over Chrome's limit.
pub fn encode(json: &[u8]) -> Option<Vec<u8>> {
    if json.len() > MAX_TO_EXTENSION {
        return None;
    }
    let mut out = Vec::with_capacity(json.len() + 4);
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(json);
    Some(out)
}

/// Fill `buf`; false if the stream ended first.
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        match r.read(&mut buf[filled..]) {
            Ok(0) => return Ok(false),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn framed(body: &[u8]) -> Vec<u8> {
        let mut v = (body.len() as u32).to_le_bytes().to_vec();
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn reads_frames_until_the_end() {
        let mut data = framed(br#"{"a":1}"#);
        data.extend(framed(b"{}"));
        let mut r = data.as_slice();
        assert_eq!(
            read_frame(&mut r).unwrap(),
            Some(Frame::Message(br#"{"a":1}"#.to_vec()))
        );
        assert_eq!(
            read_frame(&mut r).unwrap(),
            Some(Frame::Message(b"{}".to_vec()))
        );
        assert_eq!(read_frame(&mut r).unwrap(), None);
    }

    #[test]
    fn a_frame_cut_short_is_the_end() {
        let data = framed(br#"{"a":1}"#);
        assert_eq!(read_frame(&mut &data[..6]).unwrap(), None);
        assert_eq!(read_frame(&mut &data[..2]).unwrap(), None);
    }

    #[test]
    fn oversized_frames_are_skipped_and_the_stream_stays_in_step() {
        let big = MAX_FROM_EXTENSION + 1;
        let mut data = (big as u32).to_le_bytes().to_vec();
        data.resize(4 + big, b'x');
        data.extend(framed(b"{}"));
        let mut r = data.as_slice();
        assert_eq!(read_frame(&mut r).unwrap(), Some(Frame::TooLarge));
        assert_eq!(
            read_frame(&mut r).unwrap(),
            Some(Frame::Message(b"{}".to_vec()))
        );
    }

    #[test]
    fn encode_uses_little_endian_length_and_enforces_the_limit() {
        assert_eq!(encode(b"{}").unwrap(), vec![2, 0, 0, 0, b'{', b'}']);
        assert!(encode(&vec![b' '; MAX_TO_EXTENSION]).is_some());
        assert!(encode(&vec![b' '; MAX_TO_EXTENSION + 1]).is_none());
    }
}
