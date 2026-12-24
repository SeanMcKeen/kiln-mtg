//! Incremental original log writer. Scratch is private and has no commit marker;
//! only a finished capture may be moved into an atomically published bundle.
use super::{SEGMENT_BYTES, SEGMENT_ROWS, new_file, private_directory, sync_directory};
use crate::{Result, Workspace, invalid};
use kiln_engine::{
    Game,
    history::{EventArchive, HistoryError},
    replay::ReplayMetadata,
};
use kiln_protocol::workspace::{Id, Retention, U64, artifacts::EventSegment};
use kiln_sim::experiment::capture::{CaptureSink, DecisionLog, EventLog};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::PathBuf,
    sync::Arc,
};

pub struct StreamingCapture {
    pub(super) attempt_id: Id,
    live: Option<crate::live_logs::LiveAttempt>,
    live_key: Option<kiln_protocol::workspace::artifacts::GameKey>,
    // Close encoder before removing scratch, including on Windows.
    decisions: Option<zstd::stream::write::Encoder<'static, File>>,
    event_index: Option<BufWriter<File>>,
    directory: Arc<tempfile::TempDir>,
    pending: Arc<super::live_flush::FlushTarget>,
    retention: Retention,
    segments: u64,
    offsets: Vec<u32>,
    first_turn: u32,
    last_turn: u32,
    events: u64,
    choices: u64,
    expected_events: u64,
    decision_hash: Sha256,
    poisoned: bool,
    replay: Option<ReplayMetadata>,
    archive_parent: PathBuf,
    archive_history: bool,
    archive: Option<Arc<super::EventSpool>>,
}

impl std::fmt::Debug for StreamingCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamingCapture")
            .field("choices", &self.choices)
            .field("events", &self.events)
            .field("segments", &self.segments)
            .field(
                "buffered_bytes",
                &self.pending.lock().ok().map(|s| s.bytes.len()),
            )
            .field("poisoned", &self.poisoned)
            .field("archive_history", &self.archive_history)
            .finish_non_exhaustive()
    }
}

pub(super) struct FinishedCapture {
    pub attempt_id: Id,
    pub live_key: Option<kiln_protocol::workspace::artifacts::GameKey>,
    pub directory: Arc<tempfile::TempDir>,
    pub segments: u64,
    pub events: u64,
    pub choices: u64,
    pub decision_hash: String,
    pub replay: Option<ReplayMetadata>,
}

impl StreamingCapture {
    pub(super) fn create(workspace: &Workspace, retention: Retention) -> Result<Self> {
        let directory = Arc::new(
            tempfile::Builder::new()
                .prefix("capture-")
                .tempdir_in(workspace.root().join(".kiln"))?,
        );
        private_directory(directory.path())?;
        private_directory(&directory.path().join("events"))?;
        let decisions = zstd::stream::write::Encoder::new(
            new_file(&directory.path().join("decisions.jsonl.zst"))?,
            1,
        )?;
        let event_index = BufWriter::new(new_file(&directory.path().join("event-segments.jsonl"))?);
        Ok(Self {
            attempt_id: crate::new_id(),
            live: None,
            live_key: None,
            decisions: Some(decisions),
            event_index: Some(event_index),
            pending: Arc::new(super::live_flush::FlushTarget::new(directory.clone())),
            directory,
            retention,
            segments: 0,
            offsets: Vec::new(),
            first_turn: 0,
            last_turn: 0,
            events: 0,
            choices: 0,
            expected_events: 0,
            decision_hash: Sha256::new(),
            poisoned: false,
            replay: None,
            archive_parent: workspace.root().join(".kiln"),
            archive_history: false,
            archive: None,
        })
    }

    pub(super) fn with_archived_history(mut self) -> Self {
        self.archive_history = true;
        self
    }

    pub(super) fn with_live(
        mut self,
        live: crate::live_logs::LiveAttempt,
        key: kiln_protocol::workspace::artifacts::GameKey,
        workspace: &Workspace,
    ) -> Result<Self> {
        let pending = Arc::get_mut(&mut self.pending)
            .ok_or_else(|| invalid("live segment already shared"))?;
        pending.selected = live.selected();
        if self.retention == Retention::Detailed {
            workspace.log_flush().register(&self.pending)?;
        }
        self.live = Some(live);
        self.live_key = Some(key);
        Ok(self)
    }

