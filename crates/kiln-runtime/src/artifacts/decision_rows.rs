//! Bounded original decision JSONL reader shared by capture finalization and
//! artifact consumers. Sequence validation belongs to the caller's envelope.
use super::SEGMENT_BYTES;
use kiln_sim::experiment::capture::DecisionLog;
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read},
    path::Path,
};

pub(crate) struct DecisionRows<R> {
    reader: R,
    failed: bool,
}
impl<R: BufRead> DecisionRows<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            failed: false,
        }
    }
}
impl<R: BufRead> Iterator for DecisionRows<R> {
    type Item = io::Result<DecisionLog>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        let mut line = Vec::new();
        let result = self
            .reader
            .by_ref()
            .take(SEGMENT_BYTES as u64 + 1)
            .read_until(b'\n', &mut line);
        let row = match result {
            Ok(0) => return None,
            Ok(_) if line.len() > SEGMENT_BYTES || line.last() != Some(&b'\n') => Err(
                io::Error::other("decision row exceeds 1 MiB or lacks final LF"),
            ),
            Ok(_) => serde_json::from_slice(&line).map_err(io::Error::other),
            Err(error) => Err(error),
        };
        self.failed = row.is_err();
        Some(row)
    }
}
pub(super) fn open(path: &Path) -> io::Result<impl Iterator<Item = io::Result<DecisionLog>>> {
    open_controlled(path, &crate::cancel::NEVER)
}

pub(super) fn open_controlled<'a>(
    path: &Path,
    cancel: &'a std::sync::atomic::AtomicBool,
) -> io::Result<impl Iterator<Item = io::Result<DecisionLog>> + 'a> {
    let reader =
        zstd::stream::read::Decoder::new(crate::cancel::Reader::new(File::open(path)?, cancel))?;
    Ok(DecisionRows::new(BufReader::new(reader)))
}
