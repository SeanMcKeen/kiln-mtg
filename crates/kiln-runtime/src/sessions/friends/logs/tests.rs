use super::*;
use crate::sessions::friends::FRIEND_PROTOCOL;
use crate::sessions::friends::tests::{DATA, code, join, seat, setup};
fn params(id: Id) -> FriendLogsParams {
    FriendLogsParams {
        session_id: id,
        cursor: None,
        page_size: Some(100),
        search: None,
    }
}
fn all(
    store: &mut Sessions<'_>,
    who: &FriendPrincipal,
    p: &FriendLogsParams,
) -> Vec<FriendLogEntry> {
    let mut p = p.clone();
    let mut result = Vec::new();
    for _ in 0..100_000 {
        let page = store.logs_friend(who, &p).expect("log page");
        result.extend(page.entries);
        p.cursor = page.next_cursor;
        if p.cursor.is_none() {
            return result;
        }
    }
    panic!("cursor did not terminate")
}
fn advance(store: &mut Sessions<'_>, id: Id, key: &str) -> PlaySession {
    let view = store
        .view(&SessionViewParams {
            session_id: id,
            seat: None,
        })
        .expect("owner fixture");
    let seat = view.controlling_seat.expect("decider");
    store
        .mutate(
            "owner",
            &SessionMutateParams {
                session_id: id,
                expected_revision: view.session.revision,
                idempotency_key: key.into(),
                input: SessionAction::Choose {
                    seat,
                    assignment_revision: view.session.assignments[seat as usize].revision,
                    decision_id: view.pending_decision_id.expect("decision"),
                    option: 0.into(),
                },
            },
        )
        .expect("keep/pass")
}
#[test]
fn public_and_private_text_are_durable_and_later_knowledge_does_not_rewrite_history() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (_, p0) = join(&mut store, &session, seat(&session, 0));
    let (_, p1) = join(&mut store, &session, seat(&session, 1));
    let (token, observer) = join(&mut store, &session, FriendRole::Spectator);
    let query = params(session.session_id);
    let setup_rows = all(&mut store, &p0, &query);
    assert!(!setup_rows.is_empty());
    assert!(
        setup_rows
            .iter()
            .filter(|e| e.rule == "121.1")
            .all(|e| !e.text.contains("Emberfield"))
    );
    let mut private = None;
    for step in 0..80 {
        advance(&mut store, session.session_id, &format!("step-{step}"));
        for who in [&p0, &p1] {
            if let Some(entry) = all(&mut store, who, &query)
                .into_iter()
                .find(|e| e.revision > U64(1) && e.rule == "121.1" && e.text.contains("Emberfield"))
            {
                private = Some(entry);
                break;
            }
        }
        if private.is_some() {
            break;
        }
    }
    let private = private.expect("actual post-join draw");
    let public = all(&mut store, &observer, &query);
    let original = public
        .iter()
        .find(|e| e.event_index == private.event_index)
        .expect("same event")
        .clone();
    assert!(!original.text.contains("Emberfield"));
    for e in &public {
        assert!(!e.text.contains('#'));
    }
    let mut inspect = query.clone();
    inspect.search = Some("Emberfield".into());
    assert!(
        !all(&mut store, &observer, &inspect)
            .iter()
            .any(|e| e.event_index == private.event_index)
    );
    drop(store);
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("reopen");
    let observer = store
        .reconnect_friend(&token, FRIEND_PROTOCOL, &session.identity)
        .expect("reconnect");
    let after = all(&mut store, &observer, &query);
    assert_eq!(after, public);
    assert_eq!(
        after.iter().find(|e| e.event_index == private.event_index),
        Some(&original)
    );
}
#[test]
fn late_join_receives_prior_public_rows_without_previous_controller_private_text() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (_, p0) = join(&mut store, &session, seat(&session, 0));
    let (_, p1) = join(&mut store, &session, seat(&session, 1));
    let query = params(session.session_id);
    let mut found = None;
    for step in 0..80 {
        advance(&mut store, session.session_id, &format!("late-{step}"));
        for (seat, who) in [(0, &p0), (1, &p1)] {
            if let Some(row) = all(&mut store, who, &query)
                .into_iter()
                .find(|e| e.revision > U64(1) && e.rule == "121.1" && e.text.contains("Emberfield"))
            {
                found = Some((seat, who.clone(), row));
                break;
            }
        }
        if found.is_some() {
            break;
        }
    }
    let (seat, old, row) = found.expect("private draw");
    store
        .revoke_friend(session.session_id, old.participant_id())
        .expect("revoke");
    let current = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: None,
        })
        .expect("current")
        .session;
    let (_, late) = join(
        &mut store,
        &current,
        super::super::tests::seat(&current, seat),
    );
    let entries = all(&mut store, &late, &query);
    let historic = entries
        .iter()
        .find(|e| e.event_index == row.event_index)
        .expect("public past");
    assert!(!historic.text.contains("Emberfield"));
    assert!(
        store
            .view_friend(
                &late,
                &FriendViewParams {
                    session_id: session.session_id
                }
            )
            .expect("own current hand")
            .players[seat as usize]
            .hand
            .len()
            >= 7
    );
    assert_eq!(
        code(store.logs_friend(&old, &query)),
        ErrorCode::PermissionDenied
    );
}
#[test]
fn cursors_pin_snapshot_and_bind_member_filter_assignment_and_workspace() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (token, observer) = join(&mut store, &session, FriendRole::Spectator);
    let (_, other) = join(&mut store, &session, FriendRole::Spectator);
    let mut query = params(session.session_id);
    query.page_size = Some(1);
    let first = store.logs_friend(&observer, &query).expect("first");
    let cursor = first.next_cursor.clone().expect("cursor");
    for step in 0..5 {
        advance(&mut store, session.session_id, &format!("cursor-{step}"));
    }
    query.cursor = Some(cursor.clone());
    let rest = all(&mut store, &observer, &query);
    assert!(
        rest.iter()
            .all(|e| e.revision <= first.through_revision && e.event_index < first.snapshot_end)
    );
    assert_eq!(
        rest.len() + first.entries.len(),
        first.snapshot_end.0 as usize
    );
    assert_eq!(
        code(store.logs_friend(&other, &query)),
        ErrorCode::CursorExpired
    );
    let mut bad = query.clone();
    bad.search = Some("changed".into());
    assert_eq!(
        code(store.logs_friend(&observer, &bad)),
        ErrorCode::CursorExpired
    );
    let mut bad = query.clone();
    let mut tampered = cursor.clone();
    let last = tampered.pop().expect("tag");
    tampered.push(if last == '0' { '1' } else { '0' });
    bad.cursor = Some(tampered);
    assert_eq!(
        code(store.logs_friend(&observer, &bad)),
        ErrorCode::CursorExpired
    );
    drop(store);
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("reopen");
    let observer = store
        .reconnect_friend(&token, FRIEND_PROTOCOL, &session.identity)
        .expect("reconnect");
    assert_eq!(all(&mut store, &observer, &query), rest);
    let new = store
        .logs_friend(&observer, &params(session.session_id))
        .expect("fresh");
    assert!(new.through_revision > first.through_revision);
    store
        .revoke_friend(session.session_id, observer.participant_id())
        .expect("revoke");
    assert_eq!(
        code(store.logs_friend(&observer, &query)),
        ErrorCode::PermissionDenied
    );
}
#[test]
fn prepared_and_post_apply_crashes_recover_once_with_atomic_projection() {
    for after_apply in [false, true] {
        let root = tempfile::tempdir().expect("temp");
        let (workspace, session) = setup(root.path());
        let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
        let (token, _observer) = join(&mut store, &session, FriendRole::Spectator);
        let view = store
            .view(&SessionViewParams {
                session_id: session.session_id,
                seat: None,
            })
            .expect("view");
        let seat = view.controlling_seat.expect("decider");
        let input = SessionMutateParams {
            session_id: session.session_id,
            expected_revision: session.revision,
            idempotency_key: "uncertain".into(),
            input: SessionAction::Choose {
                seat,
                assignment_revision: session.assignments[seat as usize].revision,
                decision_id: view.pending_decision_id.expect("decision"),
                option: 0.into(),
            },
        };
        store.fault_after_prepare = !after_apply;
        store.fault_after_apply = after_apply;
        assert!(matches!(
            store.mutate("owner", &input),
            Err(crate::Error::Io(_))
        ));
        drop(store);
        let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("reopen");
        let observer = store
            .reconnect_friend(&token, FRIEND_PROTOCOL, &session.identity)
            .expect("recover");
        let result = store.mutate("owner", &input).expect("receipt");
        assert_eq!(result.choice_offset, U64(1));
        let rows = all(&mut store, &observer, &params(session.session_id));
        assert_eq!(store.mutate("owner", &input).expect("retry"), result);
        assert_eq!(
            all(&mut store, &observer, &params(session.session_id)),
            rows
        );
        assert_eq!(
            store
                .connection
                .query_row(
                    "SELECT COUNT(*) FROM friend_log_batches WHERE session=?1 AND revision=2",
                    params![session.session_id.to_string()],
                    |r| r.get::<_, u64>(0)
                )
                .expect("one batch"),
            1
        );
    }
}
#[test]
fn journal_admission_failure_preserves_accepted_input_and_remains_explicit_after_restart() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (token, observer) = join(&mut store, &session, FriendRole::Spectator);
    let mut head = read_head(&store.connection, session.session_id)
        .expect("head")
        .expect("head");
    head.bytes = MAX_SESSION_BYTES.into();
    let data = serde_json::to_string(&head).expect("head");
    let checksum = crate::json_hash::hash(&(session.session_id, &data)).expect("digest");
    store
        .connection
        .execute(
            "UPDATE friend_log_heads SET data=?1,checksum=?2 WHERE session=?3",
            params![data, checksum, session.session_id.to_string()],
        )
        .expect("admission fixture");
    let before: u64 = store
        .connection
        .query_row("SELECT COUNT(*) FROM friend_log_rows", [], |r| r.get(0))
        .expect("rows");
    let accepted = advance(&mut store, session.session_id, "limit");
    assert_eq!(accepted.choice_offset, U64(1));
    let board = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: Some(0),
        })
        .expect("board remains available");
    assert!(board.event_log_error.is_some());
    assert!(board.recent_events.is_empty());
    let concealed = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: None,
        })
        .expect("concealed");
    assert!(concealed.event_log_error.is_none());
    assert_eq!(
        code(store.logs_friend(&observer, &params(session.session_id))),
        ErrorCode::ResourceLimit
    );
    assert_eq!(
        store
            .connection
            .query_row("SELECT COUNT(*) FROM friend_log_rows", [], |r| r
                .get::<_, u64>(0))
            .expect("rows"),
        before
    );
    drop(store);
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("reopen");
    let observer = store
        .reconnect_friend(&token, FRIEND_PROTOCOL, &session.identity)
        .expect("recover accepted choice");
    assert_eq!(
        code(store.logs_friend(&observer, &params(session.session_id))),
        ErrorCode::ResourceLimit
    );
}
#[test]
fn missing_or_changed_selected_rows_fail_closed_in_reads_and_recovery() {
    for missing in [true, false] {
        let root = tempfile::tempdir().expect("temp");
        let (workspace, session) = setup(root.path());
        let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
        let (_, observer) = join(&mut store, &session, FriendRole::Spectator);
        if missing {
            store.connection.execute("DELETE FROM friend_log_rows WHERE session=?1 AND audience=-1 AND emission=(SELECT MAX(emission) FROM friend_log_rows WHERE session=?1)",params![session.session_id.to_string()]).expect("remove tail");
        } else {
            store.connection.execute("UPDATE friend_log_rows SET data='{}' WHERE session=?1 AND audience=-1 AND emission=0",params![session.session_id.to_string()]).expect("alter");
        }
        assert_eq!(
            code(store.logs_friend(&observer, &params(session.session_id))),
            ErrorCode::ArtifactCorrupt
        );
        store.discard_cached();
        assert_eq!(
            code(store.view(&SessionViewParams {
                session_id: session.session_id,
                seat: None
            })),
            ErrorCode::ArtifactCorrupt
        );
    }
}
#[test]
fn unknown_journal_version_and_oversized_or_invalid_scope_requests_fail() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (_, observer) = join(&mut store, &session, FriendRole::Spectator);
    let mut bad = params(session.session_id);
    bad.search = Some("x".repeat(257));
    assert_eq!(
        code(store.logs_friend(&observer, &bad)),
        ErrorCode::ValidationFailed
    );
    bad.search = None;
    bad.cursor = Some("x".repeat(4097));
    assert_eq!(
        code(store.logs_friend(&observer, &bad)),
        ErrorCode::CursorExpired
    );
    bad.cursor = None;
    bad.session_id = crate::new_id();
    assert_eq!(
        code(store.logs_friend(&observer, &bad)),
        ErrorCode::PermissionDenied
    );
    store
        .connection
        .execute_batch("UPDATE friend_log_format SET version=2; DROP TABLE friend_log_members;")
        .expect("future fixture");
    drop(store);
    assert_eq!(
        code(Sessions::open(&workspace, &DATA.0, &DATA.1)),
        ErrorCode::VersionMismatch
    );
    let connection = Connection::open(workspace.root().join(".kiln/sessions.sqlite")).expect("db");
    assert!(
        !connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='friend_log_members')",
                [],
                |r| r.get::<_, bool>(0)
            )
            .expect("not repaired")
    );
}

