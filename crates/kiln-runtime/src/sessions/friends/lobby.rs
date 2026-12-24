//! Host lobby and bounded ephemeral connection leases. No listener is enabled.
//! Durable start/readiness metadata never changes the native Game or its hash.
use super::{FriendPrincipal, FriendRole, Sessions, denied};
use crate::{Result, invalid, new_id, sessions::fail};
use kiln_protocol::workspace::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub const LEASE_TTL: Duration = Duration::from_secs(90);
const MAX_CONNECTIONS: usize = 1024;
const MAX_COMMANDS: u64 = 100_000;
#[derive(Debug, Clone, Copy)]
pub(in crate::sessions) struct Lease {
    nonce: Id,
    session: Id,
    role: FriendRole,
    seen: Instant,
    ready: bool,
}
mod controls;
pub use controls::FriendControls;
/// Short-lived shared presence only; native Game ownership remains on the actor.
#[derive(Debug)]
pub(in crate::sessions) struct Presence {
    alive: AtomicBool,
    leases: Mutex<BTreeMap<Id, Lease>>,
}
impl Default for Presence {
    fn default() -> Self {
        Self {
            alive: AtomicBool::new(true),
            leases: Mutex::new(BTreeMap::new()),
        }
    }
}
impl Presence {
    fn lock(&self) -> Result<MutexGuard<'_, BTreeMap<Id, Lease>>> {
        if !self.alive.load(Ordering::Acquire) {
            return Err(denied());
        }
        self.leases
            .lock()
            .map_err(|_| invalid("friend presence lock poisoned"))
    }
    pub(in crate::sessions) fn close(&self) {
        self.alive.store(false, Ordering::Release);
        self.leases
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}
/// Read-only idle/lifetime observer. Carries no membership or game authority.
#[derive(Debug, Clone)]
pub struct FriendActivity {
    presence: Arc<Presence>,
}
impl FriendActivity {
    pub fn active_count(&self) -> usize {
        self.presence
            .lock()
            .map(|leases| {
                leases
                    .values()
                    .filter(|l| l.seen.elapsed() < LEASE_TTL)
                    .count()
            })
            .unwrap_or(0)
    }
}
/// Server-created and connection-local. Never deserialize/serialize this handle.
/// Replacing a member's connection invalidates its previous handle immediately.
pub struct FriendConnection {
    principal: FriendPrincipal,
    nonce: Id,
}
impl fmt::Debug for FriendConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FriendConnection([REDACTED])")
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lobby {
    revision: U64,
    started: bool,
    remote: Vec<u32>,
    local_ready: BTreeMap<u32, U64>,
}
fn corrupt() -> crate::Error {
    fail(
        ErrorCode::ArtifactCorrupt,
        "friend lobby journal is inconsistent",
    )
}
fn transition(text: &str) -> crate::Error {
    fail(ErrorCode::InvalidTransition, text)
}
pub(in crate::sessions) fn initialize(connection: &Connection) -> Result<()> {
    let exists: bool = connection.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='friend_lobby_format' AND type='table')", [], |r|r.get(0))?;
    if exists {
        let version: i64 =
            connection.query_row("SELECT version FROM friend_lobby_format", [], |r| r.get(0))?;
        if version != 1 {
            return Err(fail(
                ErrorCode::VersionMismatch,
                "unsupported friend lobby journal version",
            ));
        }
    }
    connection.execute_batch("BEGIN IMMEDIATE;
        CREATE TABLE IF NOT EXISTS friend_lobby_format(version INTEGER NOT NULL);
        INSERT INTO friend_lobby_format SELECT 1 WHERE NOT EXISTS(SELECT 1 FROM friend_lobby_format);
        CREATE TABLE IF NOT EXISTS friend_lobby_sessions(session TEXT PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS friend_lobbies(session TEXT PRIMARY KEY,data TEXT NOT NULL,checksum TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS friend_host_responses(caller TEXT NOT NULL,key TEXT NOT NULL,digest TEXT NOT NULL,response TEXT NOT NULL,PRIMARY KEY(caller,key));
        COMMIT;")?;
    Ok(())
}
fn read(connection: &Connection, session: Id) -> Result<Option<Lobby>> {
    let row: Option<(String, String)> = connection
        .query_row(
            "SELECT data,checksum FROM friend_lobbies WHERE session=?1",
            [session.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    // Independent enrollment tombstone: loss of one metadata row must never
    // silently turn a gated match into an ordinary unhosted local session.
    let enrolled: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM friend_lobby_sessions WHERE session=?1)",
        [session.to_string()],
        |r| r.get(0),
    )?;
    let (data, checksum) = match (row, enrolled) {
        (None, false) => return Ok(None),
        (Some(row), true) => row,
        _ => return Err(corrupt()),
    };
    if data.len() > 16 * 1024 || crate::json_hash::hash(&(session, &data))? != checksum {
        return Err(corrupt());
    }
    let lobby: Lobby = serde_json::from_str(&data).map_err(|_| corrupt())?;
    if lobby.revision.0 == 0
        || lobby.revision.0 > MAX_COMMANDS
        || lobby.remote.len() > 8
        || lobby.local_ready.len() > 8
        || lobby.remote.windows(2).any(|w| w[0] >= w[1])
        || lobby.remote.iter().any(|s| *s >= 8)
        || lobby.local_ready.iter().any(|(s, r)| *s >= 8 || r.0 == 0)
    {
        return Err(corrupt());
    }
    Ok(Some(lobby))
}
fn ended(session: &PlaySession) -> bool {
    matches!(
        session.state,
        SessionState::Complete | SessionState::Abandoned
    )
}
impl Sessions<'_> {
    pub fn friend_activity(&self) -> FriendActivity {
        FriendActivity {
            presence: Arc::clone(&self.friend_connections),
        }
    }
    pub(in crate::sessions) fn admit_friend_connection(&self, member: Id) -> Result<()> {
        let mut leases = self.friend_connections.lock()?;
        leases.retain(|_, lease| lease.seen.elapsed() < LEASE_TTL);
        if leases.len() >= MAX_CONNECTIONS && !leases.contains_key(&member) {
            return Err(fail(
                ErrorCode::ResourceLimit,
                "friend connection limit reached",
            ));
        }
        Ok(())
    }
    pub(in crate::sessions) fn has_friend_lobby(&self, session: Id) -> Result<bool> {
        Ok(read(&self.connection, session)?.is_some())
    }
    pub(in crate::sessions) fn require_friend_started(&self, session: Id) -> Result<()> {
        if read(&self.connection, session)?.is_some_and(|l| !l.started) {
            return Err(transition(
                "friend match has not started; read lobby metadata instead",
            ));
        }
        Ok(())
    }
    fn live_seat(&self, session: &PlaySession, seat: u32) -> Option<Lease> {
        let assignment = session.assignments.get(seat as usize)?;
        let candidate = self
            .friend_connections
            .lock()
            .ok()?
            .iter()
            .find(|(_, lease)| {
                lease.session == session.session_id
                    && lease.seen.elapsed() < LEASE_TTL
                    && lease.role
                        == FriendRole::Seat {
                            seat,
                            assignment_revision: assignment.revision,
                        }
            })
            .map(|(member, lease)| (*member, *lease));
        // Never hold the presence mutex during SQLite I/O or native work.
        candidate
            .filter(|(member, _)| {
                self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM friend_members WHERE session=?1 AND id=?2 AND revoked=0)",
            params![session.session_id.to_string(), member.to_string()], |r| r.get::<_, bool>(0)
        ).unwrap_or(false)
            })
            .map(|(_, lease)| lease)
    }
    fn lobby_snapshot(&self, session: &PlaySession, lobby: &Lobby) -> FriendLobbyView {
        let seats = session
            .assignments
            .iter()
            .map(|assignment| {
                let remote = lobby.remote.contains(&assignment.seat);
                let lease = self.live_seat(session, assignment.seat);
                let ready = match assignment.controller {
                    SeatController::RustPolicy => true,
                    SeatController::ExternalAgent => false,
                    SeatController::Human if remote => lease.is_some_and(|l| l.ready),
                    SeatController::Human => {
                        lobby.local_ready.get(&assignment.seat) == Some(&assignment.revision)
                    }
                };
                FriendLobbySeat {
                    seat: assignment.seat,
                    assignment_revision: assignment.revision,
                    controller: assignment.controller,
                    remote,
                    connected: remote && lease.is_some(),
                    ready,
                }
            })
            .collect::<Vec<_>>();
        let waiting_for_seat = if lobby.started && session.state == SessionState::Running {
            self.actors[&session.session_id]
                .game
                .decider()
                .map(|s| u32::from(s.0))
                .filter(|s| {
                    seats.iter().any(|a| {
                        a.seat == *s
                            && a.remote
                            && a.controller == SeatController::Human
                            && !a.connected
                    })
                })
        } else {
            None
        };
        FriendLobbyView {
            session_id: session.session_id,
            session_revision: session.revision,
            session_state: session.state.clone(),
            lobby_revision: lobby.revision,
            phase: if ended(session) {
                FriendLobbyPhase::Ended
            } else if lobby.started {
                FriendLobbyPhase::Started
            } else {
                FriendLobbyPhase::Lobby
            },
            seats,
            waiting_for_seat,
        }
    }
    /// Owner-only; future RPC dispatch must keep this off the friend endpoint.
    /// Exact retries return the original receipt; read lobby again for live status.
    pub fn host_friend_lobby(
        &mut self,
        caller: &str,
        p: &FriendHostParams,
    ) -> Result<FriendLobbyView> {
        crate::sessions::key(&p.idempotency_key)?;
        self.load(p.session_id)?;
        let digest = crate::json_hash::hash(&("friends.host", p))?;
        let prior: Option<(String, String)> = self
            .connection
            .query_row(
                "SELECT digest,response FROM friend_host_responses WHERE caller=?1 AND key=?2",
                params![caller, p.idempotency_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((saved, response)) = prior {
            if saved != digest {
                return Err(fail(
                    ErrorCode::IdempotencyConflict,
                    "this key names another lobby command",
                ));
            }
            return serde_json::from_str(&response).map_err(Into::into);
        }
        let session = &self.actors[&p.session_id].session;
        if session.revision != p.expected_session_revision {
            return Err(fail(
                ErrorCode::RevisionConflict,
                "session changed; refresh lobby",
            ));
        }
        if ended(session) {
            return Err(transition("session has ended"));
        }
        let current = read(&self.connection, p.session_id)?;
        if current.as_ref().map(|l| l.revision) != p.expected_lobby_revision {
            return Err(fail(
                ErrorCode::RevisionConflict,
                "lobby changed; refresh lobby",
            ));
        }
        let mut lobby = match (&p.input, current) {
            (FriendHostAction::Open { remote_seats }, None) => {
                if session.revision.0 != 1
                    || session.choice_offset.0 != 0
                    || session.state != SessionState::Running
                {
                    return Err(transition(
                        "only an untouched session can become a friend lobby",
                    ));
                }
                if remote_seats.len() > session.assignments.len() {
                    return Err(invalid("too many remote seats"));
                }
                let mut remote = remote_seats.clone();
                remote.sort_unstable();
                if remote.len() > session.assignments.len()
                    || remote.windows(2).any(|w| w[0] == w[1])
                    || remote.iter().any(|s| {
                        session
                            .assignments
                            .get(*s as usize)
                            .is_none_or(|a| a.controller != SeatController::Human)
                    })
                    || session
                        .assignments
                        .iter()
                        .any(|a| a.controller == SeatController::ExternalAgent)
                {
                    return Err(invalid(
                        "remote seats must be distinct human seats; external agents are unavailable in friend matches",
                    ));
                }
                Lobby {
                    revision: 1.into(),
                    started: false,
                    remote,
                    local_ready: BTreeMap::new(),
                }
            }
            (FriendHostAction::Open { .. }, Some(_)) => {
                return Err(transition("friend lobby already exists"));
            }
            (_, None) => return Err(transition("friend lobby is not configured")),
            (_, Some(lobby)) => lobby,
        };
        if lobby.revision.0 >= MAX_COMMANDS {
            return Err(fail(
                ErrorCode::ResourceLimit,
                "lobby command limit reached",
            ));
        }
        match p.input {
            FriendHostAction::Open { .. } => {}
            FriendHostAction::Ready {
                seat,
                assignment_revision,
                ready,
            } => {
                if lobby.started {
                    return Err(transition("match already started"));
                }
                let assignment = session
                    .assignments
                    .get(seat as usize)
                    .ok_or_else(|| invalid("seat is out of range"))?;
                if assignment.revision != assignment_revision
                    || assignment.controller != SeatController::Human
                    || lobby.remote.contains(&seat)
                {
                    return Err(transition(
                        "only the current local human assignment can be marked ready by the host",
                    ));
                }
                if ready {
                    lobby.local_ready.insert(seat, assignment_revision);
                } else {
                    lobby.local_ready.remove(&seat);
                }
                lobby.revision.0 += 1;
            }
            FriendHostAction::Start {} => {
                if lobby.started {
                    return Err(transition("match already started"));
                }
                if self
                    .lobby_snapshot(session, &lobby)
                    .seats
                    .iter()
                    .any(|s| !s.ready)
                {
                    return Err(transition(
                        "all current seats must be ready and remote humans connected",
                    ));
                }
                lobby.started = true;
                lobby.revision.0 += 1;
            }
        }
        if let Some(reason) = self
            .workspace
            .storage_policy()
            .pause_reason(self.workspace.root())
        {
            return Err(fail(ErrorCode::ResourceLimit, &reason));
        }
        let response = self.lobby_snapshot(session, &lobby);
        let data = serde_json::to_string(&lobby)?;
        let checksum = crate::json_hash::hash(&(p.session_id, &data))?;
        let tx = self.connection.transaction()?;
        let count: u64 = tx.query_row("SELECT COUNT(*) FROM friend_host_responses", [], |r| {
            r.get(0)
        })?;
        if count >= MAX_COMMANDS {
            return Err(fail(
                ErrorCode::ResourceLimit,
                "workspace lobby command limit reached",
            ));
        }
        tx.execute(
            "INSERT OR IGNORE INTO friend_lobby_sessions(session) VALUES(?1)",
            [p.session_id.to_string()],
        )?;
        tx.execute("INSERT INTO friend_lobbies VALUES(?1,?2,?3) ON CONFLICT(session) DO UPDATE SET data=excluded.data,checksum=excluded.checksum",params![p.session_id.to_string(),data,checksum])?;
        tx.execute(
            "INSERT INTO friend_host_responses VALUES(?1,?2,?3,?4)",
            params![
                caller,
                p.idempotency_key,
                digest,
                serde_json::to_string(&response)?
            ],
        )?;
        tx.commit()?;
        Ok(response)
    }
    pub fn friend_lobby(&mut self, session_id: Id) -> Result<FriendLobbyView> {
        self.load(session_id)?;
        let lobby = read(&self.connection, session_id)?
            .ok_or_else(|| transition("friend lobby is not configured"))?;
        Ok(self.lobby_snapshot(&self.actors[&session_id].session, &lobby))
    }
    pub fn lobby_friend(
        &mut self,
        principal: &FriendPrincipal,
        session_id: Id,
    ) -> Result<FriendLobbyView> {
        self.authorize_friend(principal, session_id)?;
        self.friend_lobby(session_id)
    }
    /// Call after TLS/authentication, once per accepted transport connection.
    pub fn connect_friend(&mut self, principal: &FriendPrincipal) -> Result<FriendConnection> {
        let role = self.authorize_friend(principal, principal.session_id)?;
        let lobby = read(&self.connection, principal.session_id)?
            .ok_or_else(|| transition("friend lobby is not configured"))?;
        if let FriendRole::Seat { seat, .. } = role
            && !lobby.remote.contains(&seat)
        {
            return Err(denied());
        }
        let mut connections = self.friend_connections.lock()?;
        connections.retain(|_, l| l.seen.elapsed() < LEASE_TTL);
        if !connections.contains_key(&principal.participant_id)
            && connections.len() >= MAX_CONNECTIONS
        {
            return Err(fail(
                ErrorCode::ResourceLimit,
                "friend connection limit reached",
            ));
        }
        let nonce = new_id();
        connections.insert(
            principal.participant_id,
            Lease {
                nonce,
                session: principal.session_id,
                role,
                seen: Instant::now(),
                ready: false,
            },
        );
        Ok(FriendConnection {
            principal: principal.clone(),
            nonce,
        })
    }
    fn validate_connection(
        &mut self,
        connection: &FriendConnection,
        session: Id,
    ) -> Result<FriendRole> {
        let role = self.authorize_friend(&connection.principal, session)?;
        let connections = self.friend_connections.lock()?;
        let lease = connections
            .get(&connection.principal.participant_id)
            .ok_or_else(denied)?;
        controls::validate_lease(lease, connection, session, role)?;
        Ok(role)
    }
    /// Bounded metadata authentication only: no native cache recovery or CPU lease.
    pub fn heartbeat_friend(&mut self, connection: &FriendConnection) -> Result<()> {
        controls::heartbeat(
            &self.connection,
            self.workspace.id(),
            &self.friend_connections,
            connection,
        )
    }
    pub fn disconnect_friend(&mut self, connection: &FriendConnection) -> bool {
        controls::disconnect(self.workspace.id(), &self.friend_connections, connection)
    }
    /// Ephemeral, idempotent set operation. A new connection must ready again.
    pub fn ready_friend(
        &mut self,
        connection: &FriendConnection,
        p: &FriendReadyParams,
    ) -> Result<FriendLobbyView> {
        let role = self.validate_connection(connection, p.session_id)?;
        if !matches!(role, FriendRole::Seat { .. }) {
            return Err(denied());
        }
        let lobby = read(&self.connection, p.session_id)?
            .ok_or_else(|| transition("friend lobby is not configured"))?;
        if lobby.revision != p.expected_lobby_revision {
            return Err(fail(
                ErrorCode::RevisionConflict,
                "lobby changed; refresh lobby",
            ));
        }
        if lobby.started || ended(&self.actors[&p.session_id].session) {
            return Err(transition("session is no longer in its lobby"));
        }
        {
            let mut connections = self.friend_connections.lock()?;
            let lease = connections
                .get_mut(&connection.principal.participant_id)
                .ok_or_else(denied)?;
            controls::validate_lease(lease, connection, p.session_id, role)?;
            lease.ready = p.ready;
        }
        self.friend_lobby(p.session_id)
    }
    pub fn mutate_connected_friend(
        &mut self,
        connection: &FriendConnection,
        p: &FriendMutationParams,
    ) -> Result<FriendMutationReceipt> {
        self.validate_connection(connection, p.session_id)?;
        self.require_friend_started(p.session_id)?;
        self.mutate_friend_authorized(&connection.principal, p)
    }
    /// All future network reads must use connection-bound entry points too.
    pub fn view_connected_friend(
        &mut self,
        connection: &FriendConnection,
        p: &FriendViewParams,
    ) -> Result<FriendView> {
        self.validate_connection(connection, p.session_id)?;
        self.view_friend(&connection.principal, p)
    }
    pub fn options_connected_friend(
        &mut self,
        connection: &FriendConnection,
        p: &FriendOptionsParams,
    ) -> Result<FriendOptions> {
        self.validate_connection(connection, p.session_id)?;
        self.options_friend(&connection.principal, p)
    }
    pub fn logs_connected_friend(
        &mut self,
        connection: &FriendConnection,
        p: &FriendLogsParams,
    ) -> Result<FriendLogsPage> {
        self.validate_connection(connection, p.session_id)?;
        self.logs_friend(&connection.principal, p)
    }
    pub fn lobby_connected_friend(
        &mut self,
        connection: &FriendConnection,
        session_id: Id,
    ) -> Result<FriendLobbyView> {
        self.validate_connection(connection, session_id)?;
        self.friend_lobby(session_id)
    }
    pub(in crate::sessions) fn guard_friend_lifecycle(
        &self,
        session_id: Id,
        input: &SessionAction,
    ) -> Result<()> {
        let Some(lobby) = read(&self.connection, session_id)? else {
            return Ok(());
        };
        if let SessionAction::Handoff {
            controller: SeatController::ExternalAgent,
            ..
        } = input
        {
            return Err(transition(
                "external seat agents are unavailable in friend matches",
            ));
        }
        if !lobby.started && !matches!(input, SessionAction::Handoff { .. } | SessionAction::End) {
            return Err(transition(
                "host must start the ready friend lobby before play",
            ));
        }
        if matches!(
            input,
            SessionAction::Choose { .. } | SessionAction::Automate { .. }
        ) && self
            .lobby_snapshot(&self.actors[&session_id].session, &lobby)
            .waiting_for_seat
            .is_some()
        {
            return Err(fail(
                ErrorCode::ControllerRequired,
                "waiting for the remote controller to reconnect; no automatic takeover",
            ));
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests;
