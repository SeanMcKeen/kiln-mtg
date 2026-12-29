//! Presentation of the current authorized decision, never a second rules engine.
//! Labels and submitted indices still come from the engine's original options.
use kiln_engine::{
    DecisionKind as D, Game, PendingDecision,
    decision::{Action, CardPurpose, DamageRecipient, ManaStep, OptionalKind},
    state::{Target, ZoneId},
};
use kiln_protocol::workspace::*;
use kiln_types::{ObjectId, PlayerId};
use std::collections::BTreeSet;
#[cfg(test)]
mod tests;

const MAX_ACTIVATIONS: usize = 16;
pub(in crate::sessions) fn ability_index(
    entries: impl Iterator<Item = (ObjectId, Option<u8>)>,
    source: ObjectId,
    ability: u8,
    nth: u8,
) -> Option<usize> {
    entries
        .enumerate()
        .filter(|(_, entry)| entry.0 == source && entry.1 == Some(ability))
        .nth(usize::from(nth))
        .map(|(index, _)| index)
}
fn visible(game: &Game, viewer: PlayerId, id: ObjectId) -> Option<PlayReference> {
    // Library identities are not stable board references, even during a search.
    // Offered library cards retain their authorized name and original option index.
    if matches!(game.object(id)?.zone, ZoneId::Library(_)) {
        return None;
    }
    if !game.view(viewer).can_see(id) {
        return None;
    }
    Some(PlayReference {
        id: PlayReferenceId::Object {
            object_ref: id.to_string(),
        },
        label: game.object_name(id)?.into(),
    })
}
fn player(seat: PlayerId) -> PlayReference {
    PlayReference {
        id: PlayReferenceId::Player {
            seat: u32::from(seat.0),
        },
        label: format!("Seat {}", u32::from(seat.0) + 1),
    }
}
fn stack(game: &Game, viewer: PlayerId, revision: U64, bottom: usize) -> Option<PlayReference> {
    let entries = game.stack_items();
    let item = entries.get(bottom)?;
    Some(PlayReference {
        id: PlayReferenceId::Stack {
            stack_ref: format!("stack-{revision}-{}", entries.len() - 1 - bottom),
        },
        label: game.view(viewer).definition(item.source_def).name.clone(),
    })
}
fn target(game: &Game, viewer: PlayerId, revision: U64, target: Target) -> Option<PlayReference> {
    match target {
        Target::Player(seat) => Some(player(seat)),
        Target::Object(id) => {
            if let Some(index) = game
                .stack_items()
                .iter()
                .position(|entry| entry.object == id && entry.ability.is_none())
            {
                stack(game, viewer, revision, index)
            } else {
                visible(game, viewer, id)
            }
        }
        Target::StackAbility {
            source,
            ability,
            nth,
        } => ability_index(
            game.stack_items()
                .iter()
                .map(|entry| (entry.object, entry.ability)),
            source,
            ability,
            nth,
        )
        .and_then(|index| stack(game, viewer, revision, index)),
    }
}
pub(super) fn group(kind: &D, index: usize) -> PlayOptionGroup {
    use PlayOptionGroup as G;
    match kind {
        D::Mulligan { .. } => {
            if index == 0 {
                G::Keep
            } else {
                G::Mulligan
            }
        }
        D::Priority { actions } => match actions.get(index) {
            Some(Action::Pass) => G::Pass,
            Some(Action::PlayLand(_)) => G::PlayLand,
            Some(Action::Cast(_)) => G::Cast,
            Some(Action::Activate { .. } | Action::ActivateMana { .. }) => G::Activate,
            None => G::Other,
        },
        D::ChooseTarget { targets, .. } => {
            if targets.get(index) == Some(&None) {
                G::NoTarget
            } else {
                G::Target
            }
        }
        D::PayMana { plans, .. } => {
            if index < plans.len() {
                G::PayMana
            } else {
                G::ManualMana
            }
        }
        D::ManaStep { steps, .. } => {
            if matches!(steps.get(index), Some(ManaStep::Activate { .. })) {
                G::Activate
            } else {
                G::PayMana
            }
        }
        D::DeclareAttacker { targets, .. } => {
            if targets.get(index) == Some(&None) {
                G::NoAttack
            } else {
                G::Attack
            }
        }
        D::DeclareBlocker { attackers, .. } => {
            if attackers.get(index) == Some(&None) {
                G::NoBlock
            } else {
                G::Block
            }
        }
        D::AssignDamage { .. } => G::AssignDamage,
        D::BottomCard { .. } | D::Discard { .. } | D::LegendRule { .. } => G::SelectCard,
        D::CommanderZone { .. } => {
            if index == 0 {
                G::Decline
            } else {
                G::Accept
            }
        }
        D::Optional {
            kind: OptionalKind::TapOrUntap,
            ..
        } => G::ChooseValue,
        D::Optional { .. } => {
            if index == 0 {
                G::Decline
            } else {
                G::Accept
            }
        }
        D::ChooseCard { cards, .. } => {
            if cards.get(index) == Some(&None) {
                G::Stop
            } else {
                G::SelectCard
            }
        }
        D::ChooseMana { .. }
        | D::ChooseName { .. }
        | D::ChooseNumber { .. }
        | D::ChooseColor { .. }
        | D::ChoosePlayer { .. }
        | D::ChooseCreatureType { .. }
        | D::ChooseFace { .. } => G::ChooseValue,
        D::ChooseAdditionalCost { .. } => G::Cost,
        D::RemoveCounterAmong { .. } => G::SelectCard,
        D::ChooseAttacked { .. } => G::Attack,
        D::Vote { extra: true, .. } if index == 0 => G::Decline,
        D::Vote { .. } => G::ChooseValue,
        D::ChooseMode { modes, .. } => {
            if modes.get(index) == Some(&None) {
                G::Stop
            } else {
                G::ChooseMode
            }
        }
        D::OrderTriggers { .. } => G::OrderTrigger,
        D::ChooseReplacement { .. } => G::Replacement,
        D::ProposeShortcut { .. } => {
            if index == 0 {
                G::Decline
            } else {
                G::Shortcut
            }
        }
        D::RespondShortcut { .. } => {
            if index == 0 {
                G::Accept
            } else {
                G::Shortcut
            }
        }
        D::ChangeTarget { .. } => {
            if index == 0 {
                G::Accept
            } else {
                G::Target
            }
        }
        D::ChooseCost { .. } | D::ChooseSymbolPay { .. } => G::Cost,
    }
}
fn source(kind: &D) -> Option<ObjectId> {
    match kind {
        D::ChooseTarget { spell, .. }
        | D::PayMana { spell, .. }
        | D::ManaStep { spell, .. }
        | D::ChooseMode { spell, .. }
        | D::ChangeTarget { spell, .. }
        | D::ChooseCost { spell, .. }
        | D::ChooseSymbolPay { spell, .. } => Some(*spell),
        D::DeclareAttacker { creature, .. }
        | D::DeclareBlocker { creature, .. }
        | D::ChooseAttacked { creature, .. } => Some(*creature),
        D::AssignDamage { source, .. }
        | D::Optional { source, .. }
        | D::ChooseCard { source, .. }
        | D::ChooseMana { source, .. }
        | D::ChooseName { source, .. }
        | D::ChooseNumber { source, .. }
        | D::ChoosePlayer { source, .. }
        | D::Vote { source, .. }
        | D::ChooseColor { source, .. } => Some(*source),
        D::CommanderZone { commander, .. } => Some(*commander),
        _ => None,
    }
}
fn groups(d: &PendingDecision) -> Vec<PlayOptionGroup> {
    use PlayOptionGroup as G;
    match &d.kind {
        D::ChooseMana { .. }
        | D::ChooseName { .. }
        | D::ChooseNumber { .. }
        | D::ChoosePlayer { .. }
        | D::ChooseColor { .. }
        | D::ChooseAttacked { .. }
        | D::AssignDamage { .. }
        | D::BottomCard { .. }
        | D::Discard { .. }
        | D::LegendRule { .. }
        | D::OrderTriggers { .. }
        | D::ChooseReplacement { .. }
        | D::ChooseCost { .. }
        | D::ChooseSymbolPay { .. } => vec![group(&d.kind, 0)],
        D::PayMana { plans, .. } => {
            if plans.is_empty() {
                vec![G::ManualMana]
            } else {
                vec![G::PayMana, G::ManualMana]
            }
        }
        D::Optional {
            kind: OptionalKind::TapOrUntap,
            ..
        } => vec![G::ChooseValue],
        _ => (0..d.option_count())
            .map(|index| group(&d.kind, index))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
    }
}
fn purpose(value: CardPurpose) -> &'static str {
    match value {
        CardPurpose::Search => "Search",
        CardPurpose::Discard => "Discard",
        CardPurpose::Sacrifice => "Sacrifice",
        CardPurpose::Exile => "Exile",
        CardPurpose::PutOnTop => "Put on top (last placed ends on top)",
        CardPurpose::PutOnBottom => "Put on bottom",
        CardPurpose::Take => "Take",
        CardPurpose::ReturnToHand => "Return to hand",
        CardPurpose::PutOntoBattlefield => "Put onto battlefield",
        CardPurpose::PutIntoGraveyard => "Put into graveyard",
        CardPurpose::PutCounters => "Put counters",
        CardPurpose::Copy => "Copy",
        CardPurpose::Enchant => "Enchant",
        CardPurpose::BeginOnBattlefield => "Begin on battlefield",
        CardPurpose::Tap => "Tap",
        CardPurpose::Untap => "Untap",
        CardPurpose::Damage => "Damage",
        CardPurpose::Splice => "Splice",
        CardPurpose::Choose => "Choose",
        CardPurpose::Encode => "Encode",
        CardPurpose::Enlist => "Enlist",
    }
}
pub(super) fn context(game: &Game, viewer: PlayerId, revision: U64) -> Option<PlayDecisionContext> {
    let pending = game.view(viewer).pending()?;
    Some(project_context(game, viewer, revision, pending))
}
fn project_context(
    game: &Game,
    viewer: PlayerId,
    revision: U64,
    d: &PendingDecision,
) -> PlayDecisionContext {
    let prompt = match &d.kind {
        D::Mulligan { .. } => "Keep this hand or take a mulligan.",
        D::BottomCard { .. } => {
            "Choose one card to put on the bottom. Repeat only when the game asks."
        }
        D::Priority { .. } => "Pass priority or choose one offered land, spell or ability.",
        D::ChooseTarget { .. } => "Choose the next offered target. Stop only when offered.",
        D::PayMana { .. } => "Choose one complete payment plan or pay manually.",
        D::ManaStep { .. } => "Activate or spend one offered mana step toward the remaining cost.",
        D::DeclareAttacker { .. } | D::ChooseAttacked { .. } => {
            "Choose what this creature attacks, or do not attack when offered."
        }
        D::DeclareBlocker { .. } => {
            "Choose what this creature blocks, or do not block when offered."
        }
        D::AssignDamage { .. } => "Assign the next single point of combat damage.",
        D::Discard { .. } => "Choose one card to discard. Repeat only when the game asks.",
        D::LegendRule { .. } => {
            "Choose the legendary permanent to keep; object identities distinguish copies."
        }
        D::CommanderZone { .. } => "Choose whether this commander moves to the command zone.",
        D::Optional { .. } => "Choose one of the offered responses to this effect.",
        D::ChooseCard { .. } => {
            "Choose the next offered card for this purpose. Stop only when offered."
        }
        D::ChooseMana { .. } => "Choose one offered mana outcome.",
        D::ChooseName { .. } => {
            "Search the offered card names, including an absent name only when offered."
        }
        D::ChooseNumber { .. } => {
            "Enter a number in the offered range and review its legal option."
        }
        D::ChoosePlayer { .. } => "Choose one offered player.",
        D::Vote { .. } => "Choose one offered vote or decline an additional vote when offered.",
        D::ChooseColor { .. } => "Choose one offered color.",
        D::ChooseMode { .. } => "Choose the next offered mode. Finish only when offered.",
        D::OrderTriggers { .. } => {
            "Choose the next trigger to put on the stack. The last placed resolves first."
        }
        D::ChooseReplacement { .. } => "Choose the next applicable replacement effect.",
        D::ProposeShortcut { .. } | D::RespondShortcut { .. } => {
            "Choose an offered loop count, acceptance or stopping point."
        }
        D::ChangeTarget { .. } => "Keep the current target or choose one offered replacement.",
        D::ChooseCost { .. } => "Choose one offered casting cost.",
        D::ChooseSymbolPay { .. } => "Choose how to pay the offered hybrid or Phyrexian symbol.",
        D::ChooseCreatureType { .. } => "Choose one offered type.",
        D::ChooseAdditionalCost { .. } => "Choose whether to pay an offered additional cost.",
        D::ChooseFace { .. } => "Choose the face to cast or play.",
        D::RemoveCounterAmong { .. } => "Choose the permanent to remove the next counter from.",
    };
    PlayDecisionContext {
        prompt: prompt.into(),
        source: source(&d.kind).and_then(|id| target(game, viewer, revision, Target::Object(id))),
        remaining: match &d.kind {
            D::BottomCard { remaining, .. }
            | D::Discard { remaining, .. }
            | D::AssignDamage { remaining, .. } => Some(*remaining),
            _ => None,
        },
        mulligans_taken: match d.kind {
            D::Mulligan { mulligans_taken } => Some(mulligans_taken),
            _ => None,
        },
        hand_count: matches!(
            d.kind,
            D::Mulligan { .. } | D::BottomCard { .. } | D::Discard { .. }
        )
        .then(|| (game.player_state(d.player).hand.len() as u64).into()),
        target_slot: match d.kind {
            D::ChooseTarget { slot, .. } => Some(u32::from(slot)),
            D::ChangeTarget { index, .. } => Some(u32::from(index)),
            _ => None,
        },
        purpose: match d.kind {
            D::ChooseCard { purpose: why, .. } => Some(purpose(why).into()),
            _ => None,
        },
        current_target: match d.kind {
            D::ChangeTarget { current, .. } => target(game, viewer, revision, current),
            _ => None,
        },
        remaining_mana: game
            .view(viewer)
            .remaining_mana_cost()
            .map(|cost| PlayManaCost {
                colored: cost.colored,
                colorless: cost.colorless,
                generic: cost.generic,
            }),
        groups: groups(d),
    }
}
pub(super) fn option(
    game: &Game,
    viewer: PlayerId,
    revision: U64,
    index: usize,
) -> Option<PlayOptionPresentation> {
    let decision = game.view(viewer).pending()?;
    if index >= decision.option_count() {
        return None;
    }
    Some(project_option(game, viewer, revision, decision, index))
}
fn project_option(
    game: &Game,
    viewer: PlayerId,
    revision: U64,
    d: &PendingDecision,
    index: usize,
) -> PlayOptionPresentation {
    let mut result = PlayOptionPresentation {
        group: group(&d.kind, index),
        source: source(&d.kind).and_then(|id| target(game, viewer, revision, Target::Object(id))),
        references: Vec::new(),
        payment: None,
        mana: None,
        value: None,
        card_name: None,
        details_omitted: false,
    };
    let mut picked = None;
    match &d.kind {
        D::Priority { actions } => {
            if let Some(action) = actions.get(index) {
                match action {
                    Action::Pass => {}
                    Action::PlayLand(id) | Action::Cast(id) => {
                        result.source = visible(game, viewer, *id);
                        picked = Some(*id);
                    }
                    Action::Activate { source, ability }
                    | Action::ActivateMana { source, ability } => {
                        result.source = visible(game, viewer, *source);
                        result.value = Some(format!("Ability {}", u32::from(*ability) + 1));
                    }
                }
            }
        }
        D::ChooseTarget { targets, .. } => {
            if let Some(Some(value)) = targets.get(index) {
                result
                    .references
                    .extend(target(game, viewer, revision, *value));
            }
        }
        D::ChangeTarget {
            current, options, ..
        } => {
            let value = if index == 0 {
                Some(current)
            } else {
                options.get(index - 1)
            };
            result
                .references
                .extend(value.and_then(|value| target(game, viewer, revision, *value)));
        }
        D::PayMana { plans, .. } => {
            if let Some(plan) = plans.get(index) {
                if plan.activations.len() > MAX_ACTIVATIONS {
                    result.details_omitted = true;
                } else {
                    let activations: Vec<_> = plan
                        .activations
                        .iter()
                        .map(|(id, ability, bag)| PlayManaActivation {
                            source: visible(game, viewer, *id),
                            ability: (*ability != kiln_engine::mana::CONVOKE)
                                .then_some(u32::from(*ability) + 1),
                            kind: if *ability == kiln_engine::mana::CONVOKE {
                                "convoke"
                            } else {
                                "mana_ability"
                            }
                            .into(),
                            contribution: bag.map(u32::from),
                        })
                        .collect();
                    result.references.extend(
                        activations
                            .iter()
                            .filter_map(|activation| activation.source.clone()),
                    );
                    result.payment = Some(PlayPaymentPlan {
                        activations,
                        spend: plan.spend,
                    });
                }
            }
        }
        D::ManaStep { steps, .. } => {
            if let Some(step) = steps.get(index) {
                match step {
                    ManaStep::Activate {
                        source,
                        ability,
                        bag,
                    } => {
                        result.references.extend(visible(game, viewer, *source));
                        result.value = Some(if *ability == kiln_engine::mana::CONVOKE {
                            "Convoke".into()
                        } else {
                            format!("Ability {}", u32::from(*ability) + 1)
                        });
                        result.mana = Some(bag.map(u32::from));
                    }
                    ManaStep::Spend(mana) => {
                        let mut bag = [0; 6];
                        bag[mana.index()] = 1;
                        result.mana = Some(bag);
                    }
                }
            }
        }
        D::BottomCard { cards, .. }
        | D::Discard { cards, .. }
        | D::LegendRule { candidates: cards } => picked = cards.get(index).copied(),
        D::ChooseCard { cards, .. } => picked = cards.get(index).copied().flatten(),
        D::DeclareAttacker {
            targets,
            planeswalkers,
            ..
        } => {
            if let Some(value) = targets.get(index) {
                result.references.extend(value.map(player));
            } else if let Some(id) = planeswalkers.get(index - targets.len()) {
                result.references.extend(visible(game, viewer, *id));
            }
        }
        D::DeclareBlocker { attackers, .. } => {
            if let Some(Some(id)) = attackers.get(index) {
                result.references.extend(visible(game, viewer, *id));
            }
        }
        D::AssignDamage { recipients, .. } => {
            if let Some(value) = recipients.get(index) {
                result.references.extend(match value {
                    DamageRecipient::Creature(id) => visible(game, viewer, *id),
                    DamageRecipient::Player(seat) => Some(player(*seat)),
                });
            }
        }
        D::ChooseAttacked {
            players,
            planeswalkers,
            ..
        } => {
            if let Some(seat) = players.get(index) {
                result.references.push(player(*seat));
            } else if let Some(id) = planeswalkers.get(index - players.len()) {
                result.references.extend(visible(game, viewer, *id));
            }
        }
        D::ChoosePlayer { players, .. } => {
            if let Some(seat) = players.get(index) {
                result.references.push(player(*seat));
            }
        }
        D::ChooseMana { options, .. } => {
            result.mana = options.get(index).map(|bag| bag.map(u32::from));
        }
        D::ChooseColor { colors, .. } => {
            result.value = colors.get(index).map(|color| format!("{color:?}"));
        }
        D::ChooseNumber { min, .. } => {
            result.value = Some((i128::from(*min) + index as i128).to_string());
        }
        D::ChooseName { names, .. } => {
            result.card_name = names
                .get(index)
                .copied()
                .flatten()
                .map(|def| game.view(viewer).definition(def).name.clone());
        }
        D::ChooseMode { modes, .. } => {
            result.value = modes
                .get(index)
                .copied()
                .flatten()
                .map(|mode| (u32::from(mode) + 1).to_string());
        }
        D::OrderTriggers { triggers } | D::ChooseReplacement { options: triggers } => {
            if let Some((id, _, ability)) = triggers.get(index) {
                result.source = visible(game, viewer, *id);
                result.value = Some(format!("Ability {}", u32::from(*ability) + 1));
            }
        }
        D::ProposeShortcut { counts } => {
            if index > 0 {
                result.value = counts.get(index - 1).map(ToString::to_string);
            }
        }
        D::RespondShortcut { proposed, stops } => {
            result.value = if index == 0 {
                proposed.map(|value| value.to_string())
            } else {
                stops.get(index - 1).map(ToString::to_string)
            }
        }
        _ => {}
    }
    if let Some(id) = picked {
        result.references.extend(visible(game, viewer, id));
        // Only explicit offered objects reach this branch, after decider authorization.
        result.card_name = game.object_name(id).map(str::to_owned);
    }
    result
}
pub(super) fn matches_reference(
    presentation: &PlayOptionPresentation,
    reference: &PlayReferenceId,
) -> bool {
    presentation
        .source
        .iter()
        .chain(presentation.references.iter())
        .any(|value| &value.id == reference)
}
