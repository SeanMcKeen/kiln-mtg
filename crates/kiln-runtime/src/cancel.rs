//! Cooperative cancellation of view/preparation work, never simulation intent.
use crate::Result;
use kiln_protocol::workspace::{ErrorCode, WorkspaceError};
use std::{
    io::{self, Read},
    sync::atomic::{AtomicBool, Ordering},
};

pub(crate) static NEVER: AtomicBool = AtomicBool::new(false);

pub(crate) fn check(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        return Err(
            WorkspaceError::new(ErrorCode::OperationCancelled, "operation cancelled").into(),
        );
    }
    Ok(())
}

pub(crate) fn finish<T>(cancel: &AtomicBool, result: Result<T>) -> Result<T> {
    check(cancel)?;
    result
}

pub(crate) struct Reader<'a, R> {
    inner: R,
    cancel: &'a AtomicBool,
}
impl<'a, R> Reader<'a, R> {
    pub fn new(inner: R, cancel: &'a AtomicBool) -> Self {
        Self { inner, cancel }
    }
}
impl<R: Read> Read for Reader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Acquire) {
            // Interrupted would be retried automatically by standard readers.
            return Err(io::Error::other("operation cancelled"));
        }
        self.inner.read(buffer)
    }
}