    fn archive_checkpoint(&mut self, game: &mut Game) -> io::Result<()> {
        // Experimental opt-in only: default managed execution remains buffered
        // until history equivalence and visibility acceptance is recorded.
        if !self.archive_history || game.retained_events().len() < 4096 {
            return Ok(());
        }
        let end = game.logged_event_count();
        if self.poisoned
            || self.replay.is_some()
            || (self.retention == Retention::Detailed && self.events != end)
            || (self.choices > 0 && self.expected_events != end)
        {
            return Err(io::Error::other(
                "history release preceded original capture acknowledgement",
            ));
        }
        self.flush_events()?;
        let index = self
            .event_index
            .as_mut()
            .ok_or_else(|| io::Error::other("event index closed before history release"))?;
        index.flush()?;
        index.get_ref().sync_all()?;
        let decisions = self
            .decisions
            .as_mut()
            .ok_or_else(|| io::Error::other("capture decisions closed before history release"))?;
        decisions.flush()?;
        decisions.get_ref().sync_all()?;
        if self.archive.is_none() {
            // The spool has its own TempDir beside capture scratch. Cloned
            // Games may keep it alive after the capture directory is removed.
            self.archive =
                Some(super::EventSpool::create_in(&self.archive_parent).map_err(io::Error::other)?);
        }
        let archive = self.archive.as_ref().expect("created archive");
        archive
            .append(game.retained_event_range().start, game.retained_events())
            .map_err(io::Error::other)?;
        let before = game.state_hash();
        let history: Arc<dyn EventArchive> = archive.clone();
        game.archive_events_through(end, history)
            .map_err(io::Error::other)?;
        if game.state_hash() != before {
            return Err(io::Error::other(HistoryError::Archive(
                "prefix release changed engine state hash".into(),
            )));
        }
        Ok(())
    }

    fn flush_events(&mut self) -> io::Result<()> {
        let mut pending = self.pending.lock()?;
        pending.check()?;
        if self.offsets.is_empty() {
            return Ok(());
        }
        let file = format!("events/{:06}.jsonl.zst", self.segments);
        let mut output = new_file(&self.directory.path().join(&file)).map_err(io::Error::other)?;
        output.write_all(&zstd::stream::encode_all(pending.bytes.as_slice(), 1)?)?;
        output.sync_all()?;
        let segment = EventSegment {
            file,
            first_seq: U64(self.events - self.offsets.len() as u64),
            rows: self.offsets.len() as u32,
            first_turn: self.first_turn,
            last_turn: self.last_turn,
            decoded_offsets: std::mem::take(&mut self.offsets),
            decoded_bytes: pending.bytes.len() as u32,
        };
        let index = self
            .event_index
            .as_mut()
            .ok_or_else(|| io::Error::other("event index already closed"))?;
        serde_json::to_writer(&mut *index, &segment)?;
        index.write_all(b"\n")?;
        self.segments = self
            .segments
            .checked_add(1)
            .ok_or_else(|| io::Error::other("segment count overflow"))?;
        self.offsets = segment.decoded_offsets;
        self.offsets.clear();
        pending.clear();
        Ok(())
    }

    pub(super) fn finish(mut self, retention: Retention) -> Result<FinishedCapture> {
        if self.poisoned
            || self.retention != retention
            || (retention == Retention::Detailed && self.events != self.expected_events)
        {
            return Err(invalid(
                "streamed capture failed or has incomplete event boundaries",
            ));
        }
        self.flush_events()?;
        self.pending.lock()?.close()?;
        if let Some(decisions) = self.decisions.take() {
            decisions.finish()?.sync_all()?;
        }
        let mut index = self
            .event_index
            .take()
            .ok_or_else(|| invalid("event index already closed"))?;
        index.flush()?;
        index.get_ref().sync_all()?;
        drop(index);
        super::event_index::finish(
            self.directory.path(),
            super::event_index::Counts {
                segments: self.segments,
                events: self.events,
            },
        )?;
        sync_directory(&self.directory.path().join("events"))?;
        sync_directory(self.directory.path())?;
        Ok(FinishedCapture {
            attempt_id: self.attempt_id,
            live_key: self.live_key,
            directory: self.directory,
            segments: self.segments,
            events: self.events,
            choices: self.choices,
            decision_hash: format!("{:x}", self.decision_hash.finalize()),
            replay: self.replay,
        })
    }

