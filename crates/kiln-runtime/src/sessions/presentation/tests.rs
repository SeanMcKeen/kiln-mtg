use super::*;
use kiln_engine::{
    CardPool, GameBuilder,
    builder::PermanentOpts,
    card::ManaType,
    decision::{CastCost, PaymentPlan, SymbolPay},
};
use kiln_types::{Color, ManaSymbol};
use std::sync::Arc;
fn fixture() -> Game {
    let pool = Arc::new(CardPool::test_set());
    let forest = pool.by_name("Test Forest").expect("forest");
    let bear = pool.by_name("Test Bear").expect("bear");
    let mountain = pool.by_name("Test Mountain").expect("mountain");
    let mut builder = GameBuilder::new(pool, 2)
        .hand(PlayerId(0), vec![forest, bear])
        .hand(PlayerId(1), vec![mountain])
        .library(PlayerId(0), vec![mountain; 10])
        .library(PlayerId(1), vec![forest; 10]);
    for _ in 0..4 {
        builder = builder.permanent(PlayerId(0), forest, PermanentOpts::default());
    }
    builder.build()
}
fn decision(game: &Game, kind: D) -> PendingDecision {
    PendingDecision {
        id: game.pending().expect("pending").id,
        player: PlayerId(0),
        kind,
        cr: "117.1".parse().expect("CR"),
    }
}
#[test]
fn metadata_is_authorized_read_only_and_priority_references_preserve_original_indices() {
    let game = fixture();
    let hash = game.state_hash();
    let revision = U64(9007199254740993);
    let d = game.pending().expect("pending");
    assert!(matches!(d.kind, D::Priority { .. }));
    assert!(context(&game, PlayerId(1), revision).is_none());
    assert!(option(&game, PlayerId(1), revision, 0).is_none());
    assert!(option(&game, PlayerId(0), revision, d.option_count()).is_none());
    let context = context(&game, PlayerId(0), revision).expect("context");
    assert!(context.groups.contains(&PlayOptionGroup::Pass));
    assert!(context.groups.contains(&PlayOptionGroup::PlayLand));
    assert!(context.groups.contains(&PlayOptionGroup::Cast));
    let opponent = game.player_state(PlayerId(1)).hand[0].to_string();
    let mut cast = 0;
    for index in 0..d.option_count() {
        let value = option(&game, PlayerId(0), revision, index).expect("metadata");
        assert_eq!(value.group, group(&d.kind, index));
        assert!(
            !serde_json::to_string(&value)
                .expect("JSON")
                .contains(&opponent)
        );
        if value.group == PlayOptionGroup::Cast {
            cast += 1;
            let id = &value.source.as_ref().expect("source").id;
            assert!(matches_reference(&value, id));
        }
    }
    assert!(cast > 0);
    assert_eq!(game.state_hash(), hash);
}
#[test]
fn every_native_decision_has_context_and_indexed_presentation() {
    let game = fixture();
    let hand = game.player_state(PlayerId(0)).hand[0];
    let source = game.view(PlayerId(0)).battlefield()[0];
    let def = game.object(source).expect("object").def;
    let bag = [0, 0, 0, 0, 1, 0];
    let kinds = vec![
        D::Mulligan { mulligans_taken: 2 },
        D::BottomCard {
            remaining: 2,
            cards: vec![hand],
        },
        D::Priority {
            actions: vec![Action::Pass, Action::Cast(hand)],
        },
        D::ChooseTarget {
            spell: source,
            slot: 1,
            targets: vec![None, Some(Target::Player(PlayerId(1)))],
        },
        D::PayMana {
            spell: source,
            plans: vec![PaymentPlan {
                activations: Default::default(),
                spend: [0; 6],
            }],
        },
        D::ManaStep {
            spell: source,
            steps: vec![ManaStep::Spend(ManaType::Green)],
        },
        D::DeclareAttacker {
            creature: source,
            targets: vec![None, Some(PlayerId(1))],
            planeswalkers: vec![source],
        },
        D::DeclareBlocker {
            creature: source,
            attackers: vec![None, Some(source)],
        },
        D::AssignDamage {
            source,
            remaining: 3,
            recipients: vec![
                DamageRecipient::Creature(source),
                DamageRecipient::Player(PlayerId(1)),
            ],
        },
        D::Discard {
            remaining: 2,
            cards: vec![hand],
        },
        D::LegendRule {
            candidates: vec![source],
        },
        D::CommanderZone {
            commander: source,
            to: ZoneId::Graveyard(PlayerId(0)),
        },
        D::Optional {
            source,
            kind: OptionalKind::TapOrUntap,
        },
        D::ChooseCard {
            source,
            purpose: CardPurpose::PutOnTop,
            cards: vec![None, Some(hand)],
        },
        D::ChooseMana {
            source,
            options: vec![bag],
        },
        D::ChooseName {
            source,
            names: vec![None, Some(def)],
        },
        D::ChooseNumber {
            source,
            min: -3,
            max: 3,
            only: Vec::new(),
        },
        D::ChoosePlayer {
            source,
            players: vec![PlayerId(1)],
        },
        D::ChooseAttacked {
            creature: source,
            players: vec![PlayerId(1)],
            planeswalkers: vec![source],
        },
        D::Vote {
            source,
            choices: vec!["A".into(), "B".into()],
            extra: true,
        },
        D::ChooseColor {
            source,
            colors: vec![Color::Green],
            colorless: false,
        },
        D::ChooseMode {
            spell: source,
            modes: vec![None, Some(1)],
        },
        D::OrderTriggers {
            triggers: vec![(source, def, 0), (source, def, 0)],
        },
        D::ProposeShortcut {
            counts: vec![u64::MAX],
        },
        D::RespondShortcut {
            proposed: Some(u64::MAX),
            stops: vec![0, 1],
        },
        D::ChangeTarget {
            spell: source,
            index: 1,
            current: Target::Player(PlayerId(0)),
            options: vec![Target::Object(source)],
            must: false,
        },
        D::ChooseReplacement {
            options: vec![(source, def, 0)],
        },
        D::ChooseCost {
            spell: source,
            options: vec![CastCost::Normal],
        },
        D::ChooseSymbolPay {
            spell: source,
            symbol: ManaSymbol::Colored(Color::Green),
            options: vec![SymbolPay::TwoLife],
        },
    ];
    assert_eq!(kinds.len(), 29);
    for kind in kinds {
        let d = decision(&game, kind);
        let context = project_context(&game, PlayerId(0), U64(17), &d);
        assert!(!context.prompt.is_empty(), "{}", d.kind.name());
        for index in 0..d.option_count() {
            let meta = project_option(&game, PlayerId(0), U64(17), &d, index);
            assert!(
                context.groups.contains(&meta.group),
                "{} / {index}",
                d.kind.name()
            );
        }
    }
}
#[test]
fn hidden_library_references_are_omitted_but_offered_names_and_wide_values_remain_exact() {
    let game = fixture();
    let source = game.view(PlayerId(0)).battlefield()[0];
    let hidden = game.player_state(PlayerId(0)).library[0];
    let d = decision(
        &game,
        D::ChooseCard {
            source,
            purpose: CardPurpose::Search,
            cards: vec![Some(hidden)],
        },
    );
    let meta = project_option(&game, PlayerId(0), U64(7), &d, 0);
    assert!(meta.card_name.is_some());
    assert!(
        !serde_json::to_string(&meta)
            .expect("JSON")
            .contains(&hidden.to_string())
    );
    assert!(!matches_reference(
        &meta,
        &PlayReferenceId::Object {
            object_ref: hidden.to_string()
        }
    ));
    for min in [i64::MIN, i64::MAX - 2] {
        let d = decision(
            &game,
            D::ChooseNumber {
                source,
                min,
                max: min + 2,
                only: Vec::new(),
            },
        );
        assert_eq!(
            project_option(&game, PlayerId(0), U64(7), &d, 2).value,
            Some((i128::from(min) + 2).to_string())
        );
    }
    let d = decision(
        &game,
        D::ProposeShortcut {
            counts: vec![u64::MAX],
        },
    );
    assert_eq!(
        project_option(&game, PlayerId(0), U64(7), &d, 1)
            .value
            .as_deref(),
        Some("18446744073709551615")
    );
}
#[test]
fn mana_plans_distinguish_convoke_and_never_publish_a_partial_summary() {
    let game = fixture();
    let source = game.view(PlayerId(0)).battlefield()[0];
    let mut plan = PaymentPlan {
        activations: Default::default(),
        spend: [0, 0, 0, 0, 1, 0],
    };
    plan.activations
        .push((source, kiln_engine::mana::CONVOKE, [0, 0, 0, 0, 1, 0]));
    let d = decision(
        &game,
        D::PayMana {
            spell: source,
            plans: vec![plan.clone()],
        },
    );
    let meta = project_option(&game, PlayerId(0), U64(2), &d, 0);
    let activation = &meta.payment.expect("complete").activations[0];
    assert_eq!(activation.kind, "convoke");
    assert!(activation.ability.is_none());
    while plan.activations.len() <= MAX_ACTIVATIONS {
        plan.activations.push((source, 0, [0, 0, 0, 0, 1, 0]));
    }
    let d = decision(
        &game,
        D::PayMana {
            spell: source,
            plans: vec![plan],
        },
    );
    let meta = project_option(&game, PlayerId(0), U64(2), &d, 0);
    assert!(meta.details_omitted);
    assert!(meta.payment.is_none());
    assert!(meta.references.is_empty());
}
#[test]
fn identical_stack_abilities_keep_their_original_bottom_occurrence() {
    let game = fixture();
    let id = game.view(PlayerId(0)).battlefield()[0];
    let other = game.view(PlayerId(0)).battlefield()[1];
    let entries = [
        (id, Some(0)),
        (other, Some(0)),
        (id, None),
        (id, Some(1)),
        (id, Some(0)),
        (id, Some(0)),
    ];
    for (nth, bottom) in [(0, 0), (1, 4), (2, 5)] {
        assert_eq!(ability_index(entries.into_iter(), id, 0, nth), Some(bottom));
        assert_ne!(
            format!("stack-17-{}", entries.len() - 1 - bottom),
            "stack-17-99"
        );
    }
    assert_eq!(ability_index(entries.into_iter(), id, 0, 3), None);
}
#[test]
fn manual_payment_cost_comes_from_the_suspended_task_and_is_private() {
    let mut game = fixture();
    let d = game.pending().expect("priority");
    let D::Priority { actions } = &d.kind else {
        panic!("priority")
    };
    let index = actions
        .iter()
        .position(|action| matches!(action, Action::Cast(_)))
        .expect("cast");
    game.apply_option(index as u32).expect("cast");
    for _ in 0..8 {
        if matches!(game.pending().expect("decision").kind, D::PayMana { .. }) {
            break;
        }
        game.apply_option(0).expect("casting step");
    }
    let D::PayMana { plans, .. } = &game.pending().expect("payment").kind else {
        panic!("payment")
    };
    let manual = plans.len();
    game.apply_option(manual as u32).expect("manual");
    let cost = game.view(PlayerId(0)).remaining_mana_cost().expect("cost");
    assert_eq!(cost.total(), 2);
    assert!(game.view(PlayerId(1)).remaining_mana_cost().is_none());
    let hash = game.state_hash();
    let context = context(&game, PlayerId(0), U64(3)).expect("context");
    assert_eq!(
        context.remaining_mana.expect("remaining").generic,
        cost.generic
    );
    assert_eq!(game.state_hash(), hash);
}
