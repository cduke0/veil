//! NDJSON framing for the engine pipe: bytes in, complete lines out.

/// The engine's own limit for one line (without the newline).
pub const MAX_LINE: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub struct TooLong;

pub struct LineSplitter {
    buf: Vec<u8>,
    max: usize,
}

impl Default for LineSplitter {
    fn default() -> Self {
        Self::new(MAX_LINE)
    }
}

impl LineSplitter {
    pub fn new(max: usize) -> Self {
        Self {
            buf: Vec::new(),
            max,
        }
    }

    /// Every line completed by `data`, without `\n` / `\r\n`; blank lines are
    /// skipped. A line over the limit is an error: there's no safe way to
    /// find the next message after it.
    pub fn push(&mut self, data: &[u8]) -> Result<Vec<Vec<u8>>, TooLong> {
        let mut out = Vec::new();
        let mut rest = data;
        while let Some(nl) = rest.iter().position(|&b| b == b'\n') {
            self.buf.extend_from_slice(&rest[..nl]);
            rest = &rest[nl + 1..];
            if self.buf.last() == Some(&b'\r') {
                self.buf.pop();
            }
            if self.buf.len() > self.max {
                return Err(TooLong);
            }
            if self.buf.iter().any(|b| !b.is_ascii_whitespace()) {
                out.push(std::mem::take(&mut self.buf));
            } else {
                self.buf.clear();
            }
        }
        self.buf.extend_from_slice(rest);
        if self.buf.len() > self.max {
            return Err(TooLong);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_lines_across_chunks() {
        let mut s = LineSplitter::default();
        assert_eq!(
            s.push(b"{\"a\":1}\n{\"b\"").unwrap(),
            vec![b"{\"a\":1}".to_vec()]
        );
        assert_eq!(
            s.push(b":2}\r\n\n  \n").unwrap(),
            vec![b"{\"b\":2}".to_vec()]
        );
        assert!(s.push(b"").unwrap().is_empty());
    }

    #[test]
    fn rejects_long_lines_complete_or_not() {
        let mut s = LineSplitter::new(4);
        assert_eq!(s.push(b"12345\n"), Err(TooLong));
        let mut s = LineSplitter::new(4);
        assert_eq!(s.push(b"12345"), Err(TooLong));
        let mut s = LineSplitter::new(4);
        assert_eq!(s.push(b"1234\n").unwrap(), vec![b"1234".to_vec()]);
    }
}
