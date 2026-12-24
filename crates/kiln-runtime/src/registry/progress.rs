//! Immutable progress pages pinned to an upper entry ID. Restoring an older
//! registry cannot silently make a reused sequence refer to a different point.
use super::*;
use kiln_protocol::workspace::*;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    workspace: Id,
    run: Id,
    viewer: AnalysisViewer,
    upper: U64,
    upper_entry: Option<Id>,
    after: U64,
}
impl Registry<'_> {
    pub fn progress(&mut self, params: &ProgressListParams) -> Result<ProgressPage> {
        self.progress_controlled(params, &Arc::new(AtomicBool::new(false)))
    }
    pub fn progress_controlled(
        &mut self,
        params: &ProgressListParams,
        cancel: &Arc<AtomicBool>,
    ) -> Result<ProgressPage> {
        crate::cancel::check(cancel)?;
        self.connection.busy_timeout(Duration::from_millis(500))?;
        let flag = Arc::clone(cancel);
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        self.connection.progress_handler(
            10_000,
            Some(move || flag.load(Ordering::Acquire) || std::time::Instant::now() >= deadline),
        )?;
        let result = self.progress_inner(params, cancel);
        self.connection.progress_handler(0, None::<fn() -> bool>)?;
        let restored = self.connection.busy_timeout(Duration::from_secs(5));
        crate::cancel::finish(
            cancel,
            result.and_then(|value| {
                restored?;
                Ok(value)
            }),
        )
    }
    fn progress_inner(
        &mut self,
        params: &ProgressListParams,
        cancel: &AtomicBool,
    ) -> Result<ProgressPage> {
        let size = params.page_size.unwrap_or(100);
        if !(1..=500).contains(&size) {
            return Err(invalid("progress page_size must be 1–500"));
        }
        let tx = self.connection.transaction()?;
        let job = get(&tx, params.run_id)?;
        let cursor = if let Some(cursor) = &params.cursor {
            if cursor.len() > 4096 {
                return Err(expired());
            }
            let cursor: Cursor = serde_json::from_str(cursor).map_err(|_| expired())?;
            if cursor.workspace != self.workspace.id()
                || cursor.run != params.run_id
                || cursor.viewer != params.viewer
                || cursor.after > cursor.upper
                || cursor.upper.0 > i64::MAX as u64
            {
                return Err(expired());
            }
            let actual = tx
                .query_row(
                    "SELECT entry_id FROM job_progress WHERE run_id=?1 AND sequence=?2",
                    params![params.run_id.to_string(), cursor.upper.0],
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            if actual.as_deref() != cursor.upper_entry.as_ref().map(Id::to_string).as_deref() {
                return Err(expired());
            }
            cursor
        } else {
            let latest=tx.query_row("SELECT sequence,entry_id FROM job_progress WHERE run_id=?1 ORDER BY sequence DESC LIMIT 1",[params.run_id.to_string()],|r|Ok((U64(r.get(0)?),r.get::<_,String>(1)?))).optional()?;
            let (upper, upper_entry) = if let Some((seq, entry)) = latest {
                (
                    seq,
                    Some(
                        entry
                            .parse()
                            .map_err(|_| corrupt("invalid progress entry identity"))?,
                    ),
                )
            } else {
                (U64(0), None)
            };
            Cursor {
                workspace: self.workspace.id(),
                run: params.run_id,
                viewer: params.viewer,
                upper,
                upper_entry,
                after: U64(0),
            }
        };
        let mut statement=tx.prepare("SELECT sequence,revision,active_ms,games,state FROM job_progress WHERE run_id=?1 AND sequence>?2 AND sequence<=?3 ORDER BY sequence LIMIT ?4")?;
        let mut rows = statement.query(params![
            params.run_id.to_string(),
            cursor.after.0,
            cursor.upper.0,
            size + 1
        ])?;
        let mut samples = Vec::new();
        let mut previous = if cursor.after.0 > 0 {
            let row=tx.query_row("SELECT revision,active_ms,games FROM job_progress WHERE run_id=?1 AND sequence=?2",params![params.run_id.to_string(),cursor.after.0],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).optional()?.ok_or_else(expired)?;
            Some((decimal(&row.0)?, decimal(&row.1)?, decimal(&row.2)?))
        } else {
            None
        };
        while let Some(row) = rows.next()? {
            crate::cancel::check(cancel)?;
            let sample = ProgressSample {
                sequence: U64(row.get(0)?),
                revision: decimal(&row.get::<_, String>(1)?)?,
                checkpointed_active_ms: decimal(&row.get::<_, String>(2)?)?,
                committed_games: decimal(&row.get::<_, String>(3)?)?,
                state: serde_json::from_str(&row.get::<_, String>(4)?)
                    .map_err(|_| corrupt("invalid progress state"))?,
            };
            if sample.revision > job.revision
                || sample.committed_games > job.committed_games
                || job
                    .checkpointed_active_ms
                    .is_some_and(|ms| sample.checkpointed_active_ms > ms)
                || previous.is_some_and(|(revision, ms, games)| {
                    sample.revision < revision
                        || sample.checkpointed_active_ms < ms
                        || sample.committed_games < games
                })
            {
                return Err(corrupt(
                    "progress history is ahead of its job or is not monotonic",
                ));
            }
            previous = Some((
                sample.revision,
                sample.checkpointed_active_ms,
                sample.committed_games,
            ));
            samples.push(sample);
        }
        drop(rows);
        drop(statement);
        let more = samples.len() > size as usize;
        samples.truncate(size as usize);
        let next_cursor = if more {
            let after = samples
                .last()
                .ok_or_else(|| corrupt("missing progress page boundary"))?
                .sequence;
            Some(serde_json::to_string(&Cursor { after, ..cursor })?)
        } else {
            None
        };
        let through_sequence = cursor.upper;
        tx.commit()?;
        let mut warnings=vec!["Operational recorded active time: excludes preparation, queueing, pauses and report generation; this is not deterministic game statistics or total wall time. No new committed point is available during a long in-flight game.".into()];
        if job.checkpointed_active_ms.is_none() {
            warnings.push("Cumulative active time is unknown for this legacy run or a missing execution interval. Historical checkpoints remain valid; missing time is not reconstructed.".into());
        }
        Ok(ProgressPage {
            kind: ProgressPageKind::RunProgress,
            job,
            viewer: params.viewer,
            through_sequence,
            samples,
            next_cursor,
            warnings,
        })
    }
}
fn decimal(text: &str) -> Result<U64> {
    let value = text
        .parse::<u64>()
        .map_err(|_| corrupt("invalid progress counter"))?;
    if value.to_string() != text {
        return Err(corrupt("noncanonical progress counter"));
    }
    Ok(U64(value))
}
fn expired() -> crate::Error {
    WorkspaceError::new(
        ErrorCode::CursorExpired,
        "progress snapshot changed or cursor is invalid; restart paging",
    )
    .into()
}
fn corrupt(message: &str) -> crate::Error {
    WorkspaceError::new(ErrorCode::ArtifactCorrupt, message).into()
}
