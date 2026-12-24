//! Durable friend credentials. No network listener or owner DTO is exposed here.
//!
//! All calls run on the existing single session worker. A connection keeps only
//! a Principal, then calls authorize_friend again before EVERY scoped operation.
//! Live projection, immutable history and opt-in lobby gates share this actor.
//! Transport pairing and host/join UI remain delivery gates.
use super::{Sessions, fail};
use crate::{Result, invalid, new_id};
use kiln_protocol::workspace::{
    EngineIdentity, ErrorCode, Id, PlaySession, SeatController, SessionState,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    time::{SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;

/// Separate from the workspace owner protocol. Not advertised until transport,
/// projected views and readiness are implemented and accepted.
pub const FRIEND_PROTOCOL: &str = kiln_protocol::workspace::FRIEND_WIRE_VERSION;
pub(super) mod lobby;
pub(in crate::sessions) mod logs;
mod projection;
pub use lobby::{FriendActivity, FriendConnection, FriendControls};

const INVITE_TTL_SECONDS: u64 = 15 * 60;
const MAX_INVITATIONS: u64 = 10_000;
const MAX_PENDING_PER_SESSION: u64 = 128;
const MAX_MEMBERS_PER_SESSION: u64 = 256;
const DENIED: &str = "friend credential unavailable or no longer authorized";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    Invitation,
    Reconnect,
}
impl TokenKind {
    fn prefix(self) -> &'static str {
        match self {
            Self::Invitation => "kiln-invite-1",
            Self::Reconnect => "kiln-reconnect-1",
        }
    }
}

