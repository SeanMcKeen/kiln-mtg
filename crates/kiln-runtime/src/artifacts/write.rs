use std::{collections::BTreeMap, fs, io::Write};

use kiln_engine::replay::REPLAY_FORMAT;
use kiln_protocol::workspace::{
    Job, Retention, U64,
    artifacts::{BundleFormat, BundleManifest, EventIndex, EventSegment, FailureKind, GameKey},
};
use kiln_sim::experiment::{
    Played,
    capture::{CaptureTrace, EventLog},
};

use super::stream::{FinishedCapture, StreamingCapture};
use super::{
    ArtifactStore, COMMIT, PreparedBundle, SEGMENT_BYTES, SEGMENT_ROWS, VerifiedBundle,
    configuration_id, corrupt, digest, new_file, private_directory, sync_directory, write_json,
};
use crate::{Result, invalid, new_id};
use kiln_sim::experiment::play::StreamedPlayed;

impl<'workspace> ArtifactStore<'workspace> {
    /// Capture was produced by the original execution. Validation here is
    /// structural and does not execute any policy or replay the engine.
    pub fn prepare(&self, job: &Job, played: &Played) -> Result<PreparedBundle<'workspace>> {
        self.prepare_inner(job, played, None, None)
    }

    pub fn capture(&self, retention: Retention) -> Result<StreamingCapture> {
        StreamingCapture::create(self.workspace, retention)
    }

    pub(crate) fn capture_observed(
        &self,
        key: GameKey,
        retention: Retention,
    ) -> Result<(StreamingCapture, crate::live_logs::LiveAttempt)> {
        let capture = self.capture(retention)?;
        let live = self
            .workspace
            .live_logs()
            .begin(key.clone(), capture.attempt_id, retention)?;
        Ok((capture.with_live(live.clone(), key, self.workspace)?, live))
    }

    /// Explicit library opt-in for history acceptance work. The service's
    /// normal managed executor does not select this path until its memory,
    /// original-choice equivalence and visibility gates have been validated.
    pub fn capture_with_archived_history(&self, retention: Retention) -> Result<StreamingCapture> {
        Ok(StreamingCapture::create(self.workspace, retention)?.with_archived_history())
    }

    /// Finish original streamed logs and bind them to the original replay and
    /// record before publication. No policy is executed during finalization.
    pub fn prepare_streamed(
        &self,
        job: &Job,
        played: &StreamedPlayed,
        capture: StreamingCapture,
    ) -> Result<PreparedBundle<'workspace>> {
        let finished = capture.finish(job.profile.retention)?;
        self.prepare_inner(job, played.played(), Some(finished), Some(played))
    }

    fn prepare_inner(
        &self,
        job: &Job,
        played: &Played,
        streamed: Option<FinishedCapture>,
        receipt: Option<&StreamedPlayed>,
    ) -> Result<PreparedBundle<'workspace>> {
        if job.workspace_id != self.workspace.id() {
            return Err(invalid("job belongs to a different workspace"));
        }
        let trace = played.capture.as_ref().ok_or_else(|| {
            invalid("original managed capture is required; legacy reruns are not evidence")
        })?;
        match (&streamed, receipt) {
            (Some(output), Some(receipt)) => {
                validate_streamed_capture(played, trace, output, receipt)?;
            }
            (None, None) => validate_capture(played, trace)?,
            _ => return Err(invalid("streamed capture requires its original receipt")),
        }
        if trace.retention != job.profile.retention {
            return Err(invalid("capture retention differs from frozen job profile"));
        }
        let replay_identity = played
            .replay
            .as_ref()
            .map(|r| (&r.engine, r.pool_hash))
            .or_else(|| {
                streamed
                    .as_ref()
                    .and_then(|o| o.replay.as_ref().map(|r| (&r.engine, r.pool_hash)))
            });
        if let Some((engine, pool_hash)) = replay_identity
            && (*engine != job.identity.engine_version
                || format!("{pool_hash:016x}") != job.identity.pool_hash)
        {
            return Err(invalid("recorded engine/pool identity differs from job"));
        }
        let key = GameKey {
            run_id: job.run_id,
            config_id: configuration_id(job.run_id, &played.record.config),
            game_index: U64(played.record.index),
        };
        let attempt_id = streamed.as_ref().map_or_else(new_id, |s| s.attempt_id);
        if streamed
            .as_ref()
            .and_then(|s| s.live_key.as_ref())
            .is_some_and(|live_key| live_key != &key)
        {
            return Err(invalid("live capture key differs from its original record"));
        }
        let run_dir = self.run_directory(job.run_id);
        private_directory(&self.workspace.root().join("runs"))?;
        private_directory(&run_dir)?;
        let base = if trace.failure.is_some() {
            "failures"
        } else {
            "games"
        };
        let base_dir = run_dir.join(base);
        private_directory(&base_dir)?;
        let config_dir = base_dir.join(key.config_id.to_string());
        private_directory(&config_dir)?;
        let (parent, destination) = if trace.failure.is_some() {
            let parent = config_dir.join(key.game_index.to_string());
            private_directory(&parent)?;
            let destination = parent.join(attempt_id.to_string());
            (parent, destination)
        } else {
            (
                config_dir.clone(),
                config_dir.join(key.game_index.to_string()),
            )
        };
        let partial = parent.join(format!(".partial-{attempt_id}"));
        fs::create_dir(&partial)?;
        private_directory(&partial)?;
        write_json(&partial.join("record.json"), &played.record)?;
        let has_replay =
            played.replay.is_some() || streamed.as_ref().is_some_and(|o| o.replay.is_some());
        if let Some(replay) = &played.replay {
            write_json(&partial.join("replay.json"), replay)?;
        }
        let segments = if let Some(output) = streamed {
            if output.replay.is_some() {
                fs::rename(
                    output.directory.path().join("replay.json"),
                    partial.join("replay.json"),
                )?;
            }
            fs::rename(
                output.directory.path().join("decisions.jsonl.zst"),
                partial.join("decisions.jsonl.zst"),
            )?;
            if output.segments > 0 {
                fs::rename(
                    output.directory.path().join("events"),
                    partial.join("events"),
                )?;
            }
            fs::rename(
                output.directory.path().join("events.index.json"),
                partial.join("events.index.json"),
            )?;
            output.segments
        } else {
            let decisions = new_file(&partial.join("decisions.jsonl.zst"))?;
            let mut encoder = zstd::stream::write::Encoder::new(decisions, 1)?;
            for decision in &trace.decisions {
                serde_json::to_writer(&mut encoder, decision)?;
                encoder.write_all(b"\n")?;
            }
            encoder.finish()?.sync_all()?;
            let index = write_events(&partial, trace)?;
            write_json(&partial.join("events.index.json"), &index)?;
            index.segments.len() as u64
        };
        let mut names = vec![
            "record.json".to_owned(),
            "decisions.jsonl.zst".into(),
            "events.index.json".into(),
        ];
        if has_replay {
            names.push("replay.json".into());
        }
        let files = names
            .into_iter()
            .chain((0..segments).map(|index| format!("events/{index:06}.jsonl.zst")))
            .map(|name| Ok((name.clone(), digest(&partial.join(&name))?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let manifest = BundleManifest {
            format: BundleFormat::V1,
            workspace_id: self.workspace.id(),
            key,
            attempt_id,
            config_name: played.record.config.clone(),
            identity: job.identity.clone(),
            input_hash: job.input_hash.clone(),
            retention: trace.retention,
            outcome: played.record.outcome,
            failure: trace.failure.clone(),
            choices: U64(played.record.decisions),
            event_count: trace.event_count,
            files,
        };
        write_json(&partial.join(COMMIT), &manifest)?;
        sync_directory(&partial)?;
        sync_directory(&parent)?;
        sync_directory(&config_dir)?;
        sync_directory(&base_dir)?;
        sync_directory(&run_dir)?;
        sync_directory(&self.workspace.root().join("runs"))?;
        sync_directory(self.workspace.root())?;
        Ok(PreparedBundle {
            store: Self::new(self.workspace),
            partial,
            destination,
            manifest,
        })
    }

    pub fn publish(&self, job: &Job, played: &Played) -> Result<VerifiedBundle> {
        self.prepare(job, played)?.publish()
    }
}

impl PreparedBundle<'_> {
    /// Exposes the two-phase boundary for executor recovery/fault tests.
    /// Dropping a prepared bundle preserves its ignored .partial evidence.
    pub fn partial_directory(&self) -> &std::path::Path {
        &self.partial
    }

    pub fn publish(self) -> Result<VerifiedBundle> {
        let _lock = self.store.publication_lock(self.manifest.key.run_id)?;
        if fs::symlink_metadata(&self.destination).is_ok() {
            let existing = self.store.verify_directory(&self.destination)?;
            let mut candidate = self.manifest.clone();
            candidate.attempt_id = existing.manifest().attempt_id;
            if &candidate != existing.manifest() {
                return Err(corrupt(
                    "conflicting original evidence already exists for this game key",
                ));
            }
            // Only remove this writer's own newly-created scratch directory.
            fs::remove_dir_all(&self.partial)?;
            return Ok(existing);
        }
        // The workspace + publication locks exclude competing writers, and a
        // committed nonempty directory is never replaced by rename.
        fs::rename(&self.partial, &self.destination)?;
        sync_directory(
            self.destination
                .parent()
                .ok_or_else(|| invalid("missing bundle parent"))?,
        )?;
        self.store.verify_directory(&self.destination)
    }
}

