//! Rebuildable owner analysis index. SQLite bounds result memory; original
//! bundles remain evidence. No policy or model is called by indexing/querying.
use crate::{
    Result, Workspace,
    artifacts::{ArtifactStore, DecisionRows, VerifiedBundle},
    invalid,
};
use kiln_protocol::workspace::*;
use kiln_sim::experiment::capture::DecisionLog;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::BufReader,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

mod rates;

use crate::sqlite_page::query_page_rows;

#[derive(Debug)]
pub struct QueryIndex<'a> {
    workspace: &'a Workspace,
    connection: Connection,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    scope: String,
    identity: String,
    filter: String,
    revision: String,
    after: String,
}
fn hash(value: &impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
fn expired() -> crate::Error {
    WorkspaceError::new(
        ErrorCode::CursorExpired,
        "query changed; restart with a fresh page",
    )
    .into()
}
fn page_size(size: Option<u32>) -> Result<u32> {
    let size = size.unwrap_or(100);
    if !(1..=500).contains(&size) {
        Err(invalid("page_size must be 1–500"))
    } else {
        Ok(size)
    }
}
fn text_filter(value: Option<&str>) -> Result<()> {
    if value.is_some_and(|s| s.len() > 256) {
        Err(invalid("text filter exceeds 256 bytes"))
    } else {
        Ok(())
    }
}
fn sort(index: u64, config: Id) -> String {
    format!("{index:020}/{config}")
}
fn code(value: &impl Serialize) -> Result<String> {
    serde_json::to_value(value)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid("expected enum label"))
}
const OWN_TURN: &str = "CASE WHEN json_extract(view,'$.winner') IS NOT NULL AND turns>json_extract(view,'$.winner') THEN (turns-1-json_extract(view,'$.winner'))/MAX(1,json_array_length(json_extract(view,'$.seats')))+1 ELSE 0 END";
fn games_where() -> String {
    format!(
        "run=?1 AND (?2 IS NULL OR config=?2) AND (?3='[]' OR outcome IN (SELECT value FROM json_each(?3))) AND (?4 IS NULL OR winner=?4) AND (?5 IS NULL OR turns>=?5) AND (?6 IS NULL OR turns<=?6) AND (?7 IS NULL OR ({OWN_TURN})=?7) AND (?8 IS NULL OR EXISTS(SELECT 1 FROM json_each(games.view,'$.seats') seat WHERE seat.value=?8 AND (?9 IS NULL OR CAST(seat.key AS INTEGER)+1=?9))) AND (?9 IS NULL OR json_array_length(json_extract(view,'$.seats'))>=?9)"
    )
}
impl<'a> QueryIndex<'a> {
    pub fn open(workspace: &'a Workspace) -> Result<Self> {
        let mut connection = Connection::open(workspace.root().join(".kiln/index.sqlite"))?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.pragma_update(None, "cache_size", -2048)?;
        connection.pragma_update(None, "temp_store", "FILE")?;
        connection.pragma_update(Some("temp"), "cache_size", -2048)?;
        let tx = connection.transaction()?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > 3 {
            return Err(invalid(
                "query index belongs to a newer version; rebuild using that version",
            ));
        }
        if version == 0 {
            tx.execute_batch("CREATE TABLE index_runs(run TEXT PRIMARY KEY,revision TEXT NOT NULL);
                CREATE TABLE games(run TEXT NOT NULL,config TEXT NOT NULL,gameidx TEXT NOT NULL,sortkey TEXT NOT NULL,commit_hash TEXT NOT NULL,view TEXT NOT NULL,retention TEXT NOT NULL,turns INTEGER NOT NULL,outcome TEXT NOT NULL,winner TEXT,PRIMARY KEY(run,config,gameidx));
                CREATE UNIQUE INDEX game_order ON games(run,sortkey);
                CREATE INDEX game_filters ON games(run,outcome,turns);
                CREATE TABLE logs(run TEXT NOT NULL,config TEXT NOT NULL,gameidx TEXT NOT NULL,sortkey TEXT NOT NULL,turn INTEGER NOT NULL,category TEXT NOT NULL,kind TEXT NOT NULL,text TEXT NOT NULL,view TEXT NOT NULL,PRIMARY KEY(run,config,gameidx,sortkey));
                CREATE INDEX log_turns ON logs(run,config,gameidx,turn);
                PRAGMA user_version=1;")?;
        }
        if version < 2 {
            tx.execute_batch(
                "CREATE TABLE index_heads(run TEXT PRIMARY KEY,last_seq TEXT NOT NULL);",
            )?;
        }
        if version < 3 {
            tx.execute_batch("ALTER TABLE index_runs ADD COLUMN indexed_games TEXT NOT NULL DEFAULT '0'; UPDATE index_runs SET indexed_games=revision;")?;
            tx.pragma_update(None, "user_version", 3)?;
        }
        tx.commit()?;
        Ok(Self {
            workspace,
            connection,
        })
    }
    pub fn indexed_count(&self, run: Id) -> Result<U64> {
        let value: Option<String> = self
            .connection
            .query_row(
                "SELECT indexed_games FROM index_runs WHERE run=?1",
                [run.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(U64(value
            .as_deref()
            .unwrap_or("0")
            .parse()
            .map_err(|_| invalid("invalid indexed-game count"))?))
    }
    pub fn sync_run(&mut self, run: Id) -> Result<()> {
        self.sync_run_controlled(run, &std::sync::atomic::AtomicBool::new(false))
    }
    pub fn sync_run_controlled(
        &mut self,
        run: Id,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<()> {
        crate::cancel::finish(cancel, self.sync_run_inner(run, cancel))
    }
    fn sync_run_inner(&mut self, run: Id, cancel: &AtomicBool) -> Result<()> {
        crate::cancel::check(cancel)?;
        let registry = self.workspace.registry()?;
        registry.get(run)?;
        let store = ArtifactStore::new(self.workspace);
        let mut after = U64(self
            .connection
            .query_row(
                "SELECT last_seq FROM index_heads WHERE run=?1",
                [run.to_string()],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .as_deref()
            .unwrap_or("0")
            .parse()
            .map_err(|_| invalid("invalid index catch-up position"))?);
        loop {
            crate::cancel::check(cancel)?;
            let rows = registry.evidence_page(run, after)?;
            if rows.is_empty() {
                break;
            }
            for (key, path, expected_hash) in rows {
                crate::cancel::check(cancel)?;
                let bundle =
                    store.verify_directory_controlled(&self.workspace.root().join(path), cancel)?;
                if bundle.commit_hash() != expected_hash {
                    return Err(WorkspaceError::new(
                        ErrorCode::ArtifactCorrupt,
                        "original evidence differs from the committed ledger",
                    )
                    .into());
                }
                self.index_bundle_controlled(&bundle, cancel)?;
                // Advancing after the game transaction is safe: a crash before
                // this checkpoint rechecks the same immutable key exactly once.
                self.connection.execute("INSERT INTO index_heads VALUES(?1,?2) ON CONFLICT(run) DO UPDATE SET last_seq=excluded.last_seq WHERE length(excluded.last_seq)>length(last_seq) OR (length(excluded.last_seq)=length(last_seq) AND excluded.last_seq>last_seq)",params![run.to_string(),key.to_string()])?;
                after = key;
            }
        }
        Ok(())
    }
    /// A whole game's rows become visible atomically. Repeated adoption of
    /// identical original evidence is a cheap no-op, never duplicate rows.
    pub fn index_bundle(&mut self, bundle: &VerifiedBundle) -> Result<()> {
        self.index_bundle_controlled(bundle, &crate::cancel::NEVER)
    }
    pub fn index_bundle_controlled(
        &mut self,
        bundle: &VerifiedBundle,
        cancel: &AtomicBool,
    ) -> Result<()> {
        crate::cancel::finish(cancel, self.index_bundle_inner(bundle, cancel))
    }
    fn index_bundle_inner(&mut self, bundle: &VerifiedBundle, cancel: &AtomicBool) -> Result<()> {
        crate::cancel::check(cancel)?;
        let manifest = bundle.manifest();
        if manifest.failure.is_some() {
            return Ok(());
        }
        if manifest.workspace_id != self.workspace.id() {
            return Err(invalid("index evidence belongs to another workspace"));
        }
        let key = &manifest.key;
        let previous: Option<String> = self
            .connection
            .query_row(
                "SELECT commit_hash FROM games WHERE run=?1 AND config=?2 AND gameidx=?3",
                params![
                    key.run_id.to_string(),
                    key.config_id.to_string(),
                    key.game_index.to_string()
                ],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old) = previous {
            return if old == bundle.commit_hash() {
                Ok(())
            } else {
                Err(WorkspaceError::new(
                    ErrorCode::ArtifactCorrupt,
                    "indexed original evidence changed",
                )
                .into())
            };
        }
        let record = bundle.recorded_game();
        let winner = record.winner.and_then(|w| record.seats.get(w)).cloned();
        let view = GameRowView {
            key: key.clone(),
            config_name: record.config.clone(),
            seed: record.seed.into(),
            seats: record.seats.clone(),
            outcome: record.outcome,
            winner: record
                .winner
                .map(u32::try_from)
                .transpose()
                .map_err(|_| invalid("seat index overflow"))?,
            winner_deck: winner.clone(),
            win_type: record.win_type.clone(),
            turns: record.turns,
            decisions: record.decisions.into(),
            mulligans: record.mulligans.clone(),
            capped: record.capped.clone(),
        };
        let tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Recheck after the writer lease; conflicting evidence is never
        // accepted even if another indexer inserted while this one waited.
        let raced: Option<String> = tx
            .query_row(
                "SELECT commit_hash FROM games WHERE run=?1 AND config=?2 AND gameidx=?3",
                params![
                    key.run_id.to_string(),
                    key.config_id.to_string(),
                    key.game_index.to_string()
                ],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(hash) = raced {
            return if hash == bundle.commit_hash() {
                Ok(())
            } else {
                Err(WorkspaceError::new(
                    ErrorCode::ArtifactCorrupt,
                    "conflicting indexed game evidence",
                )
                .into())
            };
        }
        let reader = zstd::stream::read::Decoder::new(crate::cancel::Reader::new(
            File::open(bundle.directory().join("decisions.jsonl.zst"))?,
            cancel,
        ))?;
        let mut choices = DecisionRows::new(BufReader::new(reader));
        let mut next = choices.next().transpose()?;
        let mut choice_count = 0u64;
        let mut last_end = U64(0);
        let mut row_count = 0u64;
        let emit = |row: LogRowView| -> Result<()> {
            crate::cancel::check(cancel)?;
            tx.execute(
                "INSERT INTO logs VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    key.run_id.to_string(),
                    key.config_id.to_string(),
                    key.game_index.to_string(),
                    format!("{:020}", row.seq.0),
                    row.turn,
                    code(&row.category)?,
                    row.kind,
                    row.text,
                    serde_json::to_string(&row)?
                ],
            )?;
            Ok(())
        };
        let mut emit_choice = |choice: DecisionLog, seq: u64| -> Result<()> {
            if choice.format != "kiln-decision/1"
                || choice.choice_offset.0 != choice_count
                || choice.event_start < last_end
                || choice.event_end < choice.event_start
                || choice.event_end > manifest.event_count
                || choice.player as usize >= record.seats.len()
                || choice.controller as usize >= record.seats.len()
            {
                return Err(invalid("original decision metadata differs"));
            }
            choice_count += 1;
            last_end = choice.event_end;
            emit(LogRowView {
                row_id: format!("d:{}", choice.choice_offset),
                seq: seq.into(),
                turn: choice.turn,
                step: choice.step,
                category: LogCategory::Decision,
                kind: choice.kind,
                text: format!(
                    "Seat {} · decision {}: {} · pilot {}{}",
                    choice.player + 1,
                    choice.decision_id,
                    choice.label,
                    choice.policy,
                    choice
                        .rationale
                        .map_or(String::new(), |r| format!(" · {r}"))
                ),
                rule_refs: choice.rule_refs,
                decision_offset: choice.choice_offset,
                committed: true,
            })
        };
        if manifest.retention == Retention::Detailed {
            ArtifactStore::new(self.workspace).visit_events_controlled(
                bundle,
                cancel,
                |event| {
                    while next.as_ref().is_some_and(|d| d.event_start <= event.seq) {
                        emit_choice(
                            next.take().ok_or_else(|| invalid("missing decision"))?,
                            row_count,
                        )?;
                        row_count = row_count
                            .checked_add(1)
                            .ok_or_else(|| invalid("log sequence overflow"))?;
                        next = choices.next().transpose()?;
                    }
                    emit(LogRowView {
                        row_id: format!("e:{}", event.seq),
                        seq: row_count.into(),
                        turn: event.turn,
                        step: event.step,
                        category: LogCategory::Engine,
                        kind: event.kind,
                        text: format!("{:?}", event.payload),
                        rule_refs: event.rule_refs,
                        decision_offset: event.choice_offset,
                        committed: true,
                    })?;
                    row_count = row_count
                        .checked_add(1)
                        .ok_or_else(|| invalid("log sequence overflow"))?;
                    Ok(())
                },
            )?;
        }
        while let Some(choice) = next.take() {
            emit_choice(choice, row_count)?;
            row_count = row_count
                .checked_add(1)
                .ok_or_else(|| invalid("log sequence overflow"))?;
            next = choices.next().transpose()?;
        }
        if choice_count != manifest.choices.0 {
            return Err(invalid("indexed choice count differs from original"));
        }
        tx.execute(
            "INSERT INTO games VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                key.run_id.to_string(),
                key.config_id.to_string(),
                key.game_index.to_string(),
                sort(key.game_index.0, key.config_id),
                bundle.commit_hash(),
                serde_json::to_string(&view)?,
                code(&manifest.retention)?,
                record.turns,
                code(&record.outcome)?,
                winner
            ],
        )?;
        let old: Option<(String, String)> = tx
            .query_row(
                "SELECT revision,indexed_games FROM index_runs WHERE run=?1",
                [key.run_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (revision, count) = old.unwrap_or_else(|| ("0".into(), "0".into()));
        let revision = revision
            .parse::<u64>()
            .map_err(|_| invalid("invalid index revision"))?
            .checked_add(1)
            .ok_or_else(|| invalid("index revision exhausted"))?;
        let count = count
            .parse::<u64>()
            .map_err(|_| invalid("invalid indexed-game count"))?
            .checked_add(1)
            .ok_or_else(|| invalid("index count exhausted"))?;
        tx.execute("INSERT INTO index_runs(run,revision,indexed_games) VALUES(?1,?2,?3) ON CONFLICT(run) DO UPDATE SET revision=excluded.revision,indexed_games=excluded.indexed_games",params![key.run_id.to_string(),revision.to_string(),count.to_string()])?;
        crate::cancel::check(cancel)?;
        tx.commit()?;
        Ok(())
    }
    /// Resolve one committed original without walking a result-page cursor.
    pub fn game_controlled(
        &mut self,
        params: &GameGetParams,
        cancel: &AtomicBool,
    ) -> Result<GameRowView> {
        crate::cancel::check(cancel)?;
        self.connection.busy_timeout(Duration::from_millis(500))?;
        let result = (|| {
            let key = &params.game;
            let evidence = self
                .workspace
                .registry()?
                .committed_game(key)?
                .ok_or_else(|| {
                    WorkspaceError::new(ErrorCode::NotFound, "game has not been committed")
                })?;
            let cached: Option<(String, Option<String>)> = self
                .connection
                .query_row(
                    "SELECT commit_hash,CASE WHEN length(CAST(view AS BLOB))<=4194304 THEN view ELSE NULL END FROM games WHERE run=?1 AND config=?2 AND gameidx=?3",
                    params![
                        key.run_id.to_string(),
                        key.config_id.to_string(),
                        key.game_index.to_string()
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((hash, view)) = cached else {
                let mut error = WorkspaceError::new(
                    ErrorCode::ResourceLimit,
                    "original game is committed but its index is not ready; call indexes.ensure",
                );
                error.retryable = true;
                return Err(error.into());
            };
            if hash != evidence.1 {
                return Err(WorkspaceError::new(
                    ErrorCode::ArtifactCorrupt,
                    "cached game differs from authoritative evidence",
                )
                .into());
            }
            let view = view.ok_or_else(|| {
                WorkspaceError::new(
                    ErrorCode::ResourceLimit,
                    "one indexed game exceeds the 4 MiB row budget",
                )
            })?;
            let row: GameRowView = serde_json::from_str(&view).map_err(|_| {
                WorkspaceError::new(ErrorCode::ArtifactCorrupt, "cached game row is malformed")
            })?;
            if row.key != *key {
                return Err(WorkspaceError::new(
                    ErrorCode::ArtifactCorrupt,
                    "cached game key differs from requested original",
                )
                .into());
            }
            Ok(row)
        })();
        crate::cancel::finish(cancel, result)
    }
    pub fn games(&mut self, params: &GamesListParams) -> Result<GamesPage> {
        self.games_controlled(params, &Arc::new(AtomicBool::new(false)))
    }
    pub fn games_controlled(
        &mut self,
        params: &GamesListParams,
        cancel: &Arc<AtomicBool>,
    ) -> Result<GamesPage> {
        crate::cancel::check(cancel)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        let control = Arc::clone(cancel);
        self.connection.busy_timeout(Duration::from_millis(500))?;
        self.connection.progress_handler(
            10000,
            Some(move || control.load(Ordering::Acquire) || std::time::Instant::now() >= deadline),
        )?;
        let result = self.games_inner(params, cancel);
        self.connection.progress_handler(0, None::<fn() -> bool>)?;
        crate::cancel::finish(cancel, result)
    }
    fn games_inner(&mut self, params: &GamesListParams, cancel: &AtomicBool) -> Result<GamesPage> {
        let size = page_size(params.page_size)?;
        text_filter(params.winner_deck.as_deref())?;
        validate_participants(params)?;
        let mut filters = params.clone();
        filters.cursor = None;
        filters.page_size = None;
        let filter = hash(&filters)?;
        let tx = self.connection.transaction()?;
        let revision: String = tx
            .query_row(
                "SELECT revision FROM index_runs WHERE run=?1",
                [params.run_id.to_string()],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_else(|| "0".into());
        let indexed_games = U64(tx
            .query_row(
                "SELECT indexed_games FROM index_runs WHERE run=?1",
                [params.run_id.to_string()],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .as_deref()
            .unwrap_or("0")
            .parse()
            .map_err(|_| invalid("invalid index count"))?);
        let job = self.workspace.registry()?.get(params.run_id)?;
        if indexed_games > job.committed_games {
            return Err(WorkspaceError::new(ErrorCode::ArtifactCorrupt,"derived index is ahead of restored registry; recover original run artifacts before querying").into());
        }
        let after = read_cursor(
            params.cursor.as_deref(),
            "games",
            &params.run_id.to_string(),
            &filter,
            &revision,
        )?;
        let outcomes = serde_json::to_string(&params.outcomes)?;
        let where_sql = games_where();
        let total = U64(tx.query_row(
            &format!("SELECT COUNT(*) FROM games WHERE {where_sql}"),
            params![
                params.run_id.to_string(),
                params.config_id.map(|c| c.to_string()),
                outcomes,
                params.winner_deck,
                params.min_turn,
                params.max_turn,
                params.winner_own_turn,
                params.participant_deck,
                params.participant_seat,
            ],
            |r| r.get(0),
        )?);
        let mut stmt=tx.prepare(&format!("SELECT view,sortkey FROM games WHERE {where_sql} AND sortkey>?10 ORDER BY sortkey LIMIT ?11"))?;
        let (mut rows, returned_size) = query_page_rows(
            &mut stmt,
            params![
                params.run_id.to_string(),
                params.config_id.map(|c| c.to_string()),
                outcomes,
                params.winner_deck,
                params.min_turn,
                params.max_turn,
                params.winner_own_turn,
                params.participant_deck,
                params.participant_seat,
                after,
                size + 1
            ],
            size,
            cancel,
        )?;
        drop(stmt);
        let next_cursor = next_cursor(
            &mut rows,
            returned_size,
            "games",
            &params.run_id.to_string(),
            &filter,
            &revision,
        )?;
        let rows = rows
            .into_iter()
            .map(|(row, _)| {
                crate::cancel::check(cancel)?;
                serde_json::from_str(&row).map_err(Into::into)
            })
            .collect::<Result<_>>()?;
        tx.commit()?;
        Ok(GamesPage {
            run_id: params.run_id,
            indexed_games: Some(indexed_games),
            run_committed_games: Some(job.committed_games),
            index_complete: Some(indexed_games == job.committed_games),
            viewer: params.viewer,
            revision: U64(revision
                .parse()
                .map_err(|_| invalid("invalid index revision"))?),
            total,
            rows,
            next_cursor,
        })
    }
    pub fn chart(&mut self, params: &ChartQueryParams) -> Result<ChartView> {
        self.chart_controlled(params, &Arc::new(AtomicBool::new(false)))
    }
    pub fn chart_controlled(
        &mut self,
        params: &ChartQueryParams,
        cancel: &Arc<AtomicBool>,
    ) -> Result<ChartView> {
        crate::cancel::check(cancel)?;
        if params.chart_id.uses_saved_report() {
            return crate::reports::chart_controlled(self.workspace, params, cancel);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        let control = Arc::clone(cancel);
        self.connection.busy_timeout(Duration::from_millis(500))?;
        self.connection.progress_handler(
            10000,
            Some(move || control.load(Ordering::Acquire) || std::time::Instant::now() >= deadline),
        )?;
        let result = self.chart_inner(params);
        self.connection.progress_handler(0, None::<fn() -> bool>)?;
        crate::cancel::finish(cancel, result)
    }
    fn chart_inner(&mut self, params: &ChartQueryParams) -> Result<ChartView> {
        let filters = &params.filters;
        if filters.cursor.is_some() || filters.page_size.is_some() {
            return Err(invalid("chart filters must omit cursor/page_size"));
        }
        text_filter(filters.winner_deck.as_deref())?;
        validate_participants(filters)?;
        let config = filters
            .config_id
            .ok_or_else(|| invalid("select one configuration for a statistical chart"))?;
        let registry = self.workspace.registry()?;
        let frozen = registry.inputs(filters.run_id)?;
        if !crate::registry::configuration_names(&frozen.spec)
            .iter()
            .any(|name| crate::artifacts::configuration_id(filters.run_id, name) == config)
        {
            return Err(invalid("chart configuration is outside the frozen run"));
        }
        let tx = self.connection.transaction()?;
        let revision = U64(tx
            .query_row(
                "SELECT revision FROM index_runs WHERE run=?1",
                [filters.run_id.to_string()],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .as_deref()
            .unwrap_or("0")
            .parse()
            .map_err(|_| invalid("invalid index revision"))?);
        let indexed_games = U64(tx
            .query_row(
                "SELECT indexed_games FROM index_runs WHERE run=?1",
                [filters.run_id.to_string()],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .as_deref()
            .unwrap_or("0")
            .parse()
            .map_err(|_| invalid("invalid index count"))?);
        let job = registry.get(filters.run_id)?;
        if indexed_games > job.committed_games {
            return Err(WorkspaceError::new(ErrorCode::ArtifactCorrupt,"derived index is ahead of restored registry; recover original run artifacts before querying").into());
        }
        if params.revision.is_some_and(|expected| expected != revision) {
            return Err(expired());
        }
        let mut result=ChartView {chart_id:params.chart_id,run_id:filters.run_id,config_id:config,viewer:filters.viewer,revision,availability:ChartAvailability::Available,report_error:None,report_cancel_requested:false,completeness:if job.state==JobState::Complete {ChartCompleteness::Final}else{ChartCompleteness::Preliminary},unit:"fraction_of_observations".into(),method:"exact committed outcome counts".into(),run_committed_games:job.committed_games,run_planned_games:job.planned_games,failed_attempts_run:registry.failed_attempt_count(filters.run_id)?,sample_count:U64(0),points:vec![],warnings:vec!["Failed execution attempts are excluded. Caps are separate outcomes; do not count them as losses.".into()]};
        if indexed_games < job.committed_games {
            result.completeness = ChartCompleteness::Preliminary;
            result.warnings.push(format!("Index is catching up: {indexed_games} of {} committed run games indexed; this chart is preliminary",job.committed_games));
        }
        if matches!(params.chart_id, ChartId::DeckWinRate | ChartId::SeatWinRate) {
            let result = rates::chart(&tx, params, &frozen.spec, result)?;
            tx.commit()?;
            return Ok(result);
        }
        if params.chart_id == ChartId::WinTurnHistogram {
            result.method="exact winning-deck own-turn counts: floor((global_turn - 1 - winning_seat) / seats) + 1, or zero before its first turn".into();
            if frozen.spec.mode == kiln_protocol::spec::Mode::OpeningHands {
                result.availability = ChartAvailability::NotApplicable;
                return Ok(result);
            }
            if !frozen.spec.metrics.game_shape {
                result.availability = ChartAvailability::NotRecorded;
                return Ok(result);
            }
        }
        let outcomes = serde_json::to_string(&filters.outcomes)?;
        let where_sql = games_where();
        let sql = match params.chart_id {
            ChartId::OutcomeCounts => format!(
                "SELECT outcome,'all',COUNT(*) FROM games WHERE {where_sql} GROUP BY outcome ORDER BY outcome LIMIT 501"
            ),
            ChartId::WinTurnHistogram => format!(
                "SELECT CAST(({OWN_TURN}) AS TEXT),winner,COUNT(*) FROM games WHERE {where_sql} AND outcome='win' AND json_extract(view,'$.winner') IS NOT NULL GROUP BY winner,({OWN_TURN}) ORDER BY winner,({OWN_TURN}) LIMIT 501"
            ),
            ChartId::DeckWinRate
            | ChartId::SeatWinRate
            | ChartId::Mulligans
            | ChartId::OpeningFeatures
            | ChartId::PairedDelta
            | ChartId::LossDestinations => {
                unreachable!("rate chart dispatched above")
            }
        };
        let mut stmt = tx.prepare(&sql)?;
        let rows = stmt
            .query_map(
                params![
                    filters.run_id.to_string(),
                    config.to_string(),
                    outcomes,
                    filters.winner_deck,
                    filters.min_turn,
                    filters.max_turn,
                    filters.winner_own_turn,
                    filters.participant_deck,
                    filters.participant_seat,
                ],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, u64>(2)?,
                    ))
                },
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        if rows.len() > 500 {
            return Err(WorkspaceError::new(
                ErrorCode::ResourceLimit,
                "more than 500 chart bins; narrow the turn/deck filters",
            )
            .into());
        }
        let total = rows.iter().try_fold(0u64, |n, (_, _, count)| {
            n.checked_add(*count)
                .ok_or_else(|| invalid("chart count overflow"))
        })?;
        result.sample_count = total.into();
        for (label, series, count) in rows {
            let mut drilldown = filters.clone();
            match params.chart_id {
                ChartId::OutcomeCounts => {
                    drilldown.outcomes = vec![serde_json::from_value(serde_json::Value::String(
                        label.clone(),
                    ))?];
                }
                ChartId::WinTurnHistogram => {
                    drilldown.outcomes = vec![kiln_protocol::Outcome::Win];
                    drilldown.winner_deck = Some(series.clone());
                    drilldown.winner_own_turn =
                        Some(label.parse().map_err(|_| invalid("invalid own-turn bin"))?);
                }
                ChartId::DeckWinRate
                | ChartId::SeatWinRate
                | ChartId::Mulligans
                | ChartId::OpeningFeatures
                | ChartId::PairedDelta
                | ChartId::LossDestinations => {
                    unreachable!("rate chart dispatched above")
                }
            }
            result.points.push(ChartPoint {
                label,
                series,
                count: count.into(),
                fraction: (total > 0).then_some(count as f64 / total as f64),
                denominator: None,
                excluded: None,
                ci95: None,
                games_filter: Some(drilldown),
            });
        }
        tx.commit()?;
        Ok(result)
    }
    pub fn logs(&mut self, params: &LogsPageParams) -> Result<LogsPage> {
        self.logs_controlled(params, &Arc::new(AtomicBool::new(false)))
    }
    pub fn logs_controlled(
        &mut self,
        params: &LogsPageParams,
        cancel: &Arc<AtomicBool>,
    ) -> Result<LogsPage> {
        crate::cancel::check(cancel)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        let control = Arc::clone(cancel);
        self.connection.busy_timeout(Duration::from_millis(500))?;
        self.connection.progress_handler(
            10000,
            Some(move || control.load(Ordering::Acquire) || std::time::Instant::now() >= deadline),
        )?;
        let result = self.logs_inner(params, cancel);
        self.connection.progress_handler(0, None::<fn() -> bool>)?;
        crate::cancel::finish(cancel, result)
    }
    fn logs_inner(&mut self, params: &LogsPageParams, cancel: &AtomicBool) -> Result<LogsPage> {
        let size = page_size(params.page_size)?;
        text_filter(params.search.as_deref())?;
        text_filter(params.kind.as_deref())?;
        text_filter(params.step.as_deref())?;
        let mut filters = params.clone();
        filters.cursor = None;
        filters.page_size = None;
        let filter = hash(&filters)?;
        let key = &params.game;
        let identity = hash(key)?;
        let tx = self.connection.transaction()?;
        let entry: Option<(String, String)> = tx
            .query_row(
                "SELECT commit_hash,retention FROM games WHERE run=?1 AND config=?2 AND gameidx=?3",
                params![
                    key.run_id.to_string(),
                    key.config_id.to_string(),
                    key.game_index.to_string()
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let evidence = self
            .workspace
            .registry()?
            .committed_game(key)?
            .ok_or_else(|| {
                WorkspaceError::new(ErrorCode::NotFound, "game has not been committed")
            })?;
        let Some((commit_hash, retention)) = entry else {
            let mut error = WorkspaceError::new(
                ErrorCode::ResourceLimit,
                "original game is committed but its log index is not ready; call indexes.ensure",
            );
            error.retryable = true;
            return Err(error.into());
        };
        if commit_hash != evidence.1 {
            return Err(WorkspaceError::new(
                ErrorCode::ArtifactCorrupt,
                "cached game differs from authoritative evidence",
            )
            .into());
        }
        let after = read_cursor(
            params.cursor.as_deref(),
            "logs",
            &identity,
            &filter,
            &commit_hash,
        )?;
        let category = params.category.as_ref().map(code).transpose()?;
        let search = params.search.as_ref().map(|s| {
            format!(
                "%{}%",
                s.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            )
        });
        let where_sql = "run=?1 AND config=?2 AND gameidx=?3 AND (?4 IS NULL OR category=?4) AND (?5 IS NULL OR kind=?5) AND (?6 IS NULL OR text LIKE ?6 ESCAPE '\\') AND (?7 IS NULL OR turn>=?7) AND (?8 IS NULL OR turn<=?8) AND (?9 IS NULL OR json_extract(view,'$.step')=?9)";
        let total = U64(tx.query_row(
            &format!("SELECT COUNT(*) FROM logs WHERE {where_sql}"),
            params![
                key.run_id.to_string(),
                key.config_id.to_string(),
                key.game_index.to_string(),
                category,
                params.kind,
                search,
                params.min_turn,
                params.max_turn,
                params.step
            ],
            |r| r.get(0),
        )?);
        let mut stmt=tx.prepare(&format!("SELECT view,sortkey FROM logs WHERE {where_sql} AND sortkey>?10 ORDER BY sortkey LIMIT ?11"))?;
        let (mut rows, returned_size) = query_page_rows(
            &mut stmt,
            params![
                key.run_id.to_string(),
                key.config_id.to_string(),
                key.game_index.to_string(),
                category,
                params.kind,
                search,
                params.min_turn,
                params.max_turn,
                params.step,
                after,
                size + 1
            ],
            size,
            cancel,
        )?;
        drop(stmt);
        let next_cursor = next_cursor(
            &mut rows,
            returned_size,
            "logs",
            &identity,
            &filter,
            &commit_hash,
        )?;
        let rows = rows
            .into_iter()
            .map(|(row, _)| {
                crate::cancel::check(cancel)?;
                serde_json::from_str(&row).map_err(Into::into)
            })
            .collect::<Result<_>>()?;
        tx.commit()?;
        Ok(LogsPage {
            game: key.clone(),
            viewer: params.viewer,
            commit_hash,
            events: if retention == "detailed" {
                EventAvailability::Stored
            } else {
                EventAvailability::NotStored
            },
            total,
            rows,
            next_cursor,
        })
    }
}
fn read_cursor(
    cursor: Option<&str>,
    scope: &str,
    identity: &str,
    filter: &str,
    revision: &str,
) -> Result<String> {
    let Some(value) = cursor else {
        return Ok(String::new());
    };
    if value.len() > 4096 {
        return Err(expired());
    }
    let cursor: Cursor = serde_json::from_str(value).map_err(|_| expired())?;
    if cursor.scope != scope
        || cursor.identity != identity
        || cursor.filter != filter
        || cursor.revision != revision
    {
        return Err(expired());
    }
    Ok(cursor.after)
}
fn next_cursor(
    rows: &mut Vec<(String, String)>,
    size: u32,
    scope: &str,
    identity: &str,
    filter: &str,
    revision: &str,
) -> Result<Option<String>> {
    if rows.len() <= size as usize {
        return Ok(None);
    }
    rows.truncate(size as usize);
    let after = rows.last().ok_or_else(expired)?.1.clone();
    Ok(Some(serde_json::to_string(&Cursor {
        scope: scope.into(),
        identity: identity.into(),
        filter: filter.into(),
        revision: revision.into(),
        after,
    })?))
}

fn validate_participants(filters: &GamesListParams) -> Result<()> {
    text_filter(filters.participant_deck.as_deref())?;
    if filters.participant_seat == Some(0) {
        return Err(invalid(
            "participant_seat is one-based and must be positive",
        ));
    }
    Ok(())
}
