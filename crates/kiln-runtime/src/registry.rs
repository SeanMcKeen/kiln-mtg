//! Transactional job intent, deduplication and evidence adoption. The shared
//! executor and future service drive the same checked state transitions.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use kiln_protocol::{
    Spec,
    spec::PolicySpec,
    workspace::{
        EngineIdentity, ErrorCode, ExecutionProfile, Id, Job, JobState, ReportStatus, U64,
        WorkspaceError,
    },
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    Result, Workspace,
    artifacts::{ArtifactStore, configuration_id},
    invalid, new_id,
};

mod progress;
const SCHEMA_VERSION: i64 = 5;

/// Content copied by the caller before submission, never live filesystem
/// references. Card legality/engine preparation belongs to W03/W04.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSnapshot {
    pub spec: Spec,
    pub decks: BTreeMap<String, String>,
    pub playbooks: BTreeMap<String, String>,
    pub identity: EngineIdentity,
}

impl InputSnapshot {
    pub fn content_hash(&self) -> Result<String> {
        crate::json_hash::hash(self)
    }

    /// Check the saved input/profile identity before preparing execution.
    pub fn check_job_controlled(&self, job: &Job, cancel: &AtomicBool) -> Result<()> {
        crate::cancel::check(cancel)?;
        let profile = kiln_protocol::workspace::ExecutionProfile {
            worker_slots: job.profile.worker_slots,
            retention: job.profile.retention,
            billing_route: job.profile.billing_route,
        };
        let digest = crate::json_hash::hash_controlled(&(self, &profile), cancel)?;
        if self.identity != job.identity
            || digest != job.input_hash
            || planned_games(&self.spec)
                .map_err(|_| artifact_corrupt("frozen planned-game count is invalid"))?
                != job.planned_games.0
        {
            return Err(artifact_corrupt(
                "frozen input/profile differs from saved job identity or planned count",
            ));
        }
        Ok(())
    }