fn validate_record(played: &Played, trace: &CaptureTrace, count: u64) -> Result<()> {
    if count != played.record.decisions {
        return Err(invalid("choice metadata count differs from game record"));
    }
    if trace.failure.is_some()
        && (played.record.outcome != kiln_protocol::Outcome::Capped
            || played.record.winner.is_some())
    {
        return Err(invalid(
            "execution failures must not claim a game winner/outcome",
        ));
    }
    if trace.failure.is_none()
        && played.record.outcome == kiln_protocol::Outcome::Capped
        && !matches!(
            played.record.capped.as_deref(),
            Some("max_turns" | "max_decisions" | "max_wall_ms")
        )
    {
        return Err(invalid(
            "unknown cap/error requires explicit execution failure metadata",
        ));
    }
    Ok(())
}

fn validate_streamed_capture(
    played: &Played,
    trace: &CaptureTrace,
    output: &FinishedCapture,
    receipt: &StreamedPlayed,
) -> Result<()> {
    validate_record(played, trace, output.choices)?;
    if !trace.decisions.is_empty()
        || !trace.events.is_empty()
        || played.replay.is_some()
        || output.decision_hash != receipt.decision_digest()
        || output.replay.as_ref() != receipt.replay()
        || (trace.retention == Retention::Detailed && output.events != trace.event_count.0)
        || (trace.retention == Retention::Compact && output.events != 0)
    {
        return Err(invalid(
            "streamed output differs from original capture receipt",
        ));
    }
    match receipt.replay() {
        None if trace
            .failure
            .as_ref()
            .is_some_and(|f| f.kind == FailureKind::Setup)
            && output.choices == 0
            && trace.event_count.0 == 0 => {}
        Some(replay)
            if replay.format == REPLAY_FORMAT
                && replay.setup.seed == played.record.seed
                && replay.setup.rules.log_events
                && replay.setup.decks.len() == played.record.seats.len()
                && !trace
                    .failure
                    .as_ref()
                    .is_some_and(|f| f.kind == FailureKind::Setup) => {}
        _ => return Err(invalid("streamed original replay identity/setup differs")),
    }
    Ok(())
}

