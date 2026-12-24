//! Read-only control authentication. This handle cannot construct a principal,
//! join, ready a seat, project game data or apply input. No native Game is loaded.
use super::*;
use rusqlite::OpenFlags;

pub struct FriendControls {
    workspace: Id,
    connection: Connection,
    presence: Arc<Presence>,
}
impl fmt::Debug for FriendControls {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FriendControls([HOST CONTROL HANDLE])")
    }
}
impl Sessions<'_> {
    /// A dedicated control worker may own this read-only handle. Dropping the
    /// actor invalidates it. It carries no authority to mutate a game or roster.
    pub fn friend_controls(&self) -> Result<FriendControls> {
        let connection = Connection::open_with_flags(
            self.workspace.root().join(".kiln/sessions.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        connection.busy_timeout(Duration::from_millis(50))?;
        connection.pragma_update(None, "query_only", true)?;
        Ok(FriendControls {
            workspace: self.workspace.id(),
            connection,
            presence: Arc::clone(&self.friend_connections),
        })
    }
}
impl FriendControls {
    pub fn heartbeat(&mut self, connection: &FriendConnection) -> Result<()> {
        heartbeat(&self.connection, self.workspace, &self.presence, connection)
    }
    pub fn disconnect(&self, connection: &FriendConnection) -> bool {
        disconnect(self.workspace, &self.presence, connection)
    }
    pub fn is_active(&self) -> bool {
        self.presence.alive.load(Ordering::Acquire)
    }
}
fn corrupt() -> crate::Error {
    fail(
        ErrorCode::ArtifactCorrupt,
        "friend control metadata is inconsistent",
    )
}
pub(super) fn validate_lease(
    lease: &Lease,
    connection: &FriendConnection,
    session: Id,
    role: FriendRole,
) -> Result<()> {
    if lease.nonce != connection.nonce
        || lease.session != session
        || lease.role != role
        || lease.seen.elapsed() >= LEASE_TTL
    {
        return Err(denied());
    }
    Ok(())
}
/// All reads share one WAL snapshot. A prepared handoff is already accepted;
/// reject its previous seat immediately, even before native apply/recovery.
fn authorize(
    connection: &Connection,
    workspace: Id,
    principal: &FriendPrincipal,
) -> Result<FriendRole> {
    if principal.workspace_id != workspace {
        return Err(denied());
    }
    let row: Option<(Option<u32>, Option<u64>, bool)> = connection.query_row(
        "SELECT seat,assignment_revision,revoked FROM friend_members WHERE id=?1 AND session=?2",
        params![principal.participant_id.to_string(), principal.session_id.to_string()],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).optional()?;
    let Some((seat, revision, false)) = row else {
        return Err(denied());
    };
    let role = FriendRole::from_columns(seat, revision)?;
    let data: Option<String> = connection
        .query_row(
            "SELECT data FROM play_sessions WHERE id=?1",
            [principal.session_id.to_string()],
            |r| r.get(0),
        )
        .optional()?;
    let data = data.ok_or_else(denied)?;
    if data.len() > 64 * 1024 {
        return Err(corrupt());
    }
    let session: PlaySession = serde_json::from_str(&data).map_err(|_| corrupt())?;
    if session.session_id != principal.session_id
        || session.revision.0 == 0
        || session.revision.0 > crate::sessions::MAX_CHOICES
        || session.assignments.len() > 8
    {
        return Err(corrupt());
    }
    super::super::check_role(&session, role)?;
    let pending: Vec<(u64, String, Option<String>)> = connection.prepare(
        "SELECT revision,json_extract(data,'$.input'),json_extract(data,'$.post_hash') FROM play_inputs WHERE session=?1 AND revision>?2 ORDER BY revision LIMIT 2"
    )?.query_map(params![principal.session_id.to_string(), session.revision.0], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<std::result::Result<_, _>>()?;
    if pending.len() > 1 {
        return Err(corrupt());
    }
    for (revision, input, post_hash) in pending {
        if revision != session.revision.0 + 1 || post_hash.is_some() || input.len() > 2048 {
            return Err(corrupt());
        }
        let input: SessionAction = serde_json::from_str(&input).map_err(|_| corrupt())?;
        match input {
            SessionAction::Handoff { seat: changed, .. } if seat == Some(changed) => {
                return Err(denied());
            }
            SessionAction::Automate { .. } => return Err(corrupt()),
            _ => {}
        }
    }
    if read(connection, principal.session_id)?.is_none() {
        return Err(denied());
    }
    Ok(role)
}
pub(super) fn heartbeat(
    connection: &Connection,
    workspace: Id,
    presence: &Presence,
    handle: &FriendConnection,
) -> Result<()> {
    if !presence.alive.load(Ordering::Acquire) {
        return Err(denied());
    }
    let transaction = connection.unchecked_transaction()?;
    let role = authorize(&transaction, workspace, &handle.principal)?;
    transaction.commit()?;
    let mut leases = presence.lock()?;
    let lease = leases
        .get_mut(&handle.principal.participant_id)
        .ok_or_else(denied)?;
    validate_lease(lease, handle, handle.principal.session_id, role)?;
    lease.seen = Instant::now();
    Ok(())
}
pub(super) fn disconnect(
    workspace: Id,
    presence: &Presence,
    connection: &FriendConnection,
) -> bool {
    if connection.principal.workspace_id != workspace {
        return false;
    }
    let Ok(mut leases) = presence.lock() else {
        return false;
    };
    let member = connection.principal.participant_id;
    if leases
        .get(&member)
        .is_some_and(|lease| lease.nonce == connection.nonce)
    {
        leases.remove(&member);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests;
