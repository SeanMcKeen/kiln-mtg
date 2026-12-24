//! Archived history must preserve engine behavior and existing projections.
//! These are equivalence tests, not remote-play authorization certification.
use kiln_engine::{
    CardPool, DecisionKind, Game, GameRules, GameSetup,
    decks::test_deck,
    history::{EventArchive, HistoryError, object_definitions},
    rng::GameRng,
};
use kiln_runtime::{Workspace, artifacts::EventSpool};
use kiln_types::PlayerId;
use std::sync::Arc;

#[test]
fn archived_prefix_preserves_choices_hashes_descriptions_and_determinization() {
    let root = tempfile::tempdir().expect("root");
    let workspace = Workspace::open(root.path()).expect("workspace");
    let archive = EventSpool::create(&workspace).expect("spool");
    let pool = Arc::new(CardPool::test_set());
    let setup = GameSetup {
        rules: GameRules {
            log_events: true,
            turn_limit: Some(30),
            ..Default::default()
        },
        decks: (0..2).map(|seat| test_deck(&pool, seat, 60)).collect(),
        seed: 104,
        first_player: None,
        commanders: Vec::new(),
    };
    let mut buffered = Game::new(Arc::clone(&pool), &setup).expect("game");
    let mut archived = buffered.clone();
    let mut rng = GameRng::new(891);
    let mut releases = 0;
    for step in 0..2000 {
        assert_eq!(archived.state_hash(), buffered.state_hash(), "step {step}");
        assert_eq!(archived.result(), buffered.result());
        if archived.retained_events().len() >= 128 {
            let range = archived.retained_event_range();
            archive
                .append(range.start, archived.retained_events())
                .expect("commit history");
            let handle: Arc<dyn EventArchive> = archive.clone();
            archived
                .archive_events_through(range.end, handle)
                .expect("release prefix");
            assert!(archived.retained_events().is_empty());
            assert_eq!(archived.state_hash(), buffered.state_hash());
            releases += 1;
            // Cross the archive/suffix boundary on the next release as well.
            let from = range.start.saturating_sub(7);
            let mut actual = Vec::new();
            archived
                .visit_described_history(from..range.end, |row| {
                    actual.push(row);
                    Ok(())
                })
                .expect("archived descriptions");
            let mut expected = Vec::new();
            buffered
                .visit_described_history(from..range.end, |row| {
                    expected.push(row);
                    Ok(())
                })
                .expect("buffered descriptions");
            assert_eq!(actual, expected);
            for seat in 0..2 {
                let viewer = PlayerId(seat);
                let mut actual = Vec::new();
                archived
                    .view(viewer)
                    .visit_events(from..range.end, |row| {
                        actual.push(row);
                        Ok(())
                    })
                    .expect("archived seat history");
                let mut expected = Vec::new();
                buffered
                    .view(viewer)
                    .visit_events(from..range.end, |row| {
                        expected.push(row);
                        Ok(())
                    })
                    .expect("buffered seat history");
                assert_eq!(actual, expected);
                let probe = archived.view(viewer).determinize(step);
                assert_eq!(
                    probe.state_hash(),
                    buffered.view(viewer).determinize(step).state_hash()
                );
                assert_eq!(probe.logged_event_count(), 0);
            }
            assert_eq!(
                archived
                    .historical_cause_before(range.end)
                    .expect("archived cause"),
                buffered
                    .historical_cause_before(range.end)
                    .expect("buffered cause")
            );
            for (offset, event) in buffered
                .events()
                .iter()
                .enumerate()
                .skip(from as usize)
                .take(20)
            {
                for (object, _) in object_definitions(event) {
                    assert_eq!(
                        archived
                            .historical_definition_at(offset as u64, object)
                            .expect("archived name"),
                        buffered
                            .historical_definition_at(offset as u64, object)
                            .expect("buffered name")
                    );
                }
            }
        }
        if buffered.is_over() {
            break;
        }
        let decision = buffered.pending().expect("decision");
        assert_eq!(
            serde_json::to_value(archived.pending()).expect("archived decision"),
            serde_json::to_value(buffered.pending()).expect("buffered decision")
        );
        let option = if matches!(decision.kind, DecisionKind::Priority { .. }) && rng.below(2) == 0
        {
            0
        } else {
            rng.index(decision.option_count()) as u32
        };
        buffered.apply_option(option).expect("buffered option");
        archived.apply_option(option).expect("archived option");
    }
    assert!(
        releases >= 2,
        "fixture did not cross multiple archive boundaries"
    );
    let end = archived.logged_event_count();
    let mut events = Vec::new();
    archived
        .visit_event_history(0..end, |seq, row| {
            assert_eq!(seq, events.len() as u64);
            events.push(row.clone());
            Ok(())
        })
        .expect("full mixed history");
    assert_eq!(events, buffered.events());
    assert_eq!(archived.state_hash(), buffered.state_hash());
    let clone = archived.clone();
    drop(archived);
    drop(archive);
    let mut count = 0;
    clone
        .visit_event_history(0..end, |_, _| {
            count += 1;
            Ok(())
        })
        .expect("clone keeps archive alive");
    assert_eq!(count, end);
}

#[test]
fn archive_rejects_unacknowledged_ranges_and_replacement_handles() {
    let root = tempfile::tempdir().expect("root");
    let workspace = Workspace::open(root.path()).expect("workspace");
    let archive = EventSpool::create(&workspace).expect("spool");
    let pool = Arc::new(CardPool::test_set());
    let setup = GameSetup {
        rules: GameRules {
            log_events: true,
            ..Default::default()
        },
        decks: (0..2).map(|seat| test_deck(&pool, seat, 60)).collect(),
        seed: 1,
        first_player: None,
        commanders: Vec::new(),
    };
    let mut game = Game::new(pool, &setup).expect("game");
    let end = game.logged_event_count();
    assert!(end > 0);
    let handle: Arc<dyn EventArchive> = archive.clone();
    assert_eq!(
        game.archive_events_through(end, Arc::clone(&handle)),
        Err(HistoryError::NotAcknowledged)
    );
    assert_eq!(game.retained_event_range().start, 0);
    archive.append(0, game.retained_events()).expect("commit");
    game.archive_events_through(end, Arc::clone(&handle))
        .expect("release");
    let replacement = EventSpool::create(&workspace).expect("other archive");
    replacement
        .append(
            0,
            std::iter::repeat_n(
                kiln_engine::Event::StepBegan {
                    step: kiln_engine::Step::Untap,
                },
                end as usize,
            ),
        )
        .expect("replacement contents");
    assert_eq!(
        game.archive_events_through(end, replacement),
        Err(HistoryError::DifferentArchive)
    );
    assert_eq!(
        archive.append(0, std::iter::empty::<kiln_engine::Event>()),
        Err(HistoryError::Range)
    );
    assert!(game.visit_event_history(0..end + 1, |_, _| Ok(())).is_err());
}