fn validate_capture(played: &Played, trace: &CaptureTrace) -> Result<()> {
    let count = trace.decisions.len() as u64;
    validate_record(played, trace, count)?;
    match &played.replay {
        None if trace
            .failure
            .as_ref()
            .is_some_and(|f| f.kind == FailureKind::Setup)
            && count == 0
            && trace.event_count.0 == 0 => {}
        Some(replay) => {
            if trace
                .failure
                .as_ref()
                .is_some_and(|f| f.kind == FailureKind::Setup)
            {
                return Err(invalid(
                    "setup failure cannot contain a successfully created game replay",
                ));
            }
            if replay.format != REPLAY_FORMAT
                || replay.setup.seed != played.record.seed
                || replay.choices.len() as u64 != count
                || !replay.setup.rules.log_events
            {
                return Err(invalid("invalid original replay identity/count/setup"));
            }
            for (i, ((id, option), decision)) in
                replay.choices.iter().zip(&trace.decisions).enumerate()
            {
                if decision.choice_offset.0 != i as u64
                    || decision.decision_id.0 != *id
                    || decision.option != *option
                    || decision.event_start > decision.event_end
                    || decision.event_end > trace.event_count
                    || decision.player as usize >= played.record.seats.len()
                    || decision.controller as usize >= played.record.seats.len()
                    || (i > 0 && trace.decisions[i - 1].event_end > decision.event_start)
                {
                    return Err(invalid(
                        "decision metadata does not match original choice trace",
                    ));
                }
            }
            if replay
                .annotations
                .iter()
                .any(|(offset, _)| *offset >= replay.choices.len())
            {
                return Err(invalid("annotation references an unrecorded choice"));
            }
        }
        _ => {
            return Err(invalid(
                "a game requires original choices; only setup failures may omit replay",
            ));
        }
    }
    if (trace.retention == Retention::Compact && !trace.events.is_empty())
        || (trace.retention == Retention::Detailed
            && trace.events.len() as u64 != trace.event_count.0)
    {
        return Err(invalid("event retention/count mismatch"));
    }
    let mut boundary = 0;
    for (i, row) in trace.events.iter().enumerate() {
        if row.seq.0 != i as u64
            || row.engine_event_index != row.seq
            || row.choice_offset.0 > count
            || row.choice_offset.0 < boundary
            || row.format != "kiln-log/1"
            || row.visibility != "host_private"
        {
            return Err(invalid("invalid original event sequence/boundary"));
        }
        boundary = row.choice_offset.0;
    }
    Ok(())
}

