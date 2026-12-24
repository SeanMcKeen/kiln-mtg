//! Cooperative boundaries for saved-record/report work. No policy is invoked.
use super::ExperimentError;
use std::{
    io::{self, Read, Write},
    sync::atomic::{AtomicBool, Ordering},
};
pub(super) static NEVER: AtomicBool = AtomicBool::new(false);
pub(super) fn check(cancel: &AtomicBool) -> Result<(), ExperimentError> {
    if cancel.load(Ordering::Acquire) {
        Err(ExperimentError::Run(
            "experiment operation cancelled".into(),
        ))
    } else {
        Ok(())
    }
}
pub(super) struct Reader<'a, R>(pub R, pub &'a AtomicBool);
impl<R: Read> Read for Reader<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.1.load(Ordering::Acquire) {
            return Err(io::Error::other("experiment operation cancelled"));
        }
        self.0.read(bytes)
    }
}
pub(super) struct Writer<'a, W>(pub W, pub &'a AtomicBool);
impl<W: Write> Write for Writer<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.1.load(Ordering::Acquire) {
            return Err(io::Error::other("experiment operation cancelled"));
        }
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.1.load(Ordering::Acquire) {
            return Err(io::Error::other("experiment operation cancelled"));
        }
        self.0.flush()
    }
}

/// A caller-supplied I/O checkpoint, independent of any workspace/filesystem
/// policy. The source caller retains the reason for translating a failed check.
pub(super) struct CheckpointWriter<'a, W, F> {
    inner: W,
    check: &'a mut F,
    bytes: usize,
}
impl<'a, W, F> CheckpointWriter<'a, W, F> {
    pub fn new(inner: W, check: &'a mut F) -> Self {
        Self {
            inner,
            check,
            bytes: 1024 * 1024,
        }
    }
}
impl<W: Write, F: FnMut() -> Result<(), ExperimentError>> Write for CheckpointWriter<'_, W, F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.bytes >= 1024 * 1024 {
            (self.check)().map_err(|e| io::Error::other(e.to_string()))?;
            self.bytes = 0;
        }
        let count = self.inner.write(bytes)?;
        self.bytes = self.bytes.saturating_add(count);
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        (self.check)().map_err(|e| io::Error::other(e.to_string()))?;
        self.inner.flush()
    }
}