    pub(crate) fn validate(&self) -> Result<()> {
        let resolved =
            kiln_protocol::validate(self.spec.clone()).map_err(|e| invalid(e.to_string()))?;
        if resolved.spec != self.spec {
            return Err(invalid(
                "snapshot spec must be normalized with kiln_protocol::load_spec before submission",
            ));
        }
        for (name, policy) in &self.spec.policies {
            reject_api(policy, &format!("policies.{name}"))?;
        }
        if [
            &self.identity.engine_version,
            &self.identity.build_hash,
            &self.identity.card_db_hash,
            &self.identity.pool_hash,
        ]
        .into_iter()
        .any(String::is_empty)
        {
            return Err(invalid("engine/data identities must be supplied"));
        }
        for deck in &self.spec.decks {
            if let kiln_protocol::spec::DeckSource::File(path) = &deck.source
                && !self.decks.contains_key(path)
            {
                return Err(invalid(format!("missing frozen deck input: {path}")));
            }
        }
        for policy in self.spec.policies.values() {
            require_playbooks(policy, &self.playbooks)?;
        }
        let names = configuration_names(&self.spec);
        if names.iter().collect::<BTreeSet<_>>().len() != names.len() {
            return Err(invalid("configuration labels must be unique"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmitJob {
    pub name: String,
    pub input: InputSnapshot,
    pub profile: ExecutionProfile,
}

impl SubmitJob {
    /// Execution identity covers the profile as well as copied inputs.
    /// Display labels are metadata; they do not alter game input identity.
    pub fn input_hash(&self) -> Result<String> {
        self.input_hash_controlled(&crate::cancel::NEVER)
    }

    pub fn input_hash_controlled(&self, cancel: &AtomicBool) -> Result<String> {
        crate::json_hash::hash_controlled(&(&self.input, &self.profile), cancel)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobAction {
    Start,
    Pause,
    /// Internal executor admission pause, issued only between game batches.
    PauseForStorage {
        reason: String,
    },
    Drained,
    Cancel,
    Stopped,
    Resume {
        identity: EngineIdentity,
    },
    Progress {
        committed_games: U64,
    },
    Complete,
    Fail {
        reason: String,
        recoverable: bool,
    },
    Report {
        status: ReportStatus,
    },
    ReportFailure {
        error: WorkspaceError,
    },
    ReportCancel,
    RecordActiveTime {
        elapsed_ms: U64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobMutation {
    pub run_id: Id,
    pub expected_revision: U64,
    pub action: JobAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactReconciliation {
    pub job: Job,
    pub newly_indexed_games: u64,
    pub failed_attempts: u64,
}

#[derive(Debug)]
pub struct Registry<'workspace> {
    connection: Connection,
    workspace: &'workspace Workspace,
}

impl<'workspace> Registry<'workspace> {
    pub(crate) fn open(workspace: &'workspace Workspace) -> Result<Self> {
        let mut connection = Connection::open(workspace.root().join(".kiln/registry.sqlite"))?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        // Ordinary connections need no schema write lease after migration.
        // Keep read queries out of the control writer's critical path.
        let current: i64 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if current == SCHEMA_VERSION {
            let id: String = connection.query_row("SELECT id FROM workspaces", [], |r| r.get(0))?;
            if id != workspace.id().to_string() {
                return Err(WorkspaceError::new(
                    ErrorCode::VersionMismatch,
                    "registry belongs to a different workspace",
                )
                .into());
            }
            return Ok(Self {
                connection,
                workspace,
            });
        }
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(WorkspaceError::new(
                ErrorCode::VersionMismatch,
                "registry was created by a newer Kiln version",
            )
            .into());
        }
        if version == 0 {
            tx.execute_batch(
                "CREATE TABLE workspaces(id TEXT PRIMARY KEY, format_version INTEGER NOT NULL);
                 CREATE TABLE jobs(id TEXT PRIMARY KEY, data TEXT NOT NULL, input TEXT NOT NULL);
                 CREATE TABLE mutations(caller_id TEXT NOT NULL, key TEXT NOT NULL, request_hash TEXT NOT NULL,
                    response_json TEXT NOT NULL, PRIMARY KEY(caller_id,key));
                 CREATE TABLE job_transitions(run_id TEXT NOT NULL REFERENCES jobs(id), revision TEXT NOT NULL,
                    state TEXT NOT NULL, reason TEXT, PRIMARY KEY(run_id,revision));",
            )?;
            tx.execute(
                "INSERT INTO workspaces(id,format_version) VALUES(?1,1)",
                [workspace.id().to_string()],
            )?;
        }
        if version < 5 {
            // Install before the v1 opening-count migration can append a row.
            // SQLite updates the historical identifiers without decoding jobs.
            tx.execute_batch(
                "ALTER TABLE job_transitions ADD COLUMN transition_id TEXT;
                UPDATE job_transitions SET transition_id=lower(hex(randomblob(16)));
                CREATE UNIQUE INDEX transition_identity ON job_transitions(transition_id);",
            )?;
        }
        if version < 2 {
            tx.execute_batch(
                "CREATE TABLE committed_evidence(run_id TEXT NOT NULL REFERENCES jobs(id), config_id TEXT NOT NULL,
                   game_index TEXT NOT NULL, commit_hash TEXT NOT NULL, relative_path TEXT NOT NULL,
                   PRIMARY KEY(run_id,config_id,game_index));
                 CREATE TABLE failed_attempts(run_id TEXT NOT NULL REFERENCES jobs(id), config_id TEXT NOT NULL,
                   game_index TEXT NOT NULL, attempt_id TEXT NOT NULL, commit_hash TEXT NOT NULL, relative_path TEXT NOT NULL,
                   PRIMARY KEY(run_id,config_id,game_index,attempt_id));",
            )?;
            // W02 assumed one opening-hand configuration. Actual preparation
            // creates one per deck; migrate frozen metadata without changing
            // the original deduplicated responses to earlier requests.
            let mut after = None;
            loop {
                let rows = job_text_page(&tx, after.as_deref(), true)?;
                if rows.is_empty() {
                    break;
                }
                for raw in rows {
                    let mut job = checked_job(&raw)?;
                    let frozen: InputSnapshot =
                        serde_json::from_str(raw.input.as_deref().ok_or_else(|| {
                            artifact_corrupt("migration is missing frozen inputs")
                        })?)?;
                    let planned = planned_games(&frozen.spec)?;
                    if job.planned_games.0 != planned {
                        job.planned_games = U64(planned);
                        job.revision = increment(job.revision)?;
                        save(&tx, &job)?;
                    }
                    after = Some(raw.id);
                }
            }
        }
        if version < 3 {
            tx.execute_batch("CREATE TABLE validation_tokens(token TEXT PRIMARY KEY,caller TEXT NOT NULL,expires TEXT NOT NULL,request TEXT NOT NULL,input_hash TEXT NOT NULL,UNIQUE(caller,input_hash));")?;
        }
        if version < 4 {
            tx.execute_batch("CREATE TABLE job_progress(sequence INTEGER PRIMARY KEY AUTOINCREMENT,run_id TEXT NOT NULL REFERENCES jobs(id),entry_id TEXT NOT NULL UNIQUE,revision TEXT NOT NULL,active_ms TEXT NOT NULL,games TEXT NOT NULL,state TEXT NOT NULL); CREATE INDEX progress_run ON job_progress(run_id,sequence);")?;
        }
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        let id: String = tx.query_row("SELECT id FROM workspaces", [], |row| row.get(0))?;
        if id != workspace.id().to_string() {
            return Err(WorkspaceError::new(
                ErrorCode::VersionMismatch,
                "registry belongs to a different workspace",
            )
            .into());
        }
        tx.commit()?;
        Ok(Self {
            connection,
            workspace,
        })
    }

    /// Mutations and their returned response commit in the same transaction.
    /// Retrying after a lost reply returns the original response, even when
    /// the job has subsequently progressed to another revision.
    pub fn submit(&mut self, caller: &str, key: &str, request: &SubmitJob) -> Result<Job> {
        check_key(caller, key)?;
        let request_hash = crate::json_hash::hash(&("submit", request))?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(job) = prior(&tx, caller, key, &request_hash)? {
            return Ok(job);
        }
        let job = insert_job(&tx, self.workspace.id(), request)?;
        remember(&tx, caller, key, &request_hash, &job)?;
        tx.commit()?;
        Ok(job)
    }

    /// Frozen validation content survives service restart until its expiry.
    pub fn pin_submission(
        &mut self,
        caller: &str,
        prepared: crate::executor::PreparedSubmission,
    ) -> Result<kiln_protocol::workspace::SpecValidationResult> {
        check_key(caller, "validation")?;
        prepared.request.input.validate()?;
        let expires = unix_now()?
            .checked_add(600)
            .ok_or_else(|| invalid("expiry overflow"))?;
        let input_hash = prepared.request.input_hash()?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let token = tx
            .query_row(
                "SELECT token FROM validation_tokens WHERE caller=?1 AND input_hash=?2",
                params![caller, input_hash],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .unwrap_or_else(|| new_id().to_string());
        tx.execute("INSERT INTO validation_tokens VALUES(?1,?2,?3,?4,?5) ON CONFLICT(token) DO UPDATE SET expires=excluded.expires,request=excluded.request",params![token,caller,expires.to_string(),serde_json::to_string(&prepared.request)?,input_hash])?;
        tx.commit()?;
        Ok(kiln_protocol::workspace::SpecValidationResult {
            validation_token: token,
            input_hash: prepared.request.input_hash()?,
            submitted_spec_hash: prepared.submitted_spec_hash,
            execution_spec_hash: prepared.execution_spec_hash,
            identity: prepared.request.input.identity,
            profile: prepared.request.profile,
            warnings: prepared.warnings,
            expires_at_unix: expires.into(),
        })
    }

    /// Keep the small stable token mapping for idempotent retries, but release
    /// expired copied input text. Explicit revalidation renews the same handle.
    pub fn expire_validation_inputs(&mut self) -> Result<usize> {
        let now = unix_now()?.to_string();
        Ok(self.connection.execute("UPDATE validation_tokens SET request='' WHERE request!='' AND (length(expires)<length(?1) OR (length(expires)=length(?1) AND expires<=?1))",[now])?)
    }

    pub fn submit_validated(
        &mut self,
        caller: &str,
        params: &kiln_protocol::workspace::JobSubmitParams,
        installed_identity: &EngineIdentity,
    ) -> Result<Job> {
        check_key(caller, &params.idempotency_key)?;
        let digest = crate::json_hash::hash(&("validated_submit", params))?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Deduplication precedes token expiry, so an uncertain acknowledged
        // submission can always recover its original response after restart.
        if let Some(job) = prior(&tx, caller, &params.idempotency_key, &digest)? {
            return Ok(job);
        }
        let pinned: Option<(String, String, String)> = tx
            .query_row(
                "SELECT caller,expires,request FROM validation_tokens WHERE token=?1",
                [&params.validation_token],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (owner, expires, request) =
            pinned.ok_or_else(|| invalid("validation token is missing; validate again"))?;
        let expires = expires
            .parse::<u64>()
            .map_err(|_| invalid("invalid token expiry"))?;
        if owner != caller || unix_now()? >= expires {
            return Err(invalid(
                "validation token expired or belongs to another caller",
            ));
        }
        let request: SubmitJob = serde_json::from_str(&request)?;
        if request.input.identity != *installed_identity {
            return Err(WorkspaceError::new(
                ErrorCode::VersionMismatch,
                "installed engine/data differs from pinned validation; validate again",
            )
            .into());
        }
        if request.profile.worker_slots > self.workspace.workers().capacity() {
            return Err(WorkspaceError::new(
                ErrorCode::ResourceLimit,
                "pinned worker slots exceed the current workspace budget",
            )
            .into());
        }
        if request.profile != params.profile || request.input_hash()? != params.input_hash {
            return Err(invalid("submission differs from pinned validation"));
        }
        let job = insert_job(&tx, self.workspace.id(), &request)?;
        remember(&tx, caller, &params.idempotency_key, &digest, &job)?;
        tx.commit()?;
        Ok(job)
    }

    pub fn list(
        &mut self,
        params: &kiln_protocol::workspace::JobsListParams,
    ) -> Result<kiln_protocol::workspace::JobsPage> {
        self.list_controlled(params, &Arc::new(AtomicBool::new(false)))
    }

    /// Read on an independent connection so list scans never occupy the
    /// service's command dispatcher. Keep the original API for local callers.
    pub fn list_controlled(
        &mut self,
        params: &kiln_protocol::workspace::JobsListParams,
        cancel: &Arc<AtomicBool>,
    ) -> Result<kiln_protocol::workspace::JobsPage> {
        crate::cancel::check(cancel)?;
        self.connection.busy_timeout(Duration::from_millis(500))?;
        let flag = Arc::clone(cancel);
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        self.connection.progress_handler(
            10_000,
            Some(move || flag.load(Ordering::Acquire) || std::time::Instant::now() >= deadline),
        )?;
        let result = self.list_inner(params, cancel);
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

    fn list_inner(
        &mut self,
        params: &kiln_protocol::workspace::JobsListParams,
        cancel: &AtomicBool,
    ) -> Result<kiln_protocol::workspace::JobsPage> {
        let size = params.page_size.unwrap_or(100);
        if !(1..=500).contains(&size) {
            return Err(invalid("page_size must be 1–500"));
        }
        // The state enum is small; bound redundant caller entries too.
        if params.states.len() > 32 {
            return Err(invalid("at most 32 job-state filter entries are accepted"));
        }
        let mut states: Vec<_> = params
            .states
            .iter()
            .map(serde_json::to_string)
            .collect::<std::result::Result<_, _>>()?;
        states.sort();
        states.dedup();
        let filter = states.join(",");
        let states_json = format!("[{filter}]");
        let tx = self.connection.transaction()?;
        let head = tx
            .query_row(
                "SELECT rowid,transition_id FROM job_transitions ORDER BY rowid DESC LIMIT 1",
                [],
                |row| Ok((U64(row.get(0)?), row.get::<_, String>(1)?)),
            )
            .optional()?;
        let (revision, anchor) = head.map_or((U64(0), None), |(revision, anchor)| {
            (revision, Some(anchor))
        });
        let after = if let Some(cursor) = &params.cursor {
            if cursor.len() > 4096 {
                return Err(jobs_cursor_expired());
            }
            let c: JobsCursor = serde_json::from_str(cursor).map_err(|_| jobs_cursor_expired())?;
            if c.workspace_id != self.workspace.id()
                || c.revision != revision
                || c.anchor != anchor
                || c.filter != filter
            {
                return Err(WorkspaceError::new(
                    ErrorCode::CursorExpired,
                    "jobs changed; restart pagination",
                )
                .into());
            }
            c.after
        } else {
            String::new()
        };
        let (mut rows, returned_size) = {
            let mut statement = tx.prepare("SELECT data,id FROM jobs WHERE id>?1 AND (?2='[]' OR json_extract(data,'$.state') IN (SELECT value FROM json_each(?2))) ORDER BY id LIMIT ?3")?;
            crate::sqlite_page::query_page_rows(
                &mut statement,
                params![after, states_json, size + 1],
                size,
                cancel,
            )?
        };
        let more = rows.len() > returned_size as usize;
        rows.truncate(returned_size as usize);
        let jobs = rows
            .into_iter()
            .map(|(data, key)| {
                crate::cancel::check(cancel)?;
                let job: Job = serde_json::from_str(&data)?;
                if job.run_id.to_string() != key {
                    return Err(artifact_corrupt("job row differs from its stored key"));
                }
                Ok(job)
            })
            .collect::<Result<Vec<_>>>()?;
        let next_cursor = if more {
            let after = jobs
                .last()
                .ok_or_else(|| invalid("missing page boundary"))?
                .run_id
                .to_string();
            Some(serde_json::to_string(&JobsCursor {
                workspace_id: self.workspace.id(),
                revision,
                anchor,
                filter,
                after,
            })?)
        } else {
            None
        };
        tx.commit()?;
        Ok(kiln_protocol::workspace::JobsPage {
            jobs,
            revision,
            next_cursor,
        })
    }

    /// Coalesce changes into current job snapshots in one read transaction.
    /// A bounded caller can expire a slow observer instead of buffering history.
    pub fn changes_after(&mut self, sequence: U64, limit: u32) -> Result<Vec<(U64, Job)>> {
        if !(1..=1025).contains(&limit) {
            return Err(invalid("change batch limit must be 1–1025"));
        }
        let tx = self.connection.transaction()?;
        let keys = {
            let mut stmt=tx.prepare("SELECT MAX(rowid),run_id FROM job_transitions WHERE rowid>?1 GROUP BY run_id ORDER BY MAX(rowid) LIMIT ?2")?;
            stmt.query_map(params![sequence.0, limit], |r| {
                Ok((U64(r.get(0)?), r.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
        };
        let mut changes = Vec::with_capacity(keys.len());
        for (seq, key) in keys {
            let run_id = key
                .parse()
                .map_err(|_| invalid("invalid transition run ID"))?;
            changes.push((seq, get(&tx, run_id)?));
        }
        tx.commit()?;
        Ok(changes)
    }

    /// Pin job metadata and the append-only ledger high-water mark in one read
    /// transaction. Export workers page this finite prefix without retaining it.
    pub fn export_snapshot(&self, run_id: Id, expected: U64) -> Result<(Job, U64)> {
        let tx = self.connection.unchecked_transaction()?;
        let text: String = tx
            .query_row(
                "SELECT data FROM jobs WHERE id=?1",
                [run_id.to_string()],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| WorkspaceError::new(ErrorCode::NotFound, "run does not exist"))?;
        let job: Job = serde_json::from_str(&text)?;
        if job.revision != expected {
            let mut error = WorkspaceError::new(
                ErrorCode::RevisionConflict,
                "run changed before export review was accepted",
            );
            error.current_revision = Some(job.revision);
            return Err(error.into());
        }
        // Global rowid high-water is constant-time and still pins a finite
        // per-run prefix. Counting millions of rows belongs on the worker.
        let last: u64 = tx.query_row(
            "SELECT COALESCE(MAX(rowid),0) FROM committed_evidence",
            [],
            |row| row.get(0),
        )?;
        tx.commit()?;
        Ok((job, U64(last)))
    }

    pub fn committed_game_at(
        &self,
        key: &kiln_protocol::workspace::artifacts::GameKey,
        high_water: U64,
    ) -> Result<bool> {
        Ok(self.connection.query_row("SELECT EXISTS(SELECT 1 FROM committed_evidence WHERE run_id=?1 AND config_id=?2 AND game_index=?3 AND rowid<=?4)",params![key.run_id.to_string(),key.config_id.to_string(),key.game_index.to_string(),high_water.0],|row|row.get(0))?)
    }

    /// Internal bounded artifact catch-up, ordered by stable evidence key.
    pub fn evidence_page(&self, run_id: Id, after: U64) -> Result<Vec<(U64, String, String)>> {
        self.get(run_id)?;
        let mut stmt=self.connection.prepare("SELECT rowid,relative_path,commit_hash FROM committed_evidence WHERE run_id=?1 AND rowid>?2 ORDER BY rowid LIMIT 128")?;
        Ok(stmt
            .query_map(params![run_id.to_string(), after.0], |r| {
                Ok((U64(r.get(0)?), r.get(1)?, r.get(2)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn committed_game(
        &self,
        key: &kiln_protocol::workspace::artifacts::GameKey,
    ) -> Result<Option<(String, String)>> {
        self.get(key.run_id)?;
        Ok(self.connection.query_row("SELECT relative_path,commit_hash FROM committed_evidence WHERE run_id=?1 AND config_id=?2 AND game_index=?3",params![key.run_id.to_string(),key.config_id.to_string(),key.game_index.to_string()],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
    }

    pub(crate) fn has_committed_game(
        &self,
        key: &kiln_protocol::workspace::artifacts::GameKey,
    ) -> Result<bool> {
        Ok(self.connection.prepare_cached("SELECT EXISTS(SELECT 1 FROM committed_evidence WHERE run_id=?1 AND config_id=?2 AND game_index=?3)")?
            .query_row(params![key.run_id.to_string(), key.config_id.to_string(), key.game_index.to_string()], |row| row.get(0))?)
    }

    pub fn failed_attempt_count(&self, run: Id) -> Result<U64> {
        self.get(run)?;
        Ok(U64(self.connection.query_row(
            "SELECT COUNT(*) FROM failed_attempts WHERE run_id=?1",
            [run.to_string()],
            |r| r.get(0),
        )?))
    }

    /// Internal dispatcher lookup; not a presentation pagination API.
    pub fn runnable(&self, limit: u32) -> Result<Vec<Id>> {
        let mut stmt=self.connection.prepare("SELECT id FROM jobs WHERE json_extract(data,'$.state')='queued' ORDER BY rowid LIMIT ?1")?;
        stmt.query_map([limit], |r| r.get::<_, String>(0))?
            .map(|r| r?.parse().map_err(|_| invalid("invalid stored run ID")))
            .collect()
    }

    pub fn get(&self, id: Id) -> Result<Job> {
        get(&self.connection, id)
    }

    pub fn validate_game_key(
        &self,
        key: &kiln_protocol::workspace::artifacts::GameKey,
    ) -> Result<()> {
        let input = self.inputs(key.run_id)?;
        if key.game_index.0 >= input.spec.games
            || !configuration_names(&input.spec)
                .iter()
                .any(|name| configuration_id(key.run_id, name) == key.config_id)
        {
            return Err(invalid("game key is outside the frozen run"));
        }
        Ok(())
    }

    pub fn inputs(&self, id: Id) -> Result<InputSnapshot> {
        let text: Option<String> = self
            .connection
            .query_row(
                "SELECT input FROM jobs WHERE id=?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(serde_json::from_str(&text.ok_or_else(|| {
            WorkspaceError::new(ErrorCode::NotFound, "job not found")
        })?)?)
    }

    pub fn prior_validated_submission(
        &self,
        caller: &str,
        params: &kiln_protocol::workspace::JobSubmitParams,
    ) -> Result<Option<Job>> {
        check_key(caller, &params.idempotency_key)?;
        prior(
            &self.connection,
            caller,
            &params.idempotency_key,
            &crate::json_hash::hash(&("validated_submit", params))?,
        )
    }
    pub fn prior_managed_action(
        &self,
        caller: &str,
        params: &kiln_protocol::workspace::JobMutationParams,
        action: &JobAction,
    ) -> Result<Option<Job>> {
        check_key(caller, &params.idempotency_key)?;
        let canonical = managed_digest(params, action)?;
        let old: Option<(String, String)> = self
            .connection
            .query_row(
                "SELECT request_hash,response_json FROM mutations WHERE caller_id=?1 AND key=?2",
                params![caller, params.idempotency_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((digest, response)) = old else {
            return Ok(None);
        };
        let job: Job = serde_json::from_str(&response)?;
        // Earlier service builds hashed the injected engine identity. A
        // successful old resume necessarily used the returned job's identity.
        let legacy_action = match action {
            JobAction::Resume { .. } => JobAction::Resume {
                identity: job.identity.clone(),
            },
            other => other.clone(),
        };
        let legacy = crate::json_hash::hash(&(
            "act",
            JobMutation {
                run_id: params.run_id,
                expected_revision: params.expected_revision,
                action: legacy_action,
            },
        ))?;
        if digest == canonical || digest == legacy {
            Ok(Some(job))
        } else {
            Err(WorkspaceError::new(
                ErrorCode::IdempotencyConflict,
                "mutation key was used with a different request",
            )
            .into())
        }
    }
    pub fn act_managed(
        &mut self,
        caller: &str,
        params: &kiln_protocol::workspace::JobMutationParams,
        action: JobAction,
    ) -> Result<Job> {
        if let Some(job) = self.prior_managed_action(caller, params, &action)? {
            return Ok(job);
        }
        let digest = managed_digest(params, &action)?;
        self.act_hashed(
            caller,
            &params.idempotency_key,
            &JobMutation {
                run_id: params.run_id,
                expected_revision: params.expected_revision,
                action,
            },
            &digest,
        )
    }

    /// Revision-checked lifecycle mutation. Only the future executor calls
    /// Start/Drained/Stopped/Complete/Fail; adapters expose pause/cancel/resume.
    pub fn act(&mut self, caller: &str, key: &str, mutation: &JobMutation) -> Result<Job> {
        check_key(caller, key)?;
        let digest = crate::json_hash::hash(&("act", mutation))?;
        self.act_hashed(caller, key, mutation, &digest)
    }
    fn act_hashed(
        &mut self,
        caller: &str,
        key: &str,
        mutation: &JobMutation,
        digest: &str,
    ) -> Result<Job> {
        check_key(caller, key)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(job) = prior(&tx, caller, key, digest)? {
            return Ok(job);
        }
        let mut job = get(&tx, mutation.run_id)?;
        check_revision(&job, mutation.expected_revision)?;
        let before = job.clone();
        match &mutation.action {
            JobAction::RecordActiveTime { elapsed_ms } => {
                if matches!(job.state, JobState::Queued | JobState::Interrupted) {
                    return Err(invalid(
                        "active time requires an admitted or cleanly stopped execution",
                    ));
                }
                set_elapsed(&mut job, *elapsed_ms)?;
            }
            JobAction::Progress { committed_games } => {
                if !matches!(
                    job.state,
                    JobState::Running | JobState::PauseRequested | JobState::Cancelling
                ) || *committed_games < job.committed_games
                    || *committed_games > job.planned_games
                {
                    return Err(invalid(
                        "progress must be monotonic, within the plan, and from an active job",
                    ));
                }
                job.committed_games = *committed_games;
            }
            JobAction::Report { status } => {
                if *status == ReportStatus::Ready && job.report_cancel_requested {
                    return Err(WorkspaceError::new(
                        ErrorCode::OperationCancelled,
                        "report generation cancelled",
                    )
                    .into());
                }
                let allowed = matches!(
                    (job.report_status, status),
                    (
                        ReportStatus::Pending | ReportStatus::Failed,
                        ReportStatus::Building
                    ) | (
                        ReportStatus::Building,
                        ReportStatus::Ready | ReportStatus::Failed
                    )
                );
                if !allowed || job.state != JobState::Complete {
                    return Err(invalid("report transition requires a completed job"));
                }
                job.report_status = *status;
                job.report_cancel_requested = false;
                job.report_error = if *status == ReportStatus::Failed {
                    Some(WorkspaceError::new(
                        ErrorCode::Internal,
                        "report builder did not finish; retry explicitly",
                    ))
                } else {
                    None
                };
            }
            JobAction::ReportFailure { error } => {
                if job.state != JobState::Complete || job.report_status != ReportStatus::Building {
                    return Err(invalid(
                        "report failure requires a completed job with a building report",
                    ));
                }
                job.report_status = ReportStatus::Failed;
                job.report_error = Some(if job.report_cancel_requested {
                    WorkspaceError::new(
                        ErrorCode::OperationCancelled,
                        "report generation cancelled",
                    )
                } else {
                    bounded_report_error(error)
                });
                job.report_cancel_requested = false;
            }
            JobAction::ReportCancel => {
                if job.state != JobState::Complete || job.report_status == ReportStatus::Pending {
                    return Err(invalid(
                        "report cancellation requires a completed job with a building report",
                    ));
                }
                if job.report_status == ReportStatus::Building {
                    job.report_cancel_requested = true;
                }
            }
            action => {
                if let JobAction::Resume { identity } = action
                    && *identity != job.identity
                {
                    return Err(WorkspaceError::new(
                        ErrorCode::VersionMismatch,
                        "installed engine/data differs from frozen input",
                    )
                    .into());
                }
                job.state = next_state(&job, action)?;
                if job.state != before.state {
                    if !matches!(action, JobAction::Drained) {
                        job.reason = None;
                    }
                    job.recoverable = false;
                    if let JobAction::PauseForStorage { reason } = action {
                        job.reason = Some(reason.clone());
                    }
                    if let JobAction::Fail {
                        reason,
                        recoverable,
                    } = action
                    {
                        job.reason = Some(reason.clone());
                        job.recoverable = *recoverable;
                        if matches!(
                            before.state,
                            JobState::Running | JobState::PauseRequested | JobState::Cancelling
                        ) {
                            job.checkpointed_active_ms = None;
                        }
                    }
                }
            }
        }
        if job != before {
            job.revision = increment(job.revision)?;
            save(&tx, &job)?;
        }
        if matches!(mutation.action, JobAction::RecordActiveTime { .. }) {
            record_progress(&tx, &job)?;
        }
        remember(&tx, caller, key, digest, &job)?;
        tx.commit()?;
        Ok(job)
    }

    /// Startup recovery is explicit: persisted in-flight intent becomes
    /// interrupted; completed jobs with an in-flight report keep their game
    /// state and mark only the report failed. No work/provider call starts here.
    pub fn recover_interrupted(&mut self) -> Result<Vec<Job>> {
        self.recover_interrupted_inner(true)
    }

    /// Startup hosts that only need the durable transition must not retain a
    /// corpus-sized return list. Existing collecting callers remain supported.
    pub fn recover_interrupted_discard(&mut self) -> Result<()> {
        self.recover_interrupted_inner(false).map(|_| ())
    }

    fn recover_interrupted_inner(&mut self, collect: bool) -> Result<Vec<Job>> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut interrupted = Vec::new();
        let mut after: Option<String> = None;
        loop {
            // Drop the read cursor before updating rows on this connection.
            // Keyset order stays stable because recovery never changes IDs.
            let page = job_text_page(&tx, after.as_deref(), false)?;
            if page.is_empty() {
                break;
            }
            for raw in page {
                let mut job = checked_job(&raw)?;
                after = Some(raw.id);
                let changed = if job.state == JobState::Complete
                    && job.report_status == ReportStatus::Building
                {
                    job.report_status = ReportStatus::Failed;
                    job.report_error = Some(if job.report_cancel_requested {
                        WorkspaceError::new(
                            ErrorCode::OperationCancelled,
                            "report generation cancelled before service restart",
                        )
                    } else {
                        WorkspaceError::new(
                            ErrorCode::Internal,
                            "service stopped before report completion; retry explicitly",
                        )
                    });
                    job.report_cancel_requested = false;
                    true
                } else if matches!(
                    job.state,
                    JobState::Running | JobState::PauseRequested | JobState::Cancelling
                ) {
                    job.state = JobState::Interrupted;
                    job.checkpointed_active_ms = None;
                    job.reason = Some("service stopped before work was durably completed".into());
                    true
                } else {
                    false
                };
                if changed {
                    job.revision = increment(job.revision)?;
                    save(&tx, &job)?;
                    if collect {
                        interrupted.push(job);
                    }
                }
            }
        }
        tx.commit()?;
        Ok(interrupted)
    }

    /// Adopt published original evidence after a crash between rename and
    /// SQLite commit. No execution/retry happens here. Indexed files that
    /// disappear or change fail the job and invalidate derived reports.
    pub fn reconcile_artifacts(&mut self, run_id: Id) -> Result<ArtifactReconciliation> {
        self.reconcile_artifacts_controlled(run_id, &Arc::new(AtomicBool::new(false)))
    }

    pub fn reconcile_artifacts_controlled(
        &mut self,
        run_id: Id,
        cancel: &Arc<AtomicBool>,
    ) -> Result<ArtifactReconciliation> {
        crate::cancel::check(cancel)?;
        self.get(run_id)?;
        let flag = Arc::clone(cancel);
        self.connection
            .progress_handler(10_000, Some(move || flag.load(Ordering::Acquire)))?;
        let result = self.reconcile_inner(run_id, cancel);
        self.connection.progress_handler(0, None::<fn() -> bool>)?;
        let result = crate::cancel::finish(cancel, result);
        match result {
            Ok(result) => Ok(result),
            Err(error) => {
                if matches!(&error, crate::Error::Command(error) if error.code == ErrorCode::OperationCancelled)
                {
                    // Cancellation invalidates scratch work, not original evidence.
                    let _ = self
                        .connection
                        .execute_batch("DROP TABLE IF EXISTS temp.reconcile_evidence;");
                    return Err(error);
                }
                let reason = format!("artifact reconciliation failed: {error}");
                let tx = self
                    .connection
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                let mut job = get(&tx, run_id)?;
                let recoverable = retryable_reconciliation(&error);
                if job.state != JobState::Failed
                    || job.reason.as_deref() != Some(&reason)
                    || job.recoverable != recoverable
                {
                    job.state = JobState::Failed;
                    job.reason = Some(reason.clone());
                    job.recoverable = recoverable;
                    job.report_status = ReportStatus::Failed;
                    job.report_error = Some(bounded_report_error(&WorkspaceError::new(
                        ErrorCode::ArtifactCorrupt,
                        reason.clone(),
                    )));
                    job.revision = increment(job.revision)?;
                    save(&tx, &job)?;
                }
                tx.commit()?;
                Err(error)
            }
        }
    }

    fn reconcile_inner(
        &mut self,
        run_id: Id,
        cancel: &Arc<AtomicBool>,
    ) -> Result<ArtifactReconciliation> {
        crate::cancel::check(cancel)?;
        let store = ArtifactStore::new(self.workspace);
        let _lock = store.publication_lock_controlled(run_id, cancel)?;
        let frozen = self.inputs(run_id)?;
        let original = self.get(run_id)?;
        let names = configuration_names(&frozen.spec);
        // Build a disk-backed snapshot without holding the main registry write
        // transaction while checksumming the entire run. Publication is stable
        // under its per-run OS lock; other job/control writes may continue.
        self.connection.execute_batch(
            "PRAGMA temp_store=FILE; PRAGMA temp.cache_size=-2048;
             DROP TABLE IF EXISTS temp.reconcile_evidence;
             CREATE TEMP TABLE reconcile_evidence(
               config_id TEXT NOT NULL, game_index TEXT NOT NULL, attempt_id TEXT NOT NULL,
               failure INTEGER NOT NULL, relative_path TEXT PRIMARY KEY, commit_hash TEXT NOT NULL);
             CREATE INDEX temp.reconcile_keys ON reconcile_evidence(failure,config_id,game_index,attempt_id);",
        )?;
        let mut failures = 0u64;
        let workspace = self.workspace;
        let stage = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Deferred)?;
        store.visit_run_controlled(run_id, cancel, |bundle| {
            crate::cancel::check(cancel)?;
            let path = validate_original_bundle(workspace, &original, &frozen, &names, &bundle)?;
            let manifest = bundle.manifest();
            let failure = manifest.failure.is_some();
            if failure {
                failures = failures
                    .checked_add(1)
                    .ok_or_else(|| invalid("failure count overflow"))?;
            }
            stage.execute(
                "INSERT INTO temp.reconcile_evidence VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    manifest.key.config_id.to_string(),
                    manifest.key.game_index.to_string(),
                    if failure {
                        manifest.attempt_id.to_string()
                    } else {
                        String::new()
                    },
                    failure,
                    path,
                    bundle.commit_hash()
                ],
            )?;
            Ok(())
        })?;
        crate::cancel::check(cancel)?;
        stage.commit()?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut job = get(&tx, run_id)?;
        let missing: bool = tx.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM committed_evidence e LEFT JOIN temp.reconcile_evidence a ON a.relative_path=e.relative_path
               WHERE e.run_id=?1 AND (a.relative_path IS NULL OR a.commit_hash<>e.commit_hash OR a.failure<>0
                 OR a.config_id<>e.config_id OR a.game_index<>e.game_index)
               UNION ALL
               SELECT 1 FROM failed_attempts e LEFT JOIN temp.reconcile_evidence a ON a.relative_path=e.relative_path
               WHERE e.run_id=?1 AND (a.relative_path IS NULL OR a.commit_hash<>e.commit_hash OR a.failure<>1
                 OR a.config_id<>e.config_id OR a.game_index<>e.game_index OR a.attempt_id<>e.attempt_id))",
            [run_id.to_string()], |row| row.get(0),
        )?;
        if missing {
            return Err(artifact_corrupt(
                "indexed evidence is missing or has changed",
            ));
        }
        let conflicts: bool = tx.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM temp.reconcile_evidence a JOIN committed_evidence e
                 ON e.run_id=?1 AND e.config_id=a.config_id AND e.game_index=a.game_index
               WHERE a.failure=0 AND (e.commit_hash<>a.commit_hash OR e.relative_path<>a.relative_path)
               UNION ALL
               SELECT 1 FROM temp.reconcile_evidence a JOIN failed_attempts e
                 ON e.run_id=?1 AND e.config_id=a.config_id AND e.game_index=a.game_index AND e.attempt_id=a.attempt_id
               WHERE a.failure=1 AND (e.commit_hash<>a.commit_hash OR e.relative_path<>a.relative_path))",
            [run_id.to_string()], |row| row.get(0),
        )?;
        if conflicts {
            return Err(artifact_corrupt("conflicting indexed original evidence"));
        }
        let new_games = tx.execute(
            "INSERT OR IGNORE INTO committed_evidence
             SELECT ?1,config_id,game_index,commit_hash,relative_path FROM temp.reconcile_evidence WHERE failure=0",
            [run_id.to_string()],
        )? as u64;
        let new_failures = tx.execute(
            "INSERT OR IGNORE INTO failed_attempts
             SELECT ?1,config_id,game_index,attempt_id,commit_hash,relative_path FROM temp.reconcile_evidence WHERE failure=1",
            [run_id.to_string()],
        )? as u64;
        let observed: u64 = tx.query_row(
            "SELECT COUNT(*) FROM temp.reconcile_evidence WHERE failure=0",
            [],
            |row| row.get(0),
        )?;
        let count = job
            .committed_games
            .0
            .checked_add(new_games)
            .ok_or_else(|| invalid("committed count overflow"))?;
        if observed != count || count > job.planned_games.0 {
            return Err(artifact_corrupt(
                "committed counter differs from original evidence",
            ));
        }
        let unresolved = unresolved_failures(&tx, run_id)?;
        if new_games != 0 || new_failures != 0 {
            job.committed_games = U64(count);
            job.checkpointed_active_ms = None; // newly recovered work has no measured interval
            note_unresolved(&mut job, unresolved);
            job.revision = increment(job.revision)?;
            save(&tx, &job)?;
        }
        crate::cancel::check(cancel)?;
        tx.commit()?;
        self.connection
            .execute_batch("DROP TABLE temp.reconcile_evidence;")?;
        Ok(ArtifactReconciliation {
            job,
            newly_indexed_games: new_games,
            failed_attempts: failures,
        })
    }

    /// Incremental adoption of sealed evidence returned by this workspace's
    /// publisher. Full filesystem auditing is performed on startup/resume.
    pub(crate) fn adopt_bundles(
        &mut self,
        run_id: Id,
        bundles: &[crate::artifacts::VerifiedBundle],
        elapsed: Option<U64>,
    ) -> Result<ArtifactReconciliation> {
        let frozen = self.inputs(run_id)?;
        let names = configuration_names(&frozen.spec);
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut job = get(&tx, run_id)?;
        let previous_elapsed = job.checkpointed_active_ms;
        if let Some(elapsed) = elapsed {
            set_elapsed(&mut job, elapsed)?;
        }
        let mut new_games = 0u64;
        let mut new_failures = 0u64;
        for bundle in bundles {
            let manifest = bundle.manifest();
            let path = validate_original_bundle(self.workspace, &job, &frozen, &names, bundle)?;
            let key = (
                manifest.key.config_id.to_string(),
                manifest.key.game_index.to_string(),
            );
            if manifest.failure.is_some() {
                let old: Option<String> = tx.query_row("SELECT commit_hash FROM failed_attempts WHERE run_id=?1 AND config_id=?2 AND game_index=?3 AND attempt_id=?4",
                    params![run_id.to_string(),key.0,key.1,manifest.attempt_id.to_string()], |r| r.get(0)).optional()?;
                if old
                    .as_ref()
                    .is_some_and(|hash| hash != bundle.commit_hash())
                {
                    return Err(artifact_corrupt("indexed failure evidence changed"));
                }
                if old.is_none() {
                    tx.execute(
                        "INSERT INTO failed_attempts VALUES(?1,?2,?3,?4,?5,?6)",
                        params![
                            run_id.to_string(),
                            key.0,
                            key.1,
                            manifest.attempt_id.to_string(),
                            bundle.commit_hash(),
                            path
                        ],
                    )?;
                    new_failures += 1;
                }
            } else {
                let old: Option<String> = tx.query_row("SELECT commit_hash FROM committed_evidence WHERE run_id=?1 AND config_id=?2 AND game_index=?3",
                    params![run_id.to_string(),key.0,key.1], |r| r.get(0)).optional()?;
                if old
                    .as_ref()
                    .is_some_and(|hash| hash != bundle.commit_hash())
                {
                    return Err(artifact_corrupt("indexed game evidence changed"));
                }
                if old.is_none() {
                    tx.execute(
                        "INSERT INTO committed_evidence VALUES(?1,?2,?3,?4,?5)",
                        params![run_id.to_string(), key.0, key.1, bundle.commit_hash(), path],
                    )?;
                    new_games += 1;
                }
            }
        }
        let count = job
            .committed_games
            .0
            .checked_add(new_games)
            .ok_or_else(|| invalid("committed count overflow"))?;
        if count > job.planned_games.0 || count < job.committed_games.0 {
            return Err(artifact_corrupt(
                "committed count has no matching game evidence",
            ));
        }
        let unresolved = if new_failures > 0 {
            unresolved_failures(&tx, run_id)?
        } else {
            0
        };
        if new_games != 0
            || new_failures != 0
            || job.committed_games.0 != count
            || job.checkpointed_active_ms != previous_elapsed
        {
            job.committed_games = U64(count);
            note_unresolved(&mut job, unresolved);
            job.revision = increment(job.revision)?;
            save(&tx, &job)?;
            record_progress(&tx, &job)?;
        }
        tx.commit()?;
        Ok(ArtifactReconciliation {
            job,
            newly_indexed_games: new_games,
            failed_attempts: bundles
                .iter()
                .filter(|b| b.manifest().failure.is_some())
                .count() as u64,
        })
    }

    /// Consistent backup through SQLite, including committed WAL content.
    pub fn backup(&self, destination: &Path) -> Result<()> {
        // Reserve the destination rather than clobbering an existing DB,
        // including this registry, an unrelated file, or a symlink.
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)?;
        drop(file);
        self.connection.backup(
            rusqlite::MAIN_DB,
            destination,
            rusqlite::backup::NO_PROGRESS,
        )?;
        Ok(())
    }
}

fn retryable_reconciliation(error: &crate::Error) -> bool {
    match error {
        crate::Error::Io(_) => true,
        crate::Error::Database(rusqlite::Error::SqliteFailure(error, _)) => matches!(
            error.code,
            rusqlite::ErrorCode::DatabaseBusy
                | rusqlite::ErrorCode::DatabaseLocked
                | rusqlite::ErrorCode::OutOfMemory
                | rusqlite::ErrorCode::OperationInterrupted
                | rusqlite::ErrorCode::SystemIoFailure
                | rusqlite::ErrorCode::DiskFull
                | rusqlite::ErrorCode::CannotOpen
        ),
        _ => false,
    }
}

pub(crate) fn validate_original_bundle(
    workspace: &Workspace,
    job: &Job,
    frozen: &InputSnapshot,
    names: &[&str],
    bundle: &crate::artifacts::VerifiedBundle,
) -> Result<String> {
    let manifest = bundle.manifest();
    let run_id = job.run_id;
    if manifest.workspace_id != workspace.id()
        || manifest.key.run_id != run_id
        || manifest.identity != job.identity
        || manifest.input_hash != job.input_hash
        || manifest.retention != job.profile.retention
        || manifest.key.game_index.0 >= frozen.spec.games
        || !names.contains(&manifest.config_name.as_str())
        || manifest.key.config_id != configuration_id(run_id, &manifest.config_name)
        || bundle.recorded_game().seed
            != kiln_engine::rng::game_seed(frozen.spec.seed, manifest.key.game_index.0)
    {
        return Err(artifact_corrupt(
            "published evidence differs from frozen run inputs",
        ));
    }
    let path = bundle
        .directory()
        .strip_prefix(workspace.root())
        .map_err(|_| artifact_corrupt("bundle outside workspace"))?
        .to_str()
        .ok_or_else(|| artifact_corrupt("artifact path must be UTF-8"))?
        .to_owned();
    Ok(path)
}

fn unresolved_failures(connection: &Connection, run_id: Id) -> Result<u64> {
    Ok(connection.query_row(
        "SELECT COUNT(*) FROM (SELECT DISTINCT f.config_id,f.game_index FROM failed_attempts f
         WHERE f.run_id=?1 AND NOT EXISTS(SELECT 1 FROM committed_evidence e
           WHERE e.run_id=f.run_id AND e.config_id=f.config_id AND e.game_index=f.game_index))",
        [run_id.to_string()],
        |row| row.get(0),
    )?)
}
fn note_unresolved(job: &mut Job, unresolved: u64) {
    if unresolved > 0 {
        job.state = JobState::Failed;
        job.reason = Some(format!(
            "{unresolved} game(s) failed during setup/engine execution; failure attempts are not statistical observations"
        ));
        job.recoverable = false;
    }
}

fn next_state(job: &Job, action: &JobAction) -> Result<JobState> {
    use JobAction as A;
    use JobState as S;
    let next = match (job.state, action) {
        (S::Queued, A::Start) => S::Running,
        (S::Queued, A::Pause | A::PauseForStorage { .. }) => S::Paused,
        (S::Queued, A::Cancel) => S::Cancelled,
        (S::Running, A::Pause | A::PauseForStorage { .. }) => S::PauseRequested,
        (S::PauseRequested, A::Drained) => S::Paused,
        (S::Running | S::PauseRequested, A::Cancel) => S::Cancelling,
        (S::Cancelling, A::Stopped) => S::Cancelled,
        (S::Running | S::PauseRequested, A::Complete)
            if job.committed_games == job.planned_games =>
        {
            S::Complete
        }
        (S::Paused | S::Cancelled | S::Interrupted, A::Resume { .. }) => S::Queued,
        (S::Failed, A::Resume { .. }) if job.recoverable => S::Queued,
        (
            S::Queued | S::Running | S::PauseRequested | S::Paused | S::Cancelling | S::Interrupted,
            A::Fail { .. },
        ) => S::Failed,
        (S::PauseRequested | S::Paused, A::Pause)
        | (S::Cancelling | S::Cancelled | S::Complete, A::Cancel) => job.state,
        _ => {
            return Err(WorkspaceError::new(
                ErrorCode::InvalidTransition,
                format!("cannot {action:?} a {:?} job", job.state),
            )
            .into());
        }
    };
    Ok(next)
}

fn get(connection: &Connection, id: Id) -> Result<Job> {
    let text: Option<String> = connection
        .query_row(
            "SELECT data FROM jobs WHERE id=?1",
            [id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(serde_json::from_str(&text.ok_or_else(|| {
        WorkspaceError::new(ErrorCode::NotFound, "job not found")
    })?)?)
}

fn check_revision(job: &Job, expected: U64) -> Result<()> {
    if job.revision != expected {
        let mut error = WorkspaceError::new(
            ErrorCode::RevisionConflict,
            "job revision changed; refresh before retrying",
        );
        error.current_revision = Some(job.revision);
        return Err(error.into());
    }
    Ok(())
}

fn increment(revision: U64) -> Result<U64> {
    revision
        .0
        .checked_add(1)
        .map(U64)
        .ok_or_else(|| invalid("revision exhausted"))
}

fn save(tx: &Transaction<'_>, job: &Job) -> Result<()> {
    tx.execute(
        "UPDATE jobs SET data=?2 WHERE id=?1",
        params![job.run_id.to_string(), serde_json::to_string(job)?],
    )?;
    transition_row(tx, job)
}

fn transition_row(tx: &Transaction<'_>, job: &Job) -> Result<()> {
    tx.execute(
        "INSERT INTO job_transitions(run_id,revision,state,reason,transition_id) VALUES(?1,?2,?3,?4,?5)",
        params![
            job.run_id.to_string(),
            job.revision.to_string(),
            serde_json::to_string(&job.state)?,
            job.reason,
            new_id().to_string().replace('-', ""),
        ],
    )?;
    Ok(())
}

fn prior(tx: &Connection, caller: &str, key: &str, digest: &str) -> Result<Option<Job>> {
    let found: Option<(String, String)> = tx
        .query_row(
            "SELECT request_hash,response_json FROM mutations WHERE caller_id=?1 AND key=?2",
            params![caller, key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match found {
        Some((old, _)) if old != digest => Err(WorkspaceError::new(
            ErrorCode::IdempotencyConflict,
            "mutation key was used with a different request",
        )
        .into()),
        Some((_, response)) => Ok(Some(serde_json::from_str(&response)?)),
        None => Ok(None),
    }
}

fn remember(tx: &Transaction<'_>, caller: &str, key: &str, digest: &str, job: &Job) -> Result<()> {
    tx.execute(
        "INSERT INTO mutations(caller_id,key,request_hash,response_json) VALUES(?1,?2,?3,?4)",
        params![caller, key, digest, serde_json::to_string(job)?],
    )?;
    Ok(())
}

fn check_key(caller: &str, key: &str) -> Result<()> {
    if caller.is_empty() || key.is_empty() || caller.len() > 256 || key.len() > 256 {
        return Err(invalid("caller and idempotency key must be 1–256 bytes"));
    }
    Ok(())
}

fn artifact_corrupt(message: &str) -> crate::Error {
    WorkspaceError::new(ErrorCode::ArtifactCorrupt, message).into()
}

pub(crate) fn configuration_names(spec: &Spec) -> Vec<&str> {
    if spec.mode == kiln_protocol::spec::Mode::OpeningHands {
        spec.decks.iter().map(|d| d.id.as_str()).collect()
    } else {
        std::iter::once(kiln_protocol::record::BASE_CONFIG)
            .chain(spec.variants.keys().map(String::as_str))
            .collect()
    }
}

fn planned_games(spec: &Spec) -> Result<u64> {
    spec.games
        .checked_mul(configuration_names(spec).len() as u64)
        .ok_or_else(|| invalid("planned game count overflow"))
}

fn reject_api(policy: &PolicySpec, at: &str) -> Result<()> {
    match policy {
        PolicySpec::Llm { .. } => {
            let mut error = WorkspaceError::new(
                ErrorCode::ValidationFailed,
                "managed local/external jobs cannot contain API-backed llm policies",
            );
            error.field_path = Some(at.into());
            Err(error.into())
        }
        PolicySpec::Compose { chain } => {
            for (i, p) in chain.iter().enumerate() {
                reject_api(p, &format!("{at}.chain[{i}]"))?;
            }
            Ok(())
        }
        PolicySpec::Search { guide, .. } => guide
            .as_deref()
            .map_or(Ok(()), |p| reject_api(p, &format!("{at}.guide"))),
        PolicySpec::Playbook { fallback, .. } => fallback
            .as_deref()
            .map_or(Ok(()), |p| reject_api(p, &format!("{at}.fallback"))),
        _ => Ok(()),
    }
}

fn require_playbooks(policy: &PolicySpec, inputs: &BTreeMap<String, String>) -> Result<()> {
    match policy {
        PolicySpec::Playbook { playbook, fallback } => {
            if !inputs.contains_key(playbook) {
                return Err(invalid(format!("missing frozen playbook: {playbook}")));
            }
            fallback
                .as_deref()
                .map_or(Ok(()), |p| require_playbooks(p, inputs))
        }
        PolicySpec::Compose { chain } => {
            for p in chain {
                require_playbooks(p, inputs)?;
            }
            Ok(())
        }
        PolicySpec::Search { guide, .. } => guide
            .as_deref()
            .map_or(Ok(()), |p| require_playbooks(p, inputs)),
        _ => Ok(()),
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JobsCursor {
    workspace_id: Id,
    revision: U64,
    anchor: Option<String>,
    filter: String,
    after: String,
}
fn jobs_cursor_expired() -> crate::Error {
    WorkspaceError::new(
        ErrorCode::CursorExpired,
        "jobs snapshot changed or cursor is invalid; restart pagination",
    )
    .into()
}
fn unix_now() -> Result<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| invalid("system clock precedes Unix epoch"))
}
fn insert_job(tx: &Transaction<'_>, workspace_id: Id, request: &SubmitJob) -> Result<Job> {
    request.input.validate()?;
    if request.name.trim().is_empty()
        || request.name.len() > 256
        || request.profile.worker_slots == 0
    {
        return Err(invalid(
            "job name must be 1–256 bytes and worker slots must be nonzero",
        ));
    }
    let job = Job {
        run_id: new_id(),
        workspace_id,
        name: request.name.clone(),
        revision: U64(1),
        state: JobState::Queued,
        committed_games: U64(0),
        planned_games: U64(planned_games(&request.input.spec)?),
        checkpointed_active_ms: Some(U64(0)),
        report_status: ReportStatus::Pending,
        report_error: None,
        report_cancel_requested: false,
        input_hash: request.input_hash()?,
        identity: request.input.identity.clone(),
        profile: (&request.profile).into(),
        reason: None,
        recoverable: false,
    };
    tx.execute(
        "INSERT INTO jobs(id,data,input) VALUES(?1,?2,?3)",
        params![
            job.run_id.to_string(),
            serde_json::to_string(&job)?,
            serde_json::to_string(&request.input)?,
        ],
    )?;
    transition_row(tx, &job)?;
    record_progress(tx, &job)?;
    Ok(job)
}

fn managed_digest(
    params: &kiln_protocol::workspace::JobMutationParams,
    action: &JobAction,
) -> Result<String> {
    let method = match action {
        JobAction::ReportCancel => "report_cancel",
        JobAction::Pause => "pause",
        JobAction::Cancel => "cancel",
        JobAction::Resume { .. } => "resume",
        JobAction::Report {
            status: ReportStatus::Building,
        } => "report_retry",
        _ => return Err(invalid("not a public managed job mutation")),
    };
    crate::json_hash::hash(&("managed_act", method, params))
}

fn bounded_report_error(error: &WorkspaceError) -> WorkspaceError {
    let truncated = error.message.len() > 8192;
    let mut end = if truncated {
        8192 - "…".len()
    } else {
        error.message.len()
    };
    while !error.message.is_char_boundary(end) {
        end -= 1;
    }
    let mut message = error.message[..end].to_owned();
    if truncated {
        message.push('…');
    }
    let mut value = WorkspaceError::new(error.code.clone(), message);
    value.retryable = error.retryable;
    value
}

fn set_elapsed(job: &mut Job, elapsed: U64) -> Result<()> {
    if job.checkpointed_active_ms.is_none_or(|old| elapsed < old) {
        return Err(invalid("active time must be known and monotonic"));
    }
    job.checkpointed_active_ms = Some(elapsed);
    Ok(())
}
fn record_progress(tx: &Transaction<'_>, job: &Job) -> Result<()> {
    if let Some(active) = job.checkpointed_active_ms {
        tx.execute("INSERT INTO job_progress(run_id,entry_id,revision,active_ms,games,state) VALUES(?1,?2,?3,?4,?5,?6)",params![job.run_id.to_string(),new_id().to_string(),job.revision.to_string(),active.to_string(),job.committed_games.to_string(),serde_json::to_string(&job.state)?])?;
    }
    Ok(())
}

struct JobText {
    id: String,
    data: String,
    input: Option<String>,
}
/// Read at most 128 rows/~1 MiB of raw text, releasing the read cursor before
/// callers update metadata. One oversized first row/lookahead may exceed the
/// byte budget; decode at most one frozen snapshot at a time.
fn job_text_page(
    connection: &Connection,
    after: Option<&str>,
    inputs: bool,
) -> Result<Vec<JobText>> {
    let columns = if inputs {
        "id,data,input"
    } else {
        "id,data,NULL"
    };
    let sql = if after.is_some() {
        format!("SELECT {columns} FROM jobs WHERE id>?1 ORDER BY id LIMIT 128")
    } else {
        format!("SELECT {columns} FROM jobs ORDER BY id LIMIT 128")
    };
    let mut statement = connection.prepare_cached(&sql)?;
    let mut rows = if let Some(after) = after {
        statement.query([after])?
    } else {
        statement.query([])?
    };
    let (mut page, mut bytes) = (Vec::new(), 0usize);
    while let Some(row) = rows.next()? {
        let value = JobText {
            id: row.get(0)?,
            data: row.get(1)?,
            input: row.get(2)?,
        };
        let next = bytes
            .checked_add(value.id.len())
            .and_then(|n| n.checked_add(value.data.len()))
            .and_then(|n| n.checked_add(value.input.as_ref().map_or(0, String::len)))
            .ok_or_else(|| invalid("job page size overflow"))?;
        if !page.is_empty() && next > 1024 * 1024 {
            break;
        }
        bytes = next;
        page.push(value);
        if bytes >= 1024 * 1024 {
            break;
        }
    }
    Ok(page)
}
fn checked_job(raw: &JobText) -> Result<Job> {
    let job: Job = serde_json::from_str(&raw.data)?;
    if job.run_id.to_string() != raw.id {
        return Err(artifact_corrupt(
            "stored job identity differs from its registry key",
        ));
    }
    Ok(job)
}