fn write_events(directory: &std::path::Path, trace: &CaptureTrace) -> Result<EventIndex> {
    let mut index = EventIndex {
        format: "kiln-event-index/1".into(),
        segments: Vec::new(),
    };
    if trace.events.is_empty() {
        return Ok(index);
    }
    private_directory(&directory.join("events"))?;
    let mut bytes = Vec::new();
    let mut offsets = Vec::new();
    let mut first = 0;
    for (i, row) in trace.events.iter().enumerate() {
        let mut line = serde_json::to_vec(row)?;
        line.push(b'\n');
        if line.len() > SEGMENT_BYTES {
            return Err(invalid("one event exceeds the 1 MiB segment limit"));
        }
        if !offsets.is_empty()
            && (offsets.len() >= SEGMENT_ROWS || bytes.len() + line.len() > SEGMENT_BYTES)
        {
            flush_segment(
                directory,
                &trace.events[first..i],
                &bytes,
                &offsets,
                &mut index,
            )?;
            bytes.clear();
            offsets.clear();
            first = i;
        }
        offsets.push(bytes.len() as u32);
        bytes.extend(line);
    }
    flush_segment(
        directory,
        &trace.events[first..],
        &bytes,
        &offsets,
        &mut index,
    )?;
    sync_directory(&directory.join("events"))?;
    Ok(index)
}

fn flush_segment(
    directory: &std::path::Path,
    rows: &[EventLog],
    bytes: &[u8],
    offsets: &[u32],
    index: &mut EventIndex,
) -> Result<()> {
    let file = format!("events/{:06}.jsonl.zst", index.segments.len());
    let mut output = new_file(&directory.join(&file))?;
    output.write_all(&zstd::stream::encode_all(bytes, 1)?)?;
    output.sync_all()?;
    index.segments.push(EventSegment {
        file,
        first_seq: rows[0].seq,
        rows: rows.len() as u32,
        first_turn: rows[0].turn,
        last_turn: rows[rows.len() - 1].turn,
        decoded_offsets: offsets.to_vec(),
        decoded_bytes: bytes.len() as u32,
    });
    Ok(())
}
