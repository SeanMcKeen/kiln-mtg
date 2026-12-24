//! Hash compact JSON without retaining its encoded byte vector. Buffering keeps
//! the digest from receiving one update per tiny serializer write.
use crate::Result;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::{self, BufWriter, Write},
    sync::atomic::{AtomicBool, Ordering},
};

pub(crate) fn hash(value: &impl Serialize) -> Result<String> {
    hash_controlled(value, &crate::cancel::NEVER)
}
pub(crate) fn hash_controlled(value: &impl Serialize, cancel: &AtomicBool) -> Result<String> {
    crate::cancel::finish(cancel, hash_inner(value, cancel))
}
fn hash_inner(value: &impl Serialize, cancel: &AtomicBool) -> Result<String> {
    crate::cancel::check(cancel)?;
    let mut writer = BufWriter::with_capacity(
        16 * 1024,
        HashWriter {
            hash: Sha256::new(),
            cancel,
        },
    );
    serde_json::to_writer(&mut writer, value)?;
    writer.flush()?;
    let writer = writer
        .into_inner()
        .map_err(|error| crate::Error::Io(error.into_error()))?;
    Ok(format!("{:x}", writer.hash.finalize()))
}
struct HashWriter<'a> {
    hash: Sha256,
    cancel: &'a AtomicBool,
}
impl Write for HashWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(io::Error::other("input hash cancelled"));
        }
        self.hash.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
