use super::SEGMENT_BYTES;
use std::io::{self, Read};

/// Bound JSON parser scratch before handing bytes to serde. Arrays stream;
/// individual encoded strings cannot grow beyond one capture row's budget.
pub(super) struct JsonLimits<R> {
    reader: R,
    quoted: bool,
    escaped: bool,
    string_bytes: usize,
    token_bytes: usize,
}
impl<R> JsonLimits<R> {
    pub(super) fn new(reader: R) -> Self {
        Self {
            reader,
            quoted: false,
            escaped: false,
            string_bytes: 0,
            token_bytes: 0,
        }
    }
}
impl<R: Read> Read for JsonLimits<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let size = self.reader.read(bytes)?;
        for &byte in &bytes[..size] {
            if self.quoted {
                if !self.escaped && byte == b'"' {
                    self.quoted = false;
                    continue;
                }
                self.string_bytes += 1;
                if self.string_bytes > SEGMENT_BYTES {
                    return Err(io::Error::other("replay string exceeds 1 MiB"));
                }
                if self.escaped {
                    self.escaped = false;
                } else if byte == b'\\' {
                    self.escaped = true;
                }
            } else if byte == b'"' {
                self.quoted = true;
                self.escaped = false;
                self.string_bytes = 0;
                self.token_bytes = 0;
            } else if byte.is_ascii_whitespace() || b"{}[]:,".contains(&byte) {
                self.token_bytes = 0;
            } else {
                self.token_bytes += 1;
                if self.token_bytes > 128 {
                    return Err(io::Error::other("replay scalar exceeds 128 bytes"));
                }
            }
        }
        Ok(size)
    }
}
