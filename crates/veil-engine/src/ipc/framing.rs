//! NDJSON framing: bytes in, complete lines out.
//!
//! A line is everything up to `\n` (a trailing `\r` is dropped, empty lines
//! are skipped). A line longer than [`MAX_LINE`] bytes, complete or not, is
//! an error and the connection is closed: there's no safe way to resync.

/// Maximum line length in bytes, excluding the newline (1 MiB).
pub const MAX_LINE: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("message longer than the {MAX_LINE} byte limit")]
    TooLong,
}

#[derive(Debug)]
pub struct LineBuffer {
    buf: Vec<u8>,
    max: usize,
}

impl Default for LineBuffer {
    fn default() -> Self {
        Self::new(MAX_LINE)
    }
}

impl LineBuffer {
    pub fn new(max: usize) -> Self {
        Self {
            buf: Vec::new(),
            max,
        }
    }

    /// Bytes waiting for their newline.
    pub fn pending(&self) -> usize {
        self.buf.len()
    }

    /// Feed bytes; returns the complete lines they finished.
    pub fn push(&mut self, data: &[u8]) -> Result<Vec<Vec<u8>>, FrameError> {
        let mut lines = Vec::new();
        let mut rest = data;
        while let Some(pos) = rest.iter().position(|&b| b == b'\n') {
            if self.buf.len() + pos > self.max {
                self.buf.clear();
                return Err(FrameError::TooLong);
            }
            self.buf.extend_from_slice(&rest[..pos]);
            rest = &rest[pos + 1..];
            let mut line = std::mem::take(&mut self.buf);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if !line.iter().all(|b| b.is_ascii_whitespace()) {
                lines.push(line);
            }
        }
        if self.buf.len() + rest.len() > self.max {
            self.buf.clear();
            return Err(FrameError::TooLong);
        }
        self.buf.extend_from_slice(rest);
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_lines_across_reads() {
        let mut b = LineBuffer::default();
        assert!(b.push(b"{\"a\":").unwrap().is_empty());
        assert_eq!(b.pending(), 5);
        let lines = b.push(b"1}\n{\"b\":2}\r\n\n  \n{\"c\"").unwrap();
        assert_eq!(lines, vec![b"{\"a\":1}".to_vec(), b"{\"b\":2}".to_vec()]);
        assert_eq!(b.push(b":3}\n").unwrap(), vec![b"{\"c\":3}".to_vec()]);
        assert_eq!(b.pending(), 0);
    }

    #[test]
    fn cap_applies_to_complete_and_partial_lines() {
        let mut b = LineBuffer::new(8);
        assert_eq!(
            b.push(b"12345678\n").unwrap().len(),
            1,
            "exactly the cap is fine"
        );
        assert_eq!(b.push(b"123456789\n"), Err(FrameError::TooLong));
        let mut b = LineBuffer::new(8);
        b.push(b"12345").unwrap();
        assert_eq!(b.push(b"6789"), Err(FrameError::TooLong));
    }

    #[test]
    fn real_cap_is_one_mebibyte() {
        let mut b = LineBuffer::default();
        let big = vec![b'x'; MAX_LINE];
        assert!(b.push(&big).unwrap().is_empty());
        assert_eq!(b.push(b"\n").unwrap().len(), 1);
        assert_eq!(b.push(&vec![b'y'; MAX_LINE + 1]), Err(FrameError::TooLong));
    }
}
