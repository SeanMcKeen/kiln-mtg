//! Serialized local play actors with a FULL-synchronous prepared-input journal.
//! Every accepted engine choice is durable before apply. Recovery applies only
//! recorded indices: it never calls a policy to rediscover an old answer.
use crate::{InputSnapshot, Result, Workspace, executor::ManagedExecutor, invalid, new_id};
use kiln_data::CardDb;
use kiln_engine::{Choice, DecisionId, Game, GameSetup};
use kiln_protocol::workspace::*;
use kiln_sim::{experiment::Experiment, library::Library};
use kiln_types::PlayerId;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc, time::Duration};

pub mod friends;
mod presentation;

const MAX_CHOICES: u64 = 100_000;
const ACTORS: usize = 8;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[derive(Debug)]
struct Frozen {
    input: InputSnapshot,
    setup: GameSetup,
    decks: Vec<String>,
    seats: Vec<usize>,
    assignments: Vec<SeatAssignment>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recorded {
    input: SessionAction,
    pre_hash: String,
    post_hash: Option<String>,
    caller: String,
    key: String,
    digest: String,
    #[serde(default)]
    controller: Option<SeatController>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    rationale: Option<String>,
}
#[derive(Debug)]
struct Actor {
    session: PlaySession,
    frozen: Frozen,
    game: Game,
    experiment: Experiment,
}
/// Own on one dedicated worker. Never share a Game across connection threads.
#[derive(Debug)]
pub struct Sessions<'a> {
    workspace: &'a Workspace,
    db: &'a CardDb,
    library: &'a Library,
    connection: Connection,
    actors: BTreeMap<Id, Actor>,
    friend_connections: Arc<friends::lobby::Presence>,
    #[cfg(test)]
    fault_after_prepare: bool,
    #[cfg(test)]
    fault_after_apply: bool,
}
impl Drop for Sessions<'_> {
    fn drop(&mut self) {
        self.friend_connections.close();
    }
}
fn fail(code: ErrorCode, text: &str) -> crate::Error {
    WorkspaceError::new(code, text).into()
}
fn key(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 256 {
        Err(invalid("idempotency key must be 1–256 bytes"))
    } else {
        Ok(())
    }
}
fn hash(game: &Game) -> String {
    format!("{:016x}", game.state_hash())
}
fn state_result(session: &mut PlaySession, game: &Game) {
    if game.is_over() {
        session.state = SessionState::Complete;
        session.result = game.result().map(|r| format!("{r:?}"));
    }
}
impl<'a> Sessions<'a> {
    pub fn discard_cached(&mut self) {
        self.actors.clear();
    }
    pub fn open(workspace: &'a Workspace, db: &'a CardDb, library: &'a Library) -> Result<Self> {
        let connection = Connection::open(workspace.root().join(".kiln/sessions.sqlite"))?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        connection.execute_batch("CREATE TABLE IF NOT EXISTS play_format(version INTEGER NOT NULL); INSERT INTO play_format SELECT 1 WHERE NOT EXISTS(SELECT 1 FROM play_format); CREATE TABLE IF NOT EXISTS play_sessions(sequence INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT NOT NULL UNIQUE,data TEXT NOT NULL,frozen TEXT NOT NULL); CREATE TABLE IF NOT EXISTS play_inputs(session TEXT NOT NULL,revision INTEGER NOT NULL,data TEXT NOT NULL,PRIMARY KEY(session,revision)); CREATE TABLE IF NOT EXISTS play_responses(caller TEXT NOT NULL,key TEXT NOT NULL,digest TEXT NOT NULL,response TEXT NOT NULL,PRIMARY KEY(caller,key));")?;
        let version: i64 =
            connection.query_row("SELECT version FROM play_format", [], |row| row.get(0))?;
        if version != 1 {
            return Err(fail(
                ErrorCode::VersionMismatch,
                "unsupported play journal version",
            ));
        }
        friends::initialize(&connection)?;
        friends::logs::initialize(&connection)?;
        friends::lobby::initialize(&connection)?;
        Ok(Self {
            workspace,
            db,
            library,
            connection,
            actors: BTreeMap::new(),
            friend_connections: Arc::new(friends::lobby::Presence::default()),
            #[cfg(test)]
            fault_after_prepare: false,
            #[cfg(test)]
            fault_after_apply: false,
        })
    }
    fn prior(&self, caller: &str, key: &str, digest: &str) -> Result<Option<PlaySession>> {
        let row: Option<(String, String)> = self
            .connection
            .query_row(
                "SELECT digest,response FROM play_responses WHERE caller=?1 AND key=?2",
                params![caller, key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match row {
            Some((saved, response)) if saved == digest => {
                Ok(Some(serde_json::from_str(&response)?))
            }
            Some(_) => Err(fail(
                ErrorCode::IdempotencyConflict,
                "this key names another play action",
            )),
            None => Ok(None),
        }
    }
    pub fn create(&mut self, caller: &str, p: &SessionCreateParams) -> Result<PlaySession> {
        key(&p.idempotency_key)?;
        let digest = crate::json_hash::hash(&("sessions.create", p))?;
        if let Some(saved) = self.prior(caller, &p.idempotency_key, &digest)? {
            return Ok(saved);
        }
        if let Some(reason) = self
            .workspace
            .storage_policy()
            .pause_reason(self.workspace.root())
        {
            return Err(fail(ErrorCode::ResourceLimit, &reason));
        }
        let registry = self.workspace.registry()?;
        let job = registry.get(p.run_id)?;
        let input = registry.inputs(p.run_id)?;
        input.check_job_controlled(&job, &crate::cancel::NEVER)?;
        let experiment =
            ManagedExecutor::new(self.workspace, self.db, self.library).prepare(&input)?;
        let identity = crate::executor::installed_identity(self.db, self.library);
        if input.identity != identity {
            return Err(fail(
                ErrorCode::VersionMismatch,
                "play requires the frozen run's engine and card data",
            ));
        }
        let config = experiment
            .configs()
            .first()
            .ok_or_else(|| invalid("no playable configuration"))?;
        if input.spec.mode == kiln_protocol::spec::Mode::OpeningHands {
            return Err(invalid("opening-hand sampling is not a playable game"));
        }
        let (mut setup, seats) = experiment.setup(config, p.game_index.0);
        setup.rules.log_events = true;
        if p.controllers.len() != seats.len() {
            return Err(invalid("provide one controller for each seat"));
        }
        let mut game = Game::new_with_temporal_capture(Arc::clone(experiment.pool()), &setup)
            .map_err(|e| invalid(e.to_string()))?;
        let frozen = Frozen {
            decks: seats
                .iter()
                .map(|d| experiment.deck_id(*d).to_owned())
                .collect(),
            input,
            setup,
            seats,
            assignments: p
                .controllers
                .iter()
                .enumerate()
                .map(|(seat, controller)| SeatAssignment {
                    seat: seat as u32,
                    controller: *controller,
                    revision: 1.into(),
                })
                .collect(),
        };
        let mut session = PlaySession {
            session_id: new_id(),
            name: job.name,
            revision: 1.into(),
            state: SessionState::Running,
            identity,
            source_run: p.run_id,
            setup_hash: crate::json_hash::hash(&frozen)?,
            choice_offset: 0.into(),
            assignments: p
                .controllers
                .iter()
                .enumerate()
                .map(|(seat, controller)| SeatAssignment {
                    seat: seat as u32,
                    controller: *controller,
                    revision: 1.into(),
                })
                .collect(),
            result: None,
        };
        state_result(&mut session, &game);
        let count: u64 =
            self.connection
                .query_row("SELECT COUNT(*) FROM play_sessions", [], |row| row.get(0))?;
        if count >= 10_000 {
            return Err(fail(
                ErrorCode::ResourceLimit,
                "workspace play session limit reached",
            ));
        }
        let capture = friends::logs::capture(&mut game, &session)?;
        let tx = self.connection.transaction()?;
        tx.execute(
            "INSERT INTO play_sessions(id,data,frozen) VALUES(?1,?2,?3)",
            params![
                session.session_id.to_string(),
                serde_json::to_string(&session)?,
                serde_json::to_string(&frozen)?
            ],
        )?;
        tx.execute(
            "INSERT INTO play_responses VALUES(?1,?2,?3,?4)",
            params![
                caller,
                p.idempotency_key,
                digest,
                serde_json::to_string(&session)?
            ],
        )?;
        friends::logs::persist(&tx, &session, capture)?;
        tx.commit()?;
        if self.actors.len() >= ACTORS {
            self.actors.pop_first();
        }
        self.actors.insert(
            session.session_id,
            Actor {
                session: session.clone(),
                frozen,
                game,
                experiment,
            },
        );
        Ok(session)
    }
    pub fn list(&mut self, p: &SessionsListParams) -> Result<SessionsPage> {
        let limit = p.page_size.unwrap_or(50).clamp(1, 100);
        let before = p
            .before
            .map(|v| v.0)
            .unwrap_or(i64::MAX as u64)
            .min(i64::MAX as u64);
        let rows:Vec<(u64,String)>=self.connection.prepare("SELECT sequence,data FROM play_sessions WHERE sequence<?1 ORDER BY sequence DESC LIMIT ?2")?.query_map(params![before,limit+1],|row|Ok((row.get(0)?,row.get(1)?)))?.collect::<std::result::Result<_,_>>()?;
        let more = rows.len() > limit as usize;
        let mut sessions = Vec::new();
        let mut last = 0;
        for (sequence, data) in rows.into_iter().take(limit as usize) {
            last = sequence;
            sessions.push(serde_json::from_str(&data)?);
        }
        Ok(SessionsPage {
            kind: "play_sessions".into(),
            sessions,
            next_before: more.then_some(last.into()),
        })
    }
    fn load(&mut self, id: Id) -> Result<()> {
        if self.actors.contains_key(&id) {
            return Ok(());
        }
        let row: Option<(String, String)> = self
            .connection
            .query_row(
                "SELECT data,frozen FROM play_sessions WHERE id=?1",
                [id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (data, frozen) =
            row.ok_or_else(|| fail(ErrorCode::NotFound, "play session not found"))?;
        let session: PlaySession = serde_json::from_str(&data)?;
        let frozen: Frozen = serde_json::from_str(&frozen)?;
        if crate::json_hash::hash(&frozen)? != session.setup_hash {
            return Err(fail(
                ErrorCode::ArtifactCorrupt,
                "session frozen setup hash differs",
            ));
        }
        if session.identity != crate::executor::installed_identity(self.db, self.library) {
            return Err(fail(
                ErrorCode::VersionMismatch,
                "session requires a matching engine/data build",
            ));
        }
        let experiment =
            ManagedExecutor::new(self.workspace, self.db, self.library).prepare(&frozen.input)?;
        let game = Game::new_with_temporal_capture(Arc::clone(experiment.pool()), &frozen.setup)
            .map_err(|e| invalid(e.to_string()))?;
        let mut actor = Actor {
            session: PlaySession {
                revision: 1.into(),
                choice_offset: 0.into(),
                state: SessionState::Running,
                result: None,
                ..session.clone()
            },
            frozen,
            game,
            experiment,
        };
        actor.session.assignments = actor.frozen.assignments.clone();
        let capture = friends::logs::capture(&mut actor.game, &actor.session)?;
        let tx = self.connection.transaction()?;
        friends::logs::persist(&tx, &actor.session, capture)?;
        tx.commit()?;
        let mut after = 0;
        loop {
            let records:Vec<(u64,String)>=self.connection.prepare("SELECT revision,data FROM play_inputs WHERE session=?1 AND revision>?2 ORDER BY revision LIMIT 128")?.query_map(params![id.to_string(),after],|row|Ok((row.get(0)?,row.get(1)?)))?.collect::<std::result::Result<_,_>>()?;
            if records.is_empty() {
                break;
            }
            for (revision, text) in records {
                if revision > MAX_CHOICES {
                    return Err(fail(
                        ErrorCode::ResourceLimit,
                        "play journal exceeds recovery limit",
                    ));
                }
                let mut record: Recorded = serde_json::from_str(&text)?;
                if revision != actor.session.revision.0 + 1 || record.pre_hash != hash(&actor.game)
                {
                    return Err(fail(
                        ErrorCode::ArtifactCorrupt,
                        "play journal pre-state divergence",
                    ));
                }
                Self::apply(&mut actor, &record.input)?;
                if let Some(expected) = &record.post_hash {
                    if expected != &hash(&actor.game) {
                        return Err(fail(
                            ErrorCode::ArtifactCorrupt,
                            "play journal post-state divergence",
                        ));
                    }
                    let capture = friends::logs::capture(&mut actor.game, &actor.session)?;
                    let tx = self.connection.transaction()?;
                    friends::logs::persist(&tx, &actor.session, capture)?;
                    tx.commit()?;
                } else {
                    record.post_hash = Some(hash(&actor.game));
                    self.finish(&mut actor, &record)?;
                }
                after = revision;
            }
        }
        if actor.session.revision.0 == session.revision.0 && actor.session != session {
            return Err(fail(
                ErrorCode::ArtifactCorrupt,
                "session metadata differs from its journal",
            ));
        }
        if actor.session.revision.0 < session.revision.0 {
            return Err(fail(
                ErrorCode::ArtifactCorrupt,
                "session metadata is ahead of its journal",
            ));
        }
        if self.actors.len() >= ACTORS {
            self.actors.pop_first();
        }
        self.actors.insert(id, actor);
        Ok(())
    }
    fn finish(&mut self, actor: &mut Actor, record: &Recorded) -> Result<()> {
        let capture = friends::logs::capture(&mut actor.game, &actor.session)?;
        let tx = self.connection.transaction()?;
        tx.execute(
            "UPDATE play_inputs SET data=?1 WHERE session=?2 AND revision=?3",
            params![
                serde_json::to_string(record)?,
                actor.session.session_id.to_string(),
                actor.session.revision.0
            ],
        )?;
        tx.execute(
            "UPDATE play_sessions SET data=?1 WHERE id=?2",
            params![
                serde_json::to_string(&actor.session)?,
                actor.session.session_id.to_string()
            ],
        )?;
        tx.execute(
            "INSERT INTO play_responses VALUES(?1,?2,?3,?4)",
            params![
                record.caller,
                record.key,
                record.digest,
                serde_json::to_string(&actor.session)?
            ],
        )?;
        friends::logs::persist(&tx, &actor.session, capture)?;
        tx.commit()?;
        Ok(())
    }
    fn assignment(actor: &Actor, seat: u32, revision: U64) -> Result<()> {
        let assignment = actor
            .session
            .assignments
            .get(seat as usize)
            .ok_or_else(|| invalid("seat is out of range"))?;
        if assignment.revision != revision {
            return Err(fail(
                ErrorCode::ControllerRequired,
                "controller assignment changed",
            ));
        }
        Ok(())
    }
    fn decision(actor: &Actor, seat: u32, assignment: U64, decision: U64) -> Result<()> {
        Self::assignment(actor, seat, assignment)?;
        if actor.session.state != SessionState::Running {
            return Err(fail(ErrorCode::InvalidTransition, "session is not running"));
        }
        let pending = actor
            .game
            .pending()
            .ok_or_else(|| fail(ErrorCode::StaleDecision, "there is no pending decision"))?;
        if pending.id.0 != decision.0 || actor.game.decider() != Some(PlayerId(seat as u8)) {
            return Err(fail(
                ErrorCode::StaleDecision,
                "this decision belongs to another boundary or seat",
            ));
        }
        Ok(())
    }
    fn apply(actor: &mut Actor, input: &SessionAction) -> Result<()> {
        match input {
            SessionAction::Choose {
                seat,
                assignment_revision,
                decision_id,
                option,
            } => {
                Self::decision(actor, *seat, *assignment_revision, *decision_id)?;
                let option = u32::try_from(option.0).map_err(|_| invalid("option exceeds u32"))?;
                actor
                    .game
                    .apply(Choice {
                        decision: DecisionId(decision_id.0),
                        option,
                    })
                    .map_err(|e| invalid(e.to_string()))?;
                actor.session.choice_offset.0 += 1;
            }
            SessionAction::Handoff {
                seat,
                assignment_revision,
                controller,
            } => {
                Self::assignment(actor, *seat, *assignment_revision)?;
                let assignment = &mut actor.session.assignments[*seat as usize];
                assignment.controller = *controller;
                assignment.revision.0 += 1;
            }
            SessionAction::Concede {
                seat,
                assignment_revision,
            } => {
                Self::assignment(actor, *seat, *assignment_revision)?;
                if !actor.game.concede(PlayerId(*seat as u8)) {
                    return Err(fail(
                        ErrorCode::InvalidTransition,
                        "seat cannot concede now",
                    ));
                }
            }
            SessionAction::Pause => {
                if actor.session.state != SessionState::Running {
                    return Err(fail(
                        ErrorCode::InvalidTransition,
                        "only running sessions pause",
                    ));
                }
                actor.session.state = SessionState::Paused;
            }
            SessionAction::Resume => {
                if actor.session.state != SessionState::Paused {
                    return Err(fail(
                        ErrorCode::InvalidTransition,
                        "only paused sessions resume",
                    ));
                }
                actor.session.state = SessionState::Running;
            }
            SessionAction::End => {
                if matches!(
                    actor.session.state,
                    SessionState::Complete | SessionState::Abandoned
                ) {
                    return Err(fail(ErrorCode::InvalidTransition, "session already ended"));
                }
                actor.session.state = SessionState::Abandoned;
                actor.session.result =
                    Some("Host ended the session; incomplete, no winner assigned".into());
            }
            SessionAction::Automate { .. } => {
                return Err(invalid("unresolved policy input cannot enter a journal"));
            }
        }
        actor.session.revision.0 += 1;
        state_result(&mut actor.session, &actor.game);
        Ok(())
    }
    pub fn mutate(&mut self, caller: &str, p: &SessionMutateParams) -> Result<PlaySession> {
        key(&p.idempotency_key)?;
        let digest = crate::json_hash::hash(&("sessions.mutate", p))?;
        // A prepared request may lack its response after a crash. Recover before dedup.
        self.load(p.session_id)?;
        if let Some(saved) = self.prior(caller, &p.idempotency_key, &digest)? {
            return Ok(saved);
        }
        self.guard_friend_lifecycle(p.session_id, &p.input)?;
        let mut actor = self.actors.remove(&p.session_id).expect("loaded actor");
        let result = (|| {
            if actor.session.revision != p.expected_revision {
                let mut e = WorkspaceError::new(
                    ErrorCode::RevisionConflict,
                    "session changed; refresh before choosing",
                );
                e.current_revision = Some(actor.session.revision);
                return Err(e.into());
            }
            if actor.session.revision.0 >= MAX_CHOICES {
                return Err(fail(
                    ErrorCode::ResourceLimit,
                    "session journal limit reached",
                ));
            }
            if matches!(
                actor.session.state,
                SessionState::Complete | SessionState::Abandoned
            ) {
                return Err(fail(ErrorCode::InvalidTransition, "session has ended"));
            }
            let mut rationale = None;
            let resolved = if let SessionAction::Automate {
                seat,
                assignment_revision,
                decision_id,
            } = &p.input
            {
                Self::decision(&actor, *seat, *assignment_revision, *decision_id)?;
                if actor.session.assignments[*seat as usize].controller
                    != SeatController::RustPolicy
                {
                    return Err(fail(
                        ErrorCode::ControllerRequired,
                        "assign the seat to its Rust pilot before automating",
                    ));
                }
                let mut policies = actor.experiment.policies(&actor.frozen.seats);
                let policy = &mut policies[*seat as usize];
                // A fresh per-boundary stream makes continuation independent of cache eviction.
                policy.begin_game(
                    PlayerId(*seat as u8),
                    kiln_engine::rng::splitmix64(
                        actor.frozen.setup.seed
                            ^ actor.session.choice_offset.0
                            ^ (u64::from(*seat) + 1),
                    ),
                );
                let pending = actor.game.pending().expect("validated decision");
                let option = policy.decide(&actor.game.view(PlayerId(*seat as u8)), pending);
                rationale = policy
                    .rationale()
                    .map(|text| text.chars().take(8192).collect());
                SessionAction::Choose {
                    seat: *seat,
                    assignment_revision: *assignment_revision,
                    decision_id: *decision_id,
                    option: u64::from(option).into(),
                }
            } else {
                if let SessionAction::Choose { seat, .. } = &p.input
                    && actor
                        .session
                        .assignments
                        .get(*seat as usize)
                        .is_some_and(|assignment| {
                            assignment.controller == SeatController::RustPolicy
                        })
                {
                    return Err(fail(
                        ErrorCode::ControllerRequired,
                        "hand the seat to a human or external agent before choosing manually",
                    ));
                }
                p.input.clone()
            };
            // Mirror apply's read-only decision/range preconditions. Advance the
            // authoritative Game once, only after durable prepared intent.
            match &resolved {
                SessionAction::Choose {
                    seat,
                    assignment_revision,
                    decision_id,
                    option,
                } => {
                    Self::decision(&actor, *seat, *assignment_revision, *decision_id)?;
                    let index =
                        u32::try_from(option.0).map_err(|_| invalid("option exceeds u32"))?;
                    if index as usize
                        >= actor
                            .game
                            .pending()
                            .expect("validated decision")
                            .option_count()
                    {
                        return Err(invalid("option is outside the legal range"));
                    }
                }
                SessionAction::Handoff {
                    seat,
                    assignment_revision,
                    ..
                } => Self::assignment(&actor, *seat, *assignment_revision)?,
                SessionAction::Concede {
                    seat,
                    assignment_revision,
                } => {
                    Self::assignment(&actor, *seat, *assignment_revision)?;
                    if !actor
                        .game
                        .view(PlayerId(*seat as u8))
                        .player(PlayerId(*seat as u8))
                        .in_game
                    {
                        return Err(invalid("seat cannot concede now"));
                    }
                }
                SessionAction::Pause if actor.session.state != SessionState::Running => {
                    return Err(invalid("only running sessions pause"));
                }
                SessionAction::Resume if actor.session.state != SessionState::Paused => {
                    return Err(invalid("only paused sessions resume"));
                }
                _ => {}
            }
            if let Some(reason) = self
                .workspace
                .storage_policy()
                .pause_reason(self.workspace.root())
            {
                return Err(fail(ErrorCode::ResourceLimit, &reason));
            }
            let (controller, label) = match &resolved {
                SessionAction::Choose { seat, option, .. } => (
                    Some(actor.session.assignments[*seat as usize].controller),
                    actor.game.option_label(option.0 as usize),
                ),
                _ => (None, None),
            };
            let mut record = Recorded {
                controller,
                label,
                rationale,
                input: resolved,
                pre_hash: hash(&actor.game),
                post_hash: None,
                caller: caller.into(),
                key: p.idempotency_key.clone(),
                digest,
            };
            self.connection.execute(
                "INSERT INTO play_inputs VALUES(?1,?2,?3)",
                params![
                    p.session_id.to_string(),
                    actor.session.revision.0 + 1,
                    serde_json::to_string(&record)?
                ],
            )?;
            #[cfg(test)]
            if self.fault_after_prepare {
                self.fault_after_prepare = false;
                return Err(
                    std::io::Error::other("injected crash after prepared play input").into(),
                );
            }
            Self::apply(&mut actor, &record.input)?;
            #[cfg(test)]
            if self.fault_after_apply {
                self.fault_after_apply = false;
                return Err(std::io::Error::other("injected crash after native play apply").into());
            }
            record.post_hash = Some(hash(&actor.game));
            self.finish(&mut actor, &record)?;
            Ok(actor.session.clone())
        })();
        // On any storage failure discard the actor; the next request reconstructs
        // from the journal and finishes prepared intent before processing more input.
        if result.is_ok() {
            self.actors.insert(p.session_id, actor);
        }
        result
    }
    pub fn trace(&mut self, p: &SessionTraceParams) -> Result<SessionTracePage> {
        self.load(p.session_id)?;
        let limit = p.page_size.unwrap_or(100).clamp(1, 100);
        let rows:Vec<(u64,String)>=self.connection.prepare("SELECT revision,data FROM play_inputs WHERE session=?1 AND revision>?2 ORDER BY revision LIMIT ?3")?.query_map(params![p.session_id.to_string(),p.after_revision.0.min(i64::MAX as u64),limit+1],|row|Ok((row.get(0)?,row.get(1)?)))?.collect::<std::result::Result<_,_>>()?;
        let more = rows.len() > limit as usize;
        let mut entries = Vec::new();
        let mut last = 0;
        for (revision, text) in rows.into_iter().take(limit as usize) {
            last = revision;
            let record: Recorded = serde_json::from_str(&text)?;
            entries.push(SessionTraceEntry {
                revision: revision.into(),
                input: record.input,
                controller: record.controller,
                label: record.label,
                rationale: record.rationale,
                pre_hash: record.pre_hash,
                post_hash: record.post_hash,
            });
        }
        Ok(SessionTracePage {
            kind: "owner_play_trace".into(),
            session_id: p.session_id,
            entries,
            next_after: more.then_some(last.into()),
        })
    }
    pub fn options(&mut self, p: &SessionOptionsParams) -> Result<SessionOptions> {
        self.load(p.session_id)?;
        let actor = &self.actors[&p.session_id];
        if actor.session.revision != p.expected_revision {
            return Err(fail(
                ErrorCode::RevisionConflict,
                "session changed; refresh options",
            ));
        }
        Self::decision(actor, p.seat, p.assignment_revision, p.decision_id)?;
        let pending = actor.game.pending().expect("validated");
        if let Some(
            PlayReferenceId::Object { object_ref }
            | PlayReferenceId::Stack {
                stack_ref: object_ref,
            },
        ) = &p.reference
            && object_ref.len() > 128
        {
            return Err(invalid("choice reference exceeds 128 bytes"));
        }
        let viewer = PlayerId(p.seat as u8);
        let total = pending.option_count() as u64;
        let search = p.search.as_deref().unwrap_or("");
        if search.len() > 256 {
            return Err(invalid("option search exceeds 256 bytes"));
        }
        let search = search.to_lowercase();
        let mut options = Vec::new();
        let mut end = p.offset.0.min(total);
        if let Some(value) = p.number {
            let kiln_engine::DecisionKind::ChooseNumber { min, max, .. } = &pending.kind else {
                return Err(invalid("this is not a numeric decision"));
            };
            if value.0 < *min || value.0 > *max {
                return Err(invalid("number is outside the offered range"));
            }
            let index = u64::try_from(i128::from(value.0) - i128::from(*min))
                .map_err(|_| invalid("number cannot map to an engine option"))?;
            if index > u64::from(u32::MAX) || index >= total {
                return Err(invalid("numeric option exceeds the engine index range"));
            }
            let projected =
                presentation::option(&actor.game, viewer, actor.session.revision, index as usize);
            if projected.as_ref().is_some_and(|value| {
                p.group.is_none_or(|group| group == value.group)
                    && p.reference
                        .as_ref()
                        .is_none_or(|reference| presentation::matches_reference(value, reference))
            }) {
                options.push(LegalOption {
                    index: index.into(),
                    presentation: projected,
                    label: actor
                        .game
                        .view(PlayerId(p.seat as u8))
                        .option_label(index as usize)
                        .unwrap_or_default(),
                });
            }
            end = total;
        } else {
            let limit = p.page_size.unwrap_or(50).clamp(1, 100) as usize;
            let scan_end = end.saturating_add(10_000).min(total);
            while end < scan_end && options.len() < limit {
                if p.group.is_some_and(|filter| {
                    filter != presentation::group(&pending.kind, end as usize)
                }) {
                    end += 1;
                    continue;
                }
                let projected = if p.reference.is_some() {
                    presentation::option(&actor.game, viewer, actor.session.revision, end as usize)
                } else {
                    None
                };
                if p.reference.as_ref().is_some_and(|reference| {
                    projected
                        .as_ref()
                        .is_none_or(|value| !presentation::matches_reference(value, reference))
                }) {
                    end += 1;
                    continue;
                }
                let label = actor
                    .game
                    .view(PlayerId(p.seat as u8))
                    .option_label(end as usize)
                    .unwrap_or_default();
                if search.is_empty() || label.to_lowercase().contains(&search) {
                    options.push(LegalOption {
                        index: end.into(),
                        label,
                        presentation: projected.or_else(|| {
                            presentation::option(
                                &actor.game,
                                viewer,
                                actor.session.revision,
                                end as usize,
                            )
                        }),
                    });
                }
                end += 1;
            }
        }
        Ok(SessionOptions {
            kind: "legal_options".into(),
            session_id: p.session_id,
            revision: actor.session.revision,
            decision_id: p.decision_id,
            options,
            next_offset: (end < total).then_some(end.into()),
            total: total.into(),
        })
    }
    pub fn view(&mut self, p: &SessionViewParams) -> Result<SessionView> {
        self.load(p.session_id)?;
        let actor = &self.actors[&p.session_id];
        if p.seat
            .is_some_and(|seat| seat as usize >= actor.game.player_count())
        {
            return Err(invalid("viewer seat is out of range"));
        }
        // No-seat local view still uses an engine player view for public objects,
        // but omits all hands, private decisions and event text.
        let me = PlayerId(p.seat.unwrap_or(0) as u8);
        let view = actor.game.view(me);
        let objects = view.battlefield().len()
            + view.exile().len()
            + view.command().len()
            + actor.game.stack_items().len()
            + (0..actor.game.player_count())
                .map(|seat| view.graveyard(PlayerId(seat as u8)).len())
                .sum::<usize>()
            + (0..actor.game.player_count())
                .filter_map(|seat| p.seat.and_then(|_| view.visible_hand(PlayerId(seat as u8))))
                .map(<[kiln_types::ObjectId]>::len)
                .sum::<usize>();
        if objects > 4096 {
            return Err(fail(
                ErrorCode::ResourceLimit,
                "play board exceeds the bounded 4096-object snapshot",
            ));
        }
        let snapshot = view.snapshot();
        let mut players = Vec::new();
        for seat in 0..actor.game.player_count() {
            let seat = seat as u32;
            let player = view.player(PlayerId(seat as u8));
            let hand = if p.seat.is_some() {
                view.visible_hand(PlayerId(seat as u8))
                    .into_iter()
                    .flatten()
                    .filter_map(|id| view.object(*id))
                    .map(crate::replays::object)
                    .collect()
            } else {
                Vec::new()
            };
            players.push(BoardPlayer {
                seat,
                deck: actor.frozen.decks[seat as usize].clone(),
                in_game: player.in_game,
                life: player.life.into(),
                poison: player.poison,
                hand_count: (player.hand_count as u64).into(),
                library_count: (player.library_count as u64).into(),
                mana_pool: player.mana_pool,
                hand,
            });
        }
        let count = snapshot.battlefield.len()
            + snapshot.command.len()
            + snapshot.exile.len()
            + snapshot.stack.len()
            + snapshot.graveyards.iter().map(Vec::len).sum::<usize>()
            + players.iter().map(|p| p.hand.len()).sum::<usize>();
        if count > 4096 {
            return Err(fail(
                ErrorCode::ResourceLimit,
                "play board exceeds the bounded 4096-object snapshot",
            ));
        }
        let decision = actor
            .game
            .pending()
            .filter(|_| p.seat == actor.game.decider().map(|p| u32::from(p.0)))
            .map(|d| PlayDecision {
                decision_id: d.id.0.into(),
                kind: d.kind.name().into(),
                rule: d.cr.to_string(),
                deciding_seat: u32::from(d.player.0),
                controlling_seat: u32::from(actor.game.decider_for(d.player).0),
                option_count: (d.option_count() as u64).into(),
                context: presentation::context(&actor.game, me, actor.session.revision)
                    .map(Box::new),
                number_range: match &d.kind {
                    kiln_engine::DecisionKind::ChooseNumber { min, max, .. } => Some(NumberRange {
                        min: (*min).into(),
                        max: (*max).into(),
                    }),
                    _ => None,
                },
            });
        let (recent_events, event_log_error) = if let Some(seat) = p.seat {
            match friends::logs::recent_owner(&self.connection, &actor.session, seat) {
                Ok(events) => (events, None),
                Err(_) => (
                    Vec::new(),
                    Some(
                        "Game events are unavailable. Your accepted choices are preserved.".into(),
                    ),
                ),
            }
        } else {
            (Vec::new(), None)
        };
        Ok(SessionView {
            kind: "local_play_view".into(),
            session: actor.session.clone(),
            viewer_seat: p.seat,
            turn: snapshot.turn,
            step: format!("{:?}", snapshot.step),
            active_seat: u32::from(snapshot.active.0),
            priority_seat: actor
                .game
                .pending()
                .filter(|_| actor.session.state == SessionState::Running)
                .filter(|decision| {
                    matches!(decision.kind, kiln_engine::DecisionKind::Priority { .. })
                })
                .map(|decision| u32::from(decision.player.0)),
            controlling_seat: actor.game.decider().map(|seat| u32::from(seat.0)),
            pending_decision_id: actor.game.pending().map(|d| d.id.0.into()),
            decision,
            players,
            battlefield: snapshot
                .battlefield
                .into_iter()
                .map(crate::replays::object)
                .collect(),
            stack: snapshot
                .stack
                .into_iter()
                .rev()
                .enumerate()
                .map(|(index, entry)| BoardStackEntry {
                    object_ref: format!("stack-{}-{index}", actor.session.revision),
                    name: entry.name,
                    controller: u32::from(entry.controller.0),
                    ability: entry.ability.map(u32::from),
                    targets: entry.targets.iter().map(|t| format!("{t:?}")).collect(),
                })
                .collect(),
            graveyards: snapshot
                .graveyards
                .into_iter()
                .map(|zone| zone.into_iter().map(crate::replays::object).collect())
                .collect(),
            exile: snapshot
                .exile
                .into_iter()
                .map(crate::replays::object)
                .collect(),
            command: snapshot
                .command
                .into_iter()
                .map(crate::replays::object)
                .collect(),
            recent_events,
            event_log_error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prepared_policy_choice_recovers_without_policy_reinvocation() {
        let root = tempfile::tempdir().expect("root");
        let workspace = Workspace::open(root.path()).expect("workspace");
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cards-mini.jsonl");
        let (db, _) = kiln_data::build(&kiln_data::BuildInput {
            oracle_cards: &fixture,
            rulings: None,
            source: "synthetic".into(),
            source_date: "2026-10-20".into(),
        })
        .expect("data");
        let library = Library::build(&db, &[], &Default::default());
        let text = "Commander\n1 The Ninth Traveler\nDeck\n99 Emberfield\n";
        let value = serde_json::json!({"spec":"kiln-spec/1","name":"prepared-play","mode":"pod","games":1,"seed":1,"seating":"fixed","limits":{"coverage":"allow","max_turns":3},"decks":[{"id":"a","source":{"text":text}},{"id":"b","source":{"text":text}}],"policies":{"default":{"kind":"passive"}}});
        let run = ManagedExecutor::new(&workspace, &db, &library)
            .submit(
                "owner",
                "run",
                kiln_protocol::load_spec(&value.to_string())
                    .expect("spec")
                    .spec,
                root.path(),
                ExecutionProfile {
                    worker_slots: 1,
                    retention: Retention::Detailed,
                    billing_route: BillingRoute::LocalOrExternal,
                },
            )
            .expect("run");
        let mut sessions = Sessions::open(&workspace, &db, &library).expect("sessions");
        let session = sessions
            .create(
                "owner",
                &SessionCreateParams {
                    run_id: run.run_id,
                    game_index: 0.into(),
                    controllers: vec![SeatController::RustPolicy; 2],
                    idempotency_key: "create".into(),
                },
            )
            .expect("session");
        let view = sessions
            .view(&SessionViewParams {
                session_id: session.session_id,
                seat: Some(0),
            })
            .expect("view");
        let params = SessionMutateParams {
            session_id: session.session_id,
            expected_revision: session.revision,
            idempotency_key: "auto".into(),
            input: SessionAction::Automate {
                seat: 0,
                assignment_revision: 1.into(),
                decision_id: view.decision.expect("decision").decision_id,
            },
        };
        sessions.fault_after_prepare = true;
        assert!(sessions.mutate("owner", &params).is_err());
        drop(sessions);
        let journal = Connection::open(root.path().join(".kiln/sessions.sqlite")).expect("journal");
        let text: String = journal
            .query_row("SELECT data FROM play_inputs", [], |r| r.get(0))
            .expect("prepared");
        let record: Recorded = serde_json::from_str(&text).expect("record");
        assert!(matches!(record.input, SessionAction::Choose { .. }));
        assert!(record.post_hash.is_none());
        drop(journal);
        let mut sessions = Sessions::open(&workspace, &db, &library).expect("restart");
        let recovered = sessions
            .mutate("owner", &params)
            .expect("recover same request");
        assert_eq!(recovered.choice_offset.0, 1);
        assert_eq!(recovered.revision.0, 2);
        assert_eq!(sessions.mutate("owner", &params).expect("retry"), recovered);
        // Read-only presentation fixture: exercise an X-cost decision without
        // persisting its synthetic board into this session's original journal.
        let scenario=kiln_testkit::scenario::parse("scenario: kiln-scenario/1\nname: Numeric choice\nplayers:\n  - battlefield: [Test Mountain, Test Wastes, Test Wastes, Test Wastes]\n    hand: [Test Fireball]\n  - {}\nscript:\n  - choose: Cast Test Fireball\nexpect: {}\n","numeric").expect("scenario");
        let game =
            kiln_testkit::scenario::run(&scenario, &Arc::new(kiln_engine::CardPool::m3_test_set()))
                .expect("X-cost game");
        let decision = game.pending().expect("X cost").id.0;
        sessions
            .actors
            .get_mut(&session.session_id)
            .expect("cached")
            .game = game;
        let mut query = SessionOptionsParams {
            group: None,
            reference: None,
            session_id: session.session_id,
            seat: 0,
            assignment_revision: 1.into(),
            expected_revision: recovered.revision,
            decision_id: decision.into(),
            offset: 0.into(),
            page_size: Some(1),
            search: None,
            number: Some(3.into()),
        };
        let mapped = sessions.options(&query).expect("map number");
        assert_eq!(mapped.options[0].index.0, 3);
        assert_eq!(mapped.options[0].label, "Choose 3");
        query.number = None;
        query.search = Some("Choose 2".into());
        let filtered = sessions.options(&query).expect("search");
        assert_eq!(filtered.options[0].index.0, 2);
        query.number = Some(4.into());
        assert!(sessions.options(&query).is_err());
    }
}
