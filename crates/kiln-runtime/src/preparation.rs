//! Admission bounds for newly prepared inputs. Existing frozen jobs retain their
//! original contract; these checks run before constructing a new experiment.
use crate::{Result, invalid};
use kiln_protocol::{
    Spec,
    workspace::{ErrorCode, WorkspaceError},
};
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
const MAX_SPEC: usize = 8 * 1024 * 1024;
const MAX_FILE: usize = 8 * 1024 * 1024;
const MAX_INPUTS: usize = 32 * 1024 * 1024;

pub(crate) struct InputBudget {
    remaining: usize,
}
impl InputBudget {
    pub fn new(spec: &Spec, cancel: &AtomicBool) -> Result<Self> {
        let mut counter = Counter {
            remaining: MAX_SPEC,
            exceeded: false,
            cancel,
        };
        let encoded = serde_json::to_writer(&mut counter, spec);
        crate::cancel::check(cancel)?;
        if counter.exceeded {
            return Err(limit(
                "spec exceeds the managed preparation limit of 8 MiB encoded JSON",
            ));
        }
        encoded?;
        Ok(Self {
            remaining: MAX_INPUTS - (MAX_SPEC - counter.remaining),
        })
    }
    pub fn read(&mut self, path: &Path, cancel: &AtomicBool) -> Result<String> {
        crate::cancel::check(cancel)?;
        let limit_bytes = self.remaining.min(MAX_FILE);
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Opening a FIFO must not block the single preparation worker.
            // Regular files ignore this flag; reject other file kinds below.
            options.custom_flags(nix::libc::O_NONBLOCK);
        }
        let file = options.open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(invalid("deck/playbook input must be a regular file"));
        }
        if metadata.len() > limit_bytes as u64 {
            return Err(limit(
                "deck/playbook exceeds 8 MiB per file or the 32 MiB combined preparation input budget",
            ));
        }
        let mut bytes = Vec::new();
        crate::cancel::Reader::new(file, cancel)
            .take(limit_bytes as u64 + 1)
            .read_to_end(&mut bytes)?;
        crate::cancel::check(cancel)?;
        if bytes.len() > limit_bytes {
            return Err(limit(
                "deck/playbook exceeds 8 MiB per file or the 32 MiB combined preparation input budget",
            ));
        }
        self.remaining -= bytes.len();
        String::from_utf8(bytes).map_err(|_| invalid("deck/playbook input must contain UTF-8 text"))
    }
}
fn limit(message: &str) -> crate::Error {
    WorkspaceError::new(ErrorCode::ResourceLimit, message).into()
}
struct Counter<'a> {
    remaining: usize,
    exceeded: bool,
    cancel: &'a AtomicBool,
}
impl Write for Counter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(io::Error::other("preparation cancelled"));
        }
        if bytes.len() > self.remaining {
            self.exceeded = true;
            return Err(io::Error::other("preparation spec limit"));
        }
        self.remaining -= bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
