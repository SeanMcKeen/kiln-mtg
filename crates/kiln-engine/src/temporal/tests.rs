use super::*;
use crate::{
    Action, CardPool, GameBuilder, GameRules, GameSetup, PermanentOpts, decision::CardPurpose,
};
use std::sync::Arc;
fn fixture() -> Game {
    let pool = Arc::new(CardPool::m3_test_set());
    let forest = pool.by_name("Test Forest").expect("forest");
    let bolt = pool.by_name("Test Bolt").expect("bolt");
    GameBuilder::new(pool, 2)
        .hand(PlayerId(0), vec![forest])
        .hand(PlayerId(1), vec![bolt])
        .library(PlayerId(0), vec![bolt; 10])
        .library(PlayerId(1), vec![forest; 10])
        .build()
}
#[test]
fn capture_is_opt_in_and_does_not_change_rules_hash_or_native_events() {
    let mut game = fixture();
    assert_eq!(game.drain_temporal_capture(), Err(TemporalError::Disabled));
    let hash = game.state_hash();
    let count = game.event_count;
    assert_eq!(game.enable_temporal_capture(), count);
    assert_eq!(game.enable_temporal_capture(), count);
    assert_eq!(hash, game.state_hash());
    let mut plain = game.clone();
    assert_eq!(plain.drain_temporal_capture(), Err(TemporalError::Disabled));
    game.apply_option(0).expect("pass");
    plain.apply_option(0).expect("pass");
    assert_eq!(game.state_hash(), plain.state_hash());
    assert_eq!(game.events(), plain.events());
    let batch = game.drain_temporal_capture().expect("batch");
    assert_eq!(batch.start_index, count);
    assert_eq!(batch.end_index, game.event_count);
    assert_eq!(
        batch.events.len() as u64,
        batch.end_index - batch.start_index
    );
    let empty = game.drain_temporal_capture().expect("empty");
    assert!(empty.events.is_empty());
    assert_eq!(empty.start_index, empty.end_index);
}
#[test]
fn old_draw_text_is_immutable_after_later_reveal_and_archive_reads() {
    let mut game = fixture();
    game.enable_temporal_capture();
    game.draw(PlayerId(0));
    let first = game.drain_temporal_capture().expect("draw");
    assert!(
        first
            .events
            .iter()
            .any(|e| e.public_text == "P1 draws a card")
    );
    assert!(
        first
            .events
            .iter()
            .any(|e| e.seat_text[0] == "P1 draws Test Bolt")
    );
    assert!(
        first
            .events
            .iter()
            .all(|e| !e.public_text.contains("Test Bolt") && !e.seat_text[1].contains("Test Bolt"))
    );
    let frozen = first.clone();
    let drawn = *game.player(PlayerId(0)).hand.last().expect("drawn");
    game.log(Event::Revealed {
        player: PlayerId(0),
        objects: vec![drawn],
    });
    let revealed = game.drain_temporal_capture().expect("reveal");
    assert!(revealed.events[0].public_text.contains("Test Bolt"));
    let _ = game.describe_events();
    assert_eq!(first, frozen);
    for e in first.events.iter().chain(&revealed.events) {
        assert!(!e.public_text.contains('#'));
        assert!(e.seat_text.iter().all(|t| !t.contains('#')));
    }
}
#[test]
fn zone_change_uses_visibility_before_old_generation_is_removed() {
    let mut game = fixture();
    game.enable_temporal_capture();
    let id = game.player(PlayerId(1)).hand[0];
    game.move_object(id, ZoneId::Library(PlayerId(1)), true)
        .expect("move");
    let row = game
        .drain_temporal_capture()
        .expect("batch")
        .events
        .pop()
        .expect("row");
    assert!(!row.public_text.contains("Test Bolt"));
    assert!(!row.seat_text[0].contains("Test Bolt"));
    assert!(row.seat_text[1].contains("Test Bolt"));
    assert!(game.object(id).is_none());
}
#[test]
fn face_down_exile_is_private_at_event_time_without_retroactive_naming() {
    let mut game = fixture();
    game.enable_temporal_capture();
    let id = game.player(PlayerId(0)).library[0];
    let new = game
        .move_object_with(id, ZoneId::Exile, true, |g, new| g.face_down.push(new))
        .expect("face down");
    let first = game.drain_temporal_capture().expect("batch");
    assert!(
        first
            .events
            .iter()
            .all(|e| !e.public_text.contains("Test Bolt")
                && e.seat_text.iter().all(|t| !t.contains("Test Bolt")))
    );
    game.face_down.clear();
    game.log(Event::Revealed {
        player: PlayerId(0),
        objects: vec![new],
    });
    let reveal = game.drain_temporal_capture().expect("reveal");
    assert!(reveal.events[0].public_text.contains("Test Bolt"));
    assert!(!first.events[0].public_text.contains("Test Bolt"));
}
#[test]
fn private_selection_and_control_changes_are_captured_at_each_event() {
    let mut game = fixture();
    game.enable_temporal_capture();
    let id = game.player(PlayerId(1)).hand[0];
    let d = PendingDecision {
        id: crate::DecisionId(99),
        player: PlayerId(1),
        kind: DecisionKind::ChooseCard {
            source: id,
            purpose: CardPurpose::PutOnTop,
            cards: vec![Some(id)],
        },
        cr: "701.23a".parse().expect("rule"),
    };
    game.controlled = Some((PlayerId(1), PlayerId(0)));
    game.temporal_selection(&d, 0);
    game.move_object(id, ZoneId::Library(PlayerId(1)), true)
        .expect("selected move");
    let first = game.drain_temporal_capture().expect("first");
    assert!(first.events[0].seat_text[0].contains("Test Bolt"));
    assert!(first.events[0].seat_text[1].contains("Test Bolt"));
    assert!(!first.events[0].public_text.contains("Test Bolt"));
    game.controlled = None;
    game.draw(PlayerId(1));
    let second = game.drain_temporal_capture().expect("second");
    assert!(
        second
            .events
            .iter()
            .all(|e| !e.seat_text[0].contains("Test Bolt"))
    );
    assert!(first.events[0].seat_text[0].contains("Test Bolt"));
}
#[test]
fn cloned_sandboxes_do_not_copy_or_emit_authoritative_rows() {
    let mut game = fixture();
    game.enable_temporal_capture();
    game.log(Event::LifeGained {
        player: PlayerId(0),
        amount: 2,
    });
    let mut sandbox = game.clone();
    assert_eq!(
        sandbox.drain_temporal_capture(),
        Err(TemporalError::Disabled)
    );
    sandbox.log(Event::LifeLost {
        player: PlayerId(1),
        amount: 3,
    });
    let rows = game.drain_temporal_capture().expect("rows");
    assert_eq!(rows.events.len(), 1);
    assert!(!rows.events[0].public_text.contains("loses"));
}
#[test]
fn overflow_fails_closed_without_retaining_or_delivering_partial_rows() {
    let mut game = fixture();
    game.enable_temporal_capture();
    let hash = game.state_hash();
    for _ in 0..=MAX_ROWS {
        game.log(Event::GameOver);
    }
    assert_eq!(
        game.drain_temporal_capture(),
        Err(TemporalError::ResourceLimit)
    );
    assert!(game.temporal.rows.is_empty());
    assert!(game.temporal.public_names.is_empty());
    assert_eq!(hash, game.state_hash());
    game.log(Event::GameOver);
    assert_eq!(
        game.drain_temporal_capture(),
        Err(TemporalError::ResourceLimit)
    );
    game.disable_temporal_capture();
    let start = game.enable_temporal_capture();
    game.log(Event::GameOver);
    let batch = game.drain_temporal_capture().expect("new interval");
    assert_eq!(batch.start_index, start);
    assert_eq!(batch.events.len(), 1);
}
#[test]
fn constructor_captures_initial_setup_without_changing_choices_or_hashes() {
    let pool = Arc::new(CardPool::test_set());
    let forest = pool.by_name("Test Forest").expect("forest");
    let setup = GameSetup {
        rules: GameRules::default(),
        decks: vec![vec![forest; 30]; 2],
        seed: 1,
        first_player: Some(PlayerId(0)),
        commanders: vec![],
    };
    let plain = Game::new(Arc::clone(&pool), &setup).expect("plain");
    let mut game = Game::new_with_temporal_capture(pool, &setup).expect("capture");
    assert_eq!(plain.state_hash(), game.state_hash());
    assert_eq!(plain.events(), game.events());
    let batch = game.drain_temporal_capture().expect("setup");
    assert_eq!(batch.start_index, 0);
    assert!(batch.events[0].public_text.contains("game starts"));
    assert_eq!(batch.events.len() as u64, batch.end_index);
}
#[test]
fn native_face_down_spell_marks_visibility_before_its_zone_event() {
    let pool = Arc::new(CardPool::m3_test_set());
    let swamp = pool.by_name("Test Swamp").expect("swamp");
    let bolt = pool.by_name("Test Bolt").expect("bolt");
    let seer = pool.by_name("Test Hoard Seer").expect("seer");
    let mut game = GameBuilder::new(pool, 2)
        .hand(PlayerId(0), vec![seer])
        .library(PlayerId(0), vec![bolt, swamp])
        .library(PlayerId(1), vec![swamp; 10])
        .permanent(PlayerId(0), swamp, PermanentOpts::default())
        .build();
    game.enable_temporal_capture();
    let mut plain = game.clone();
    let DecisionKind::Priority { actions } = &game.pending().expect("priority").kind else {
        panic!("priority")
    };
    let index = actions
        .iter()
        .position(|a| matches!(a, Action::Cast(_)))
        .expect("cast");
    game.apply_option(index as u32).expect("cast");
    plain.apply_option(index as u32).expect("plain cast");
    for _ in 0..20 {
        if !game.exile.is_empty() {
            break;
        }
        game.apply_option(0).expect("continue");
        plain.apply_option(0).expect("plain continue");
    }
    assert_eq!(game.exile.len(), 1);
    assert_eq!(game.state_hash(), plain.state_hash());
    assert_eq!(game.events(), plain.events());
    let batch = game.drain_temporal_capture().expect("batch");
    let exile = batch
        .events
        .iter()
        .find(|e| e.cr.to_string() == "400.7" && e.public_text.contains("to exile"))
        .expect("exile event");
    assert!(!exile.public_text.contains("Test Bolt"));
    assert!(exile.seat_text.iter().all(|t| !t.contains("Test Bolt")));
}

