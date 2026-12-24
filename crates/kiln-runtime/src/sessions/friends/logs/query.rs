use super::*;
use ring::hmac;
const PAGE_BYTES: usize = 512 * 1024;
const SCAN_BYTES: usize = 8 * 1024 * 1024;
const SCAN_ROWS: usize = 10_000;
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    version: u8,
    workspace: Id,
    member: Id,
    session: Id,
    epoch: Id,
    audience: i32,
    assignment: Option<U64>,
    floor: U64,
    revision: U64,
    end: U64,
    after: Option<U64>,
    search: String,
}
fn expired() -> crate::Error {
    WorkspaceError::new(
        ErrorCode::CursorExpired,
        "friend log cursor is unavailable or does not match this view",
    )
    .into()
}
fn sign(data: &str, key: &[u8; 32]) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    let mut context = hmac::Context::with_key(&key);
    context.update(b"kiln-friend-log-cursor/1\0");
    context.update(data.as_bytes());
    use std::fmt::Write;
    let mut tag = String::new();
    for b in context.sign().as_ref() {
        write!(tag, "{b:02x}").expect("String");
    }
    tag
}
fn encode(cursor: &Cursor, key: &[u8; 32]) -> Result<String> {
    let data = serde_json::to_string(cursor)?;
    Ok(format!("{data}.{}", sign(&data, key)))
}
fn decode(value: &str, key: &[u8; 32]) -> Result<Cursor> {
    if value.len() > 4096 {
        return Err(expired());
    }
    let (data, tag) = value.rsplit_once('.').ok_or_else(expired)?;
    if tag.len() != 64 {
        return Err(expired());
    }
    let mut bytes = [0; 32];
    for (out, pair) in bytes.iter_mut().zip(tag.as_bytes().as_chunks::<2>().0) {
        let digit = |b| match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        };
        *out = (digit(pair[0]).ok_or_else(expired)? << 4) | digit(pair[1]).ok_or_else(expired)?;
    }
    let hkey = hmac::Key::new(hmac::HMAC_SHA256, key);
    // Verify the domain-prefixed input with the library's constant-time verifier.
    let mut message = b"kiln-friend-log-cursor/1\0".to_vec();
    message.extend_from_slice(data.as_bytes());
    hmac::verify(&hkey, &message, &bytes).map_err(|_| expired())?;
    serde_json::from_str(data).map_err(|_| expired())
}
impl Sessions<'_> {
    pub fn logs_friend(
        &mut self,
        principal: &FriendPrincipal,
        p: &FriendLogsParams,
    ) -> Result<FriendLogsPage> {
        let role = self.authorize_friend(principal, p.session_id)?;
        self.require_friend_started(p.session_id)?;
        let search = p.search.as_deref().unwrap_or("");
        if search.len() > 256 {
            return Err(invalid("friend log search exceeds 256 bytes"));
        }
        let search = search.to_lowercase();
        let key = self.projection_key(principal)?;
        let current = self.actors[&p.session_id].session.revision;
        let head = read_head(&self.connection, p.session_id)?.ok_or_else(corrupt)?;
        if head.revision != current {
            return Err(corrupt());
        }
        if head.failure.is_some() {
            return Err(WorkspaceError::new(
                ErrorCode::ResourceLimit,
                "projected session history is unavailable; accepted game choices are preserved",
            )
            .into());
        }
        // Older memberships get a durable conservative floor on first access.
        self.connection.execute(
            "INSERT OR IGNORE INTO friend_log_members(member,floor_revision) VALUES(?1,?2)",
            params![principal.participant_id.to_string(), current.0 + 1],
        )?;
        let floor: U64 = self.connection.query_row(
            "SELECT floor_revision FROM friend_log_members WHERE member=?1",
            params![principal.participant_id.to_string()],
            |r| r.get::<_, u64>(0).map(U64),
        )?;
        let (audience, assignment) = match role {
            FriendRole::Spectator => (-1, None),
            FriendRole::Seat {
                seat,
                assignment_revision,
            } => (seat as i32, Some(assignment_revision)),
        };
        let mut cursor = if let Some(value) = &p.cursor {
            let c = decode(value, &key)?;
            if c.version != 1
                || c.workspace != self.workspace.id()
                || c.member != principal.participant_id
                || c.session != p.session_id
                || c.epoch != head.epoch
                || c.audience != audience
                || c.assignment != assignment
                || c.floor != floor
                || c.search != search
                || c.revision > head.revision
                || c.after.is_some_and(|a| a >= c.end)
            {
                return Err(expired());
            }
            let boundary =
                read_batch(&self.connection, p.session_id, c.revision)?.ok_or_else(expired)?;
            if boundary.failure.is_some() || boundary.end != Some(c.end) {
                return Err(expired());
            }
            c
        } else {
            Cursor {
                version: 1,
                workspace: self.workspace.id(),
                member: principal.participant_id,
                session: p.session_id,
                epoch: head.epoch,
                audience,
                assignment,
                floor,
                revision: head.revision,
                end: head.end,
                after: None,
                search,
            }
        };
        let first = cursor.after.map_or(0, |a| a.0 + 1);
        let mut expected = first;
        let mut scanned = 0;
        let mut scan_bytes = 0;
        let mut size = 8192;
        let limit = p.page_size.unwrap_or(100).clamp(1, 100) as usize;
        let mut entries = Vec::new();
        let mut stopped_early = false;
        let mut statement=self.connection.prepare("SELECT audience,emission,revision,data,checksum FROM friend_log_rows INDEXED BY friend_log_emissions WHERE session=?1 AND emission>=?2 AND emission<?3 AND revision<=?4 AND ((audience=-1 AND (?5=-1 OR revision<?6)) OR (audience=?5 AND ?5>=0 AND revision>=?6)) ORDER BY emission LIMIT 10000")?;
        let mut rows = statement.query(params![
            p.session_id.to_string(),
            first,
            cursor.end.0,
            cursor.revision.0,
            audience,
            floor.0
        ])?;
        while let Some(row) = rows.next()? {
            let aud: i32 = row.get(0)?;
            let index: u64 = row.get(1)?;
            let revision: u64 = row.get(2)?;
            let data: String = row.get(3)?;
            let checksum: String = row.get(4)?;
            if index != expected
                || data.len() > MAX_TEXT * 6 + 4096
                || checksum != row_digest(p.session_id, aud, &data)
            {
                return Err(corrupt());
            }
            let entry: FriendLogEntry = serde_json::from_str(&data).map_err(|_| corrupt())?;
            if entry.event_index.0 != index
                || entry.revision.0 != revision
                || revision > cursor.revision.0
            {
                return Err(corrupt());
            }
            if scanned > 0 && scan_bytes + data.len() > SCAN_BYTES {
                stopped_early = true;
                break;
            }
            let matches = entry.text.to_lowercase().contains(&cursor.search);
            if matches && size + data.len() + 2 > PAGE_BYTES {
                if entries.is_empty() {
                    return Err(WorkspaceError::new(
                        ErrorCode::ResourceLimit,
                        "projected log row exceeds response bound",
                    )
                    .into());
                }
                stopped_early = true;
                break;
            }
            scanned += 1;
            scan_bytes += data.len();
            expected += 1;
            cursor.after = Some(index.into());
            if matches {
                size += data.len() + 2;
                entries.push(entry);
                if entries.len() == limit {
                    stopped_early = true;
                    break;
                }
            }
            if scanned >= SCAN_ROWS {
                stopped_early = true;
                break;
            }
        }
        // Natural exhaustion before the pinned end means a selected row is missing.
        if !stopped_early && expected < cursor.end.0 {
            return Err(corrupt());
        }
        let more = expected < cursor.end.0;
        if more && scanned == 0 {
            return Err(corrupt());
        }
        let next_cursor = if more {
            Some(encode(&cursor, &key)?)
        } else {
            None
        };
        Ok(FriendLogsPage {
            session_id: p.session_id,
            viewer: match role {
                FriendRole::Spectator => FriendViewer::Spectator {},
                FriendRole::Seat {
                    seat,
                    assignment_revision,
                } => FriendViewer::Seat {
                    seat,
                    assignment_revision,
                },
            },
            index_domain: FriendLogIndexDomain::NativeEmissionV1,
            through_revision: cursor.revision,
            snapshot_end: cursor.end,
            entries,
            next_cursor,
        })
    }
}