/// Reader stress fixture: exact checksummed projected rows, not an engine game
/// walkthrough. Native event-time correctness is tested separately above.
fn seed_reader_fixture(
    store: &mut Sessions<'_>,
    session: Id,
    count: usize,
    text: impl Fn(usize) -> String,
) {
    let head = read_head(&store.connection, session)
        .expect("head")
        .expect("head");
    let mut state = store.actors[&session].session.clone();
    state.revision.0 += 1;
    let mut rows = Vec::new();
    let mut bytes = 0;
    let mut digest = Sha256::new();
    digest.update(b"kiln-friend-log-batch/1\0");
    for i in 0..count {
        for audience in -1..2 {
            let entry = FriendLogEntry {
                event_index: U64(head.end.0 + i as u64),
                revision: state.revision,
                choice_offset: state.choice_offset,
                turn: 1,
                step: "PrecombatMain".into(),
                rule: "500.1".into(),
                text: text(i),
            };
            let data = serde_json::to_string(&entry).expect("entry");
            bytes += data.len();
            let checksum = row_digest(session, audience, &data);
            digest.update(checksum.as_bytes());
            rows.push(Row {
                audience,
                entry,
                data,
                checksum,
            });
        }
    }
    assert!(bytes < MAX_BATCH);
    let capture = Capture {
        record: BatchRecord {
            start: Some(head.end),
            end: Some(U64(head.end.0 + count as u64)),
            digest: format!("{:x}", digest.finalize()),
            rows: U64(rows.len() as u64),
            bytes: U64(bytes as u64),
            failure: None,
        },
        rows,
    };
    let tx = store.connection.transaction().expect("tx");
    persist(&tx, &state, capture).expect("projected fixture");
    tx.commit().expect("commit");
    store
        .actors
        .get_mut(&session)
        .expect("cached actor")
        .session = state;
}
#[test]
fn sparse_literal_unicode_search_continues_after_bounded_empty_scan() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (_, observer) = join(&mut store, &session, FriendRole::Spectator);
    seed_reader_fixture(&mut store, session.session_id, 10_050, |i| {
        if i == 10_049 {
            "Needle %_É".into()
        } else {
            "ordinary public event".into()
        }
    });
    let mut p = params(session.session_id);
    p.search = Some("needle %_é".into());
    let first = store.logs_friend(&observer, &p).expect("first scan");
    assert!(first.entries.is_empty());
    assert!(first.next_cursor.is_some());
    p.cursor = first.next_cursor;
    let rest = all(&mut store, &observer, &p);
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].text, "Needle %_É");
    let plan:String=store.connection.query_row("EXPLAIN QUERY PLAN SELECT emission FROM friend_log_rows INDEXED BY friend_log_emissions WHERE session=?1 AND emission>?2 ORDER BY emission LIMIT 10000",params![session.session_id.to_string(),0],|r|r.get(3)).expect("plan");
    assert!(plan.contains("friend_log_emissions"));
    assert!(!plan.contains("TEMP B-TREE"));
}
#[test]
fn byte_limited_pages_and_scan_windows_preserve_every_selected_row() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (_, observer) = join(&mut store, &session, FriendRole::Spectator);
    seed_reader_fixture(&mut store, session.session_id, 140, |_| "a".repeat(60_000));
    let mut p = params(session.session_id);
    let mut indices = Vec::new();
    let mut pages = 0;
    loop {
        let page = store.logs_friend(&observer, &p).expect("bounded page");
        assert!(serde_json::to_vec(&page).expect("wire").len() < 512 * 1024);
        indices.extend(page.entries.iter().map(|e| e.event_index.0));
        p.cursor = page.next_cursor;
        pages += 1;
        if p.cursor.is_none() {
            break;
        }
    }
    assert!(pages > 10);
    let state = store.actors[&session.session_id].session.clone();
    let preview = recent_owner(&store.connection, &state, 0).expect("bounded owner preview");
    assert!(serde_json::to_vec(&preview).expect("preview").len() < 256 * 1024 + 1024);
    assert!(preview.len() < 100);

    assert_eq!(
        indices,
        (0..read_head(&store.connection, session.session_id)
            .expect("head")
            .expect("head")
            .end
            .0)
            .collect::<Vec<_>>()
    );
    let mut search = params(session.session_id);
    search.search = Some("absent".into());
    let first = store
        .logs_friend(&observer, &search)
        .expect("bounded byte scan");
    assert!(first.entries.is_empty());
    assert!(first.next_cursor.is_some());
    search.cursor = first.next_cursor;
    assert!(all(&mut store, &observer, &search).is_empty());
}
#[test]
fn handoff_invalidates_log_cursor_and_new_controller_private_floor() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (_, old) = join(&mut store, &session, seat(&session, 0));
    let mut p = params(session.session_id);
    p.page_size = Some(1);
    let first = store.logs_friend(&old, &p).expect("first");
    p.cursor = first.next_cursor;
    let current = store
        .mutate(
            "owner",
            &SessionMutateParams {
                session_id: session.session_id,
                expected_revision: session.revision,
                idempotency_key: "log-handoff".into(),
                input: SessionAction::Handoff {
                    seat: 0,
                    assignment_revision: session.assignments[0].revision,
                    controller: SeatController::Human,
                },
            },
        )
        .expect("handoff");
    assert_eq!(
        code(store.logs_friend(&old, &p)),
        ErrorCode::PermissionDenied
    );
    let (_, new) = join(&mut store, &current, seat(&current, 0));
    assert_eq!(code(store.logs_friend(&new, &p)), ErrorCode::CursorExpired);
    let fresh = store
        .logs_friend(&new, &params(session.session_id))
        .expect("new scope");
    assert!(
        matches!(fresh.viewer,FriendViewer::Seat{assignment_revision,..} if assignment_revision==current.assignments[0].revision)
    );
}