/// Secret bearer credential, deliberately neither Serialize nor ordinary Debug.
/// Pass only over the paired TLS connection; keep reconnect credentials in the
/// client OS credential store before sending join. Never put them in URLs/logs.
pub struct FriendToken {
    kind: TokenKind,
    selector: Id,
    verifier: [u8; 32],
}
impl fmt::Debug for FriendToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FriendToken([REDACTED])")
    }
}
impl FriendToken {
    fn generate(kind: TokenKind) -> Result<Self> {
        let mut verifier = [0; 32];
        getrandom::fill(&mut verifier)
            .map_err(|_| std::io::Error::other("friend credential randomness unavailable"))?;
        Ok(Self {
            kind,
            selector: new_id(),
            verifier,
        })
    }
    /// Generate and durably save this on the client before joining. The host
    /// never needs to retain or reproduce the raw reconnect secret.
    pub fn new_reconnect() -> Result<Self> {
        Self::generate(TokenKind::Reconnect)
    }
    pub fn expose_secret(&self) -> String {
        use std::fmt::Write;
        let mut out = format!("{}:{}:", self.kind.prefix(), self.selector);
        for byte in self.verifier {
            write!(out, "{byte:02x}").expect("String write");
        }
        out
    }
    /// Strict canonical encoding; invalid input is never included in errors.
    pub fn parse_secret(value: &str) -> Result<Self> {
        if value.len() > 128 {
            return Err(denied());
        }
        let mut pieces = value.split(':');
        let kind = match pieces.next() {
            Some("kiln-invite-1") => TokenKind::Invitation,
            Some("kiln-reconnect-1") => TokenKind::Reconnect,
            _ => return Err(denied()),
        };
        let selector = pieces
            .next()
            .ok_or_else(denied)?
            .parse()
            .map_err(|_| denied())?;
        let hex = pieces.next().ok_or_else(denied)?;
        if pieces.next().is_some() || hex.len() != 64 {
            return Err(denied());
        }
        let mut verifier = [0; 32];
        for (output, pair) in verifier.iter_mut().zip(hex.as_bytes().as_chunks::<2>().0) {
            let digit = |b| match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                _ => None,
            };
            *output =
                (digit(pair[0]).ok_or_else(denied)? << 4) | digit(pair[1]).ok_or_else(denied)?;
        }
        Ok(Self {
            kind,
            selector,
            verifier,
        })
    }
    fn digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"kiln-friend-credential/1\0");
        hash.update(self.kind.prefix().as_bytes());
        hash.update([0]);
        hash.update(self.selector.to_string().as_bytes());
        hash.update([0]);
        hash.update(self.verifier);
        hash.finalize().into()
    }
}
fn denied() -> crate::Error {
    fail(ErrorCode::PermissionDenied, DENIED)
}
fn now() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| std::io::Error::other("system clock precedes Unix epoch").into())
}
fn check_hash(stored: &[u8], supplied: &FriendToken) -> bool {
    // Fixed-size comparison even for a corrupt row. Selector existence and SQL
    // timing are not constant time; no whole-request timing guarantee is claimed.
    let expected: [u8; 32] = stored.try_into().unwrap_or([0; 32]);
    bool::from(expected.ct_eq(&supplied.digest())) && stored.len() == 32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FriendRole {
    Seat {
        seat: u32,
        assignment_revision: kiln_protocol::workspace::U64,
    },
    Spectator,
}
impl FriendRole {
    fn columns(self) -> (Option<u32>, Option<u64>) {
        match self {
            Self::Seat {
                seat,
                assignment_revision,
            } => (Some(seat), Some(assignment_revision.0)),
            Self::Spectator => (None, None),
        }
    }
    fn from_columns(seat: Option<u32>, revision: Option<u64>) -> Result<Self> {
        match (seat, revision) {
            (None, None) => Ok(Self::Spectator),
            (Some(seat), Some(revision)) => Ok(Self::Seat {
                seat,
                assignment_revision: revision.into(),
            }),
            _ => Err(denied()),
        }
    }
}
/// Safe public invitation receipt. Secret is returned once, not journalled.
#[derive(Debug)]
pub struct FriendInvitation {
    pub invitation_id: Id,
    pub session_id: Id,
    pub role: FriendRole,
    pub expires_at_unix: u64,
    pub token: FriendToken,
}
/// Server-created connection identity. Cannot be deserialized or constructed by
/// caller-supplied role/seat fields. Revocation is rechecked by authorize_friend.
#[derive(Debug, Clone)]
pub struct FriendPrincipal {
    workspace_id: Id,
    participant_id: Id,
    session_id: Id,
}
impl FriendPrincipal {
    pub fn participant_id(&self) -> Id {
        self.participant_id
    }
    pub fn session_id(&self) -> Id {
        self.session_id
    }
}

pub(super) fn initialize(connection: &Connection) -> Result<()> {
    // Same FULL/WAL database and actor as the session journal. This is an
    // independent additive table version; the original play format stays v1.
    let existing: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='friend_format')",
        [],
        |r| r.get(0),
    )?;
    if existing {
        let version: i64 =
            connection.query_row("SELECT version FROM friend_format", [], |r| r.get(0))?;
        if version != 1 {
            return Err(fail(
                ErrorCode::VersionMismatch,
                "unsupported friend credential journal version",
            ));
        }
    }
    connection.execute_batch("BEGIN IMMEDIATE;
        CREATE TABLE IF NOT EXISTS friend_format(version INTEGER NOT NULL);
        INSERT INTO friend_format SELECT 1 WHERE NOT EXISTS(SELECT 1 FROM friend_format);
        CREATE TABLE IF NOT EXISTS friend_invitations(
            id TEXT PRIMARY KEY, session TEXT NOT NULL, token_hash BLOB NOT NULL CHECK(length(token_hash)=32),
            seat INTEGER, assignment_revision INTEGER, expires INTEGER NOT NULL,
            revoked INTEGER NOT NULL DEFAULT 0 CHECK(revoked IN (0,1)), consumed_by TEXT,
            CHECK((seat IS NULL AND assignment_revision IS NULL) OR (seat IS NOT NULL AND assignment_revision IS NOT NULL AND seat >= 0 AND assignment_revision > 0)));
        CREATE INDEX IF NOT EXISTS friend_invites_session ON friend_invitations(session, expires);
        CREATE TABLE IF NOT EXISTS friend_members(
            id TEXT PRIMARY KEY, session TEXT NOT NULL, token_hash BLOB NOT NULL CHECK(length(token_hash)=32),
            seat INTEGER, assignment_revision INTEGER, revoked INTEGER NOT NULL DEFAULT 0 CHECK(revoked IN (0,1)),
            CHECK((seat IS NULL AND assignment_revision IS NULL) OR (seat IS NOT NULL AND assignment_revision IS NOT NULL AND seat >= 0 AND assignment_revision > 0)));
        CREATE UNIQUE INDEX IF NOT EXISTS friend_seat_occupancy ON friend_members(session,seat,assignment_revision) WHERE revoked=0 AND seat IS NOT NULL;
        CREATE INDEX IF NOT EXISTS friend_members_session ON friend_members(session, revoked);
        CREATE TABLE IF NOT EXISTS friend_projection_keys(
            member TEXT PRIMARY KEY, key BLOB NOT NULL CHECK(length(key)=32));
        COMMIT;")?;
    let version: i64 =
        connection.query_row("SELECT version FROM friend_format", [], |r| r.get(0))?;
    if version != 1 {
        return Err(fail(
            ErrorCode::VersionMismatch,
            "unsupported friend credential journal version",
        ));
    }
    Ok(())
}
fn check_role(session: &PlaySession, role: FriendRole) -> Result<()> {
    if let FriendRole::Seat {
        seat,
        assignment_revision,
    } = role
    {
        let assignment = session.assignments.get(seat as usize).ok_or_else(denied)?;
        if assignment.seat != seat
            || assignment.revision != assignment_revision
            || assignment.controller != SeatController::Human
        {
            return Err(denied());
        }
    }
    Ok(())
}
impl Sessions<'_> {
    /// Owner-only API. The role is fixed by the host, never chosen during join.
    pub fn invite_friend(&mut self, session_id: Id, role: FriendRole) -> Result<FriendInvitation> {
        self.invite_friend_at(session_id, role, now()?)
    }
    fn invite_friend_at(
        &mut self,
        session_id: Id,
        role: FriendRole,
        time: u64,
    ) -> Result<FriendInvitation> {
        self.load(session_id)?;
        let session = &self.actors[&session_id].session;
        check_role(session, role)?;
        if matches!(
            session.state,
            SessionState::Complete | SessionState::Abandoned
        ) {
            return Err(fail(
                ErrorCode::InvalidTransition,
                "cannot invite to an ended session",
            ));
        }
        let expires = time
            .checked_add(INVITE_TTL_SECONDS)
            .filter(|v| *v <= i64::MAX as u64)
            .ok_or_else(|| invalid("friend invitation clock exceeds journal range"))?;
        let token = FriendToken::generate(TokenKind::Invitation)?;
        let (seat, revision) = role.columns();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Expired invitations can no longer recover a join; reconnect still can.
        tx.execute(
            "DELETE FROM friend_invitations WHERE expires<=?1",
            params![time],
        )?;
        let all: u64 = tx.query_row("SELECT COUNT(*) FROM friend_invitations", [], |r| r.get(0))?;
        let pending:u64=tx.query_row("SELECT COUNT(*) FROM friend_invitations WHERE session=?1 AND revoked=0 AND consumed_by IS NULL",params![session_id.to_string()],|r|r.get(0))?;
        if all >= MAX_INVITATIONS || pending >= MAX_PENDING_PER_SESSION {
            return Err(fail(
                ErrorCode::ResourceLimit,
                "friend invitation limit reached",
            ));
        }
        if let (Some(seat), Some(revision)) = (seat, revision) {
            let occupied:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM friend_members WHERE session=?1 AND seat=?2 AND assignment_revision=?3 AND revoked=0)",params![session_id.to_string(),seat,revision],|r|r.get(0))?;
            if occupied {
                return Err(fail(
                    ErrorCode::InvalidTransition,
                    "friend seat is already occupied",
                ));
            }
        }
        tx.execute("INSERT INTO friend_invitations(id,session,token_hash,seat,assignment_revision,expires) VALUES(?1,?2,?3,?4,?5,?6)",params![token.selector.to_string(),session_id.to_string(),token.digest().as_slice(),seat,revision,expires])?;
        tx.commit()?;
        Ok(FriendInvitation {
            invitation_id: token.selector,
            session_id,
            role,
            expires_at_unix: expires,
            token,
        })
    }
    /// Transport join preflights configured lobby and volatile capacity before
    /// consuming the durable invitation. Exact lost-reply retries keep both secrets.
    pub fn join_connected_friend(
        &mut self,
        invitation: &FriendToken,
        reconnect: &FriendToken,
        protocol: &str,
        identity: &EngineIdentity,
    ) -> Result<(FriendPrincipal, FriendConnection)> {
        self.join_connected_friend_scoped(None, invitation, reconnect, protocol, identity)
    }
    pub fn join_connected_friend_for_session(
        &mut self,
        session: Id,
        invitation: &FriendToken,
        reconnect: &FriendToken,
        protocol: &str,
        identity: &EngineIdentity,
    ) -> Result<(FriendPrincipal, FriendConnection)> {
        self.join_connected_friend_scoped(Some(session), invitation, reconnect, protocol, identity)
    }
    fn join_connected_friend_scoped(
        &mut self,
        expected_session: Option<Id>,
        invitation: &FriendToken,
        reconnect: &FriendToken,
        protocol: &str,
        identity: &EngineIdentity,
    ) -> Result<(FriendPrincipal, FriendConnection)> {
        if invitation.kind != TokenKind::Invitation || reconnect.kind != TokenKind::Reconnect {
            return Err(denied());
        }
        let row: Option<(String, Vec<u8>)> = self
            .connection
            .query_row(
                "SELECT session,token_hash FROM friend_invitations WHERE id=?1",
                [invitation.selector.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((session, digest)) = row else {
            return Err(denied());
        };
        if !check_hash(&digest, invitation) {
            return Err(denied());
        }
        let session: Id = session.parse().map_err(|_| denied())?;
        if expected_session.is_some_and(|expected| expected != session) {
            return Err(denied());
        }
        if !self.has_friend_lobby(session)? {
            return Err(denied());
        }
        self.admit_friend_connection(reconnect.selector)?;
        let principal = self.join_friend(invitation, reconnect, protocol, identity)?;
        let connection = self.connect_friend(&principal)?;
        Ok((principal, connection))
    }
    /// Client supplies and saves a fresh reconnect credential before join. A
    /// lost join reply retries BOTH same credentials; no raw secret is stored by
    /// the host and no second participant/seat assignment is created.
    pub fn join_friend(
        &mut self,
        invitation: &FriendToken,
        reconnect: &FriendToken,
        protocol: &str,
        identity: &EngineIdentity,
    ) -> Result<FriendPrincipal> {
        self.join_friend_at(invitation, reconnect, protocol, identity, now()?)
    }
    fn join_friend_at(
        &mut self,
        invitation: &FriendToken,
        reconnect: &FriendToken,
        protocol: &str,
        identity: &EngineIdentity,
        time: u64,
    ) -> Result<FriendPrincipal> {
        if invitation.kind != TokenKind::Invitation || reconnect.kind != TokenKind::Reconnect {
            return Err(denied());
        }
        if protocol != FRIEND_PROTOCOL {
            return Err(fail(
                ErrorCode::VersionMismatch,
                "incompatible friend protocol",
            ));
        }
        let row: Option<(String, Vec<u8>)> = self
            .connection
            .query_row(
                "SELECT session,token_hash FROM friend_invitations WHERE id=?1",
                params![invitation.selector.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((session_id, stored)) = row else {
            return Err(denied());
        };
        if !check_hash(&stored, invitation) {
            return Err(denied());
        }
        let session_id = session_id.parse().map_err(|_| denied())?;
        self.load(session_id)?;
        let session = &self.actors[&session_id].session;
        if &session.identity != identity {
            return Err(fail(
                ErrorCode::VersionMismatch,
                "incompatible friend engine or card data",
            ));
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (seat,revision,expires,revoked,consumed):(Option<u32>,Option<u64>,u64,bool,Option<String>)=tx.query_row("SELECT seat,assignment_revision,expires,revoked,consumed_by FROM friend_invitations WHERE id=?1",params![invitation.selector.to_string()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
        if revoked || expires <= time {
            return Err(denied());
        }
        check_role(session, FriendRole::from_columns(seat, revision)?)?;
        if let Some(consumed) = consumed {
            if consumed != reconnect.selector.to_string() {
                return Err(denied());
            }
            let member: Option<(Vec<u8>, bool)> = tx
                .query_row(
                    "SELECT token_hash,revoked FROM friend_members WHERE id=?1 AND session=?2",
                    params![consumed, session_id.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if !member.is_some_and(|(hash, revoked)| !revoked && check_hash(&hash, reconnect)) {
                return Err(denied());
            }
        } else {
            if matches!(
                session.state,
                SessionState::Complete | SessionState::Abandoned
            ) {
                return Err(denied());
            }
            let count: u64 = tx.query_row(
                "SELECT COUNT(*) FROM friend_members WHERE session=?1",
                params![session_id.to_string()],
                |r| r.get(0),
            )?;
            if count >= MAX_MEMBERS_PER_SESSION {
                return Err(fail(
                    ErrorCode::ResourceLimit,
                    "friend participant limit reached",
                ));
            }
            let occupied:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM friend_members WHERE id=?1 OR (session=?2 AND seat=?3 AND assignment_revision=?4 AND revoked=0))",params![reconnect.selector.to_string(),session_id.to_string(),seat,revision],|r|r.get(0))?;
            if occupied {
                return Err(denied());
            }
            tx.execute("INSERT INTO friend_members(id,session,token_hash,seat,assignment_revision) VALUES(?1,?2,?3,?4,?5)",params![reconnect.selector.to_string(),session_id.to_string(),reconnect.digest().as_slice(),seat,revision])?;
            tx.execute(
                "INSERT INTO friend_log_members(member,floor_revision) VALUES(?1,?2)",
                params![reconnect.selector.to_string(), session.revision.0 + 1],
            )?;
            tx.execute(
                "UPDATE friend_invitations SET consumed_by=?2 WHERE id=?1",
                params![
                    invitation.selector.to_string(),
                    reconnect.selector.to_string()
                ],
            )?;
        }
        tx.commit()?;
        Ok(FriendPrincipal {
            workspace_id: self.workspace.id(),
            participant_id: reconnect.selector,
            session_id,
        })
    }
    pub fn reconnect_friend_for_session(
        &mut self,
        session: Id,
        token: &FriendToken,
        protocol: &str,
        identity: &EngineIdentity,
    ) -> Result<FriendPrincipal> {
        if token.kind != TokenKind::Reconnect {
            return Err(denied());
        }
        let row: Option<(Vec<u8>, bool)> = self
            .connection
            .query_row(
                "SELECT token_hash,revoked FROM friend_members WHERE id=?1 AND session=?2",
                params![token.selector.to_string(), session.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if !row.is_some_and(|(hash, revoked)| !revoked && check_hash(&hash, token)) {
            return Err(denied());
        }
        self.reconnect_friend(token, protocol, identity)
    }
    /// Establish a connection identity, without granting an arbitrary seat.
    pub fn reconnect_friend(
        &mut self,
        token: &FriendToken,
        protocol: &str,
        identity: &EngineIdentity,
    ) -> Result<FriendPrincipal> {
        if token.kind != TokenKind::Reconnect {
            return Err(denied());
        }
        if protocol != FRIEND_PROTOCOL {
            return Err(fail(
                ErrorCode::VersionMismatch,
                "incompatible friend protocol",
            ));
        }
        let row: Option<(String, Vec<u8>, bool)> = self
            .connection
            .query_row(
                "SELECT session,token_hash,revoked FROM friend_members WHERE id=?1",
                params![token.selector.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((session, hash, revoked)) = row else {
            return Err(denied());
        };
        if revoked || !check_hash(&hash, token) {
            return Err(denied());
        }
        let principal = FriendPrincipal {
            workspace_id: self.workspace.id(),
            participant_id: token.selector,
            session_id: session.parse().map_err(|_| denied())?,
        };
        self.authorize_friend(&principal, principal.session_id)?;
        if &self.actors[&principal.session_id].session.identity != identity {
            return Err(fail(
                ErrorCode::VersionMismatch,
                "incompatible friend engine or card data",
            ));
        }
        Ok(principal)
    }
    /// Must be called on the session worker immediately before EVERY scoped read
    /// or mutation, including same-key recovery. A cached principal alone grants
    /// nothing. Role/assignment come from durable records, never a wire seat.
    pub fn authorize_friend(
        &mut self,
        principal: &FriendPrincipal,
        session_id: Id,
    ) -> Result<FriendRole> {
        if principal.workspace_id != self.workspace.id() || principal.session_id != session_id {
            return Err(denied());
        }
        let row:Option<(Option<u32>,Option<u64>,bool)>=self.connection.query_row("SELECT seat,assignment_revision,revoked FROM friend_members WHERE id=?1 AND session=?2",params![principal.participant_id.to_string(),session_id.to_string()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        let Some((seat, revision, false)) = row else {
            return Err(denied());
        };
        let role = FriendRole::from_columns(seat, revision)?;
        self.load(session_id)?;
        check_role(&self.actors[&session_id].session, role)?;
        Ok(role)
    }
    /// Seat-only operations. There is deliberately no automate, owner handoff,
    /// arbitrary-seat concession, pause, host-end, trace, replay or jobs variant.
    /// The actor's durable request table handles uncertain replies without a
    /// second engine application. Authorization always precedes deduplication.
    pub fn mutate_friend(
        &mut self,
        principal: &FriendPrincipal,
        p: &kiln_protocol::workspace::FriendMutationParams,
    ) -> Result<kiln_protocol::workspace::FriendMutationReceipt> {
        self.authorize_friend(principal, p.session_id)?;
        if self.has_friend_lobby(p.session_id)? {
            return Err(denied()); // Hosted matches require the current connection lease.
        }
        self.mutate_friend_authorized(principal, p)
    }
    fn mutate_friend_authorized(
        &mut self,
        principal: &FriendPrincipal,
        p: &kiln_protocol::workspace::FriendMutationParams,
    ) -> Result<kiln_protocol::workspace::FriendMutationReceipt> {
        use kiln_protocol::workspace::{
            FriendInput, FriendMutationReceipt, SessionAction, SessionMutateParams,
        };
        let FriendRole::Seat {
            seat,
            assignment_revision,
        } = self.authorize_friend(principal, p.session_id)?
        else {
            return Err(denied());
        };
        let input = match p.input {
            FriendInput::Choose {
                decision_id,
                option,
            } => SessionAction::Choose {
                seat,
                assignment_revision,
                decision_id,
                option,
            },
            FriendInput::Concede {} => SessionAction::Concede {
                seat,
                assignment_revision,
            },
        };
        let session = self.mutate(
            &format!(
                "friend:{}:{}",
                principal.workspace_id, principal.participant_id
            ),
            &SessionMutateParams {
                session_id: p.session_id,
                expected_revision: p.expected_revision,
                idempotency_key: p.idempotency_key.clone(),
                input,
            },
        )?;
        Ok(FriendMutationReceipt {
            session_id: session.session_id,
            revision: session.revision,
            state: session.state,
            choice_offset: session.choice_offset,
        })
    }
    pub fn revoke_friend_invitation(&mut self, session_id: Id, invitation_id: Id) -> Result<bool> {
        Ok(self.connection.execute(
            "UPDATE friend_invitations SET revoked=1 WHERE id=?1 AND session=?2 AND revoked=0",
            params![invitation_id.to_string(), session_id.to_string()],
        )? != 0)
    }
    pub fn revoke_friend(&mut self, session_id: Id, participant_id: Id) -> Result<bool> {
        // Retain the credential row as a tombstone: its selector cannot be reused
        // for a new invitation or a different membership after revocation.
        Ok(self.connection.execute(
            "UPDATE friend_members SET revoked=1 WHERE id=?1 AND session=?2 AND revoked=0",
            params![participant_id.to_string(), session_id.to_string()],
        )? != 0)
    }
}

#[cfg(test)]
mod tests;