    fn write_decision(&mut self, row: &DecisionLog) -> io::Result<()> {
        self.pending.lock()?.check()?;
        // For detailed logs, each previous choice's complete event batch must
        // arrive before the next decision. Compact logs intentionally omit it.
        if self.decisions.is_none()
            || row.choice_offset.0 != self.choices
            || row.event_start > row.event_end
            || (self.retention == Retention::Detailed
                && (row.event_start.0 != self.events || self.expected_events != self.events))
        {
            return Err(io::Error::other("streamed decision order/boundary differs"));
        }
        let line = line(row)?;
        self.decisions
            .as_mut()
            .expect("open capture")
            .write_all(&line)?;
        self.decision_hash.update(&line);
        self.choices = self
            .choices
            .checked_add(1)
            .ok_or_else(|| io::Error::other("choice count overflow"))?;
        self.expected_events = row.event_end.0;
        if let Some(live) = &self.live {
            live.row(crate::live_logs::LiveRowKind::Decision, &line);
        }
        Ok(())
    }

    fn write_event(&mut self, row: &EventLog) -> io::Result<()> {
        if self.replay.is_some()
            || self.retention != Retention::Detailed
            || row.seq.0 != self.events
            || row.engine_event_index != row.seq
            || row.choice_offset.0 != self.choices
            || row.format != "kiln-log/1"
            || row.visibility != "host_private"
            || (self.choices > 0 && row.seq.0 >= self.expected_events)
        {
            return Err(io::Error::other("streamed event sequence/boundary differs"));
        }
        let line = line(row)?;
        let cut = {
            let pending = self.pending.lock()?;
            pending.check()?;
            !self.offsets.is_empty()
                && (self.offsets.len() >= SEGMENT_ROWS
                    || pending.bytes.len() + line.len() > SEGMENT_BYTES)
        };
        if cut {
            self.flush_events()?;
        }
        if self.offsets.is_empty() {
            self.first_turn = row.turn;
        }
        self.last_turn = row.turn;
        {
            let mut pending = self.pending.lock()?;
            self.offsets.push(pending.bytes.len() as u32);
            pending.append(&line)?;
        }
        self.events = self
            .events
            .checked_add(1)
            .ok_or_else(|| io::Error::other("event count overflow"))?;
        if self.choices == 0 {
            self.expected_events = self.events;
        }
        if let Some(live) = &self.live {
            live.row(crate::live_logs::LiveRowKind::Event, &line);
        }
        Ok(())
    }
}

/// Same canonical JSONL encoding is hashed during execution and finalization.
pub(super) fn line(row: &impl serde::Serialize) -> io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(row).map_err(io::Error::other)?;
    bytes.push(b'\n');
    if bytes.len() > SEGMENT_BYTES {
        return Err(io::Error::other("one capture row exceeds 1 MiB"));
    }
    Ok(bytes)
}
impl CaptureSink for StreamingCapture {
    fn checkpoint(&mut self, game: &mut Game) -> io::Result<()> {
        let result = self.pending.lock().and_then(|p| p.check());
        let result = result.and_then(|()| self.archive_checkpoint(game));
        self.poisoned |= result.is_err();
        result
    }

    fn finish_replay(&mut self, metadata: &ReplayMetadata) -> io::Result<()> {
        self.pending.lock()?.check()?;
        if self.poisoned || self.replay.is_some() {
            return Err(io::Error::other(
                "capture failed or replay already finished",
            ));
        }
        let result = (|| {
            self.decisions
                .take()
                .ok_or_else(|| io::Error::other("decisions already closed"))?
                .finish()?
                .sync_all()?;
            super::stream_replay::write(
                self.directory.path(),
                metadata,
                self.choices,
                self.expected_events,
                &format!("{:x}", self.decision_hash.clone().finalize()),
            )?;
            self.replay = Some(metadata.clone());
            Ok(())
        })();
        self.poisoned |= result.is_err();
        result
    }

    fn fact_objects(
        &mut self,
    ) -> io::Result<Box<dyn kiln_sim::experiment::facts::ObjectFactStore>> {
        let objects = super::fact_objects::DiskObjectFacts::create(self.directory.path())
            .map_err(io::Error::other)?;
        Ok(Box::new(objects))
    }

    fn decision(&mut self, row: &DecisionLog) -> io::Result<()> {
        if self.poisoned {
            return Err(io::Error::other("capture writer previously failed"));
        }
        let result = self.write_decision(row);
        self.poisoned |= result.is_err();
        result
    }
    fn event(&mut self, row: &EventLog) -> io::Result<()> {
        if self.poisoned {
            return Err(io::Error::other("capture writer previously failed"));
        }
        let result = self.write_event(row);
        self.poisoned |= result.is_err();
        result
    }
}