#[test]
fn byte_budget_and_single_audience_selection_fail_closed() {
    let mut game = fixture();
    game.enable_temporal_capture();
    game.log(Event::LifeGained {
        player: PlayerId(0),
        amount: 1,
    });
    let batch = game.drain_temporal_capture().expect("batch");
    assert_eq!(
        batch.events[0].text_for(None),
        Some(batch.events[0].public_text.as_str())
    );
    assert_eq!(
        batch.events[0].text_for(Some(PlayerId(0))),
        Some(batch.events[0].seat_text[0].as_str())
    );
    assert!(batch.events[0].text_for(Some(PlayerId(8))).is_none());
    game.log(Event::Chose {
        player: PlayerId(0),
        choice: "x".repeat(MAX_BYTES / 2),
    });
    assert_eq!(
        game.drain_temporal_capture(),
        Err(TemporalError::ResourceLimit)
    );
    assert!(game.temporal.rows.is_empty());
}
#[test]
fn shuffle_revokes_selected_library_identity_for_subsequent_hidden_moves() {
    let mut game = fixture();
    game.enable_temporal_capture();
    let id = game.player(PlayerId(1)).library[0];
    let d = PendingDecision {
        id: crate::DecisionId(99),
        player: PlayerId(0),
        kind: DecisionKind::ChooseCard {
            source: id,
            purpose: CardPurpose::Search,
            cards: vec![Some(id)],
        },
        cr: "701.23a".parse().expect("rule"),
    };
    game.temporal_selection(&d, 0);
    assert!(game.temporal.selected.contains_key(&id));
    game.log(Event::Shuffled {
        player: PlayerId(1),
    });
    assert!(!game.temporal.selected.contains_key(&id));
    game.move_object(id, ZoneId::Hand(PlayerId(1)), true)
        .expect("move");
    let batch = game.drain_temporal_capture().expect("batch");
    let row = batch.events.last().expect("move");
    assert!(!row.seat_text[0].contains("Test Forest"));
    assert!(row.seat_text[1].contains("Test Forest"));
}
#[test]
fn public_last_known_sources_survive_active_effects_then_are_pruned() {
    let mut game = fixture();
    let id = game.player(PlayerId(0)).hand[0];
    let source = game
        .move_object(id, ZoneId::Battlefield, true)
        .expect("public land");
    game.enable_temporal_capture();
    game.move_object(source, ZoneId::Graveyard(PlayerId(0)), true)
        .expect("leave");
    game.tasks
        .push(crate::engine::Task::FinishAbility { source, ability: 0 });
    let _ = game.drain_temporal_capture().expect("drain");
    assert!(game.temporal.public_names.contains_key(&source));
    game.log(Event::Damage {
        source,
        target: crate::Target::Player(PlayerId(1)),
        amount: 1,
        combat: false,
    });
    let batch = game.drain_temporal_capture().expect("damage");
    assert!(batch.events[0].public_text.contains("Test Forest"));
    game.tasks.pop();
    let _ = game.drain_temporal_capture().expect("prune");
    assert!(game.temporal.public_names.is_empty());
    assert_eq!(game.temporal.name_bytes, 0);
}
