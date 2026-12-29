//! Player views (`docs/03 Architecture/Hidden Information & Player Views.md`)
//! and human-readable option labels.
//!
//! Policies see only a [`PlayerView`]: public zones, their own hand, and
//! counts of hidden zones. Hidden objects' ids are never exposed, because
//! ids could otherwise correlate with card identities (Design Principle 5).

use kiln_cards::ir::CounterKind;
use kiln_types::{ObjectId, PlayerId};
use serde::Serialize;

use crate::card::{CardDef, DefId, ManaBag, ManaType};
use crate::decision::{
    Action, CardPurpose, CastCost, DamageRecipient, DecisionKind, ManaStep, OptionalKind,
    PendingDecision, SymbolPay,
};
use crate::engine::Game;
use crate::state::{Step, Target, TurnState, ZoneId};

/// A borrowed, redacted view of a game for one player.
#[derive(Debug, Clone, Copy)]
pub struct PlayerView<'g> {
    pub(crate) game: &'g Game,
    me: PlayerId,
}

/// An object the viewer can see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VisibleObject {
    pub id: ObjectId,
    pub def: DefId,
    pub name: String,
    pub owner: PlayerId,
    pub controller: PlayerId,
    pub zone: ZoneId,
    pub tapped: bool,
    pub damage: u32,
    /// Effective on the battlefield; printed elsewhere.
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    pub attacking: Option<PlayerId>,
    pub blocking: Option<ObjectId>,
    /// CR 122.
    pub counters: Vec<(CounterKind, u32)>,
    /// CR 111.
    pub token: bool,
    /// A commander (CR 903.3; public information).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub commander: bool,
}

/// A spell or ability on the stack (public, CR 400.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StackEntry {
    /// The spell, or the ability's source.
    pub object: ObjectId,
    pub def: DefId,
    pub name: String,
    pub controller: PlayerId,
    /// `Some(i)`: activated ability `i` of the source.
    pub ability: Option<u8>,
    pub targets: Vec<Target>,
    /// For a triggered ability: the object whose event triggered it
    /// ("whenever a Warrior attacks": that Warrior).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<ObjectId>,
}

/// Public facts about a player.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublicPlayer {
    pub id: PlayerId,
    pub in_game: bool,
    pub life: i64,
    pub poison: u32,
    pub hand_count: usize,
    pub library_count: usize,
    pub mana_pool: [u32; 6],
}

/// A serializable snapshot of a view (for LLMs, MCP, logs and the redaction auditor).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ViewSnapshot {
    pub me: PlayerId,
    pub turn: u32,
    pub active: PlayerId,
    pub step: Step,
    pub players: Vec<PublicPlayer>,
    pub hand: Vec<VisibleObject>,
    pub battlefield: Vec<VisibleObject>,
    /// Bottom first.
    pub stack: Vec<StackEntry>,
    pub graveyards: Vec<Vec<VisibleObject>>,
    pub exile: Vec<VisibleObject>,
    /// The command zone (CR 408; public, CR 400.2).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<VisibleObject>,
    /// The top card of the viewer's library, when they may look at it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_top: Option<VisibleObject>,
    /// The hand of the player the viewer controls this turn (CR 723.4).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub controlled_hand: Vec<VisibleObject>,
}

/// "Target Rhystic Study ability 1", with "[k]" telling identical ones apart.
fn stack_ability_label(verb: &str, source: &str, ability: u8, nth: u8) -> String {
    let mut s = format!("{verb} {source} ability {}", ability + 1);
    if nth > 0 {
        s.push_str(&format!(" [{}]", nth + 1));
    }
    s
}

/// Mana as symbols, e.g. `{C}{C}`.
fn bag_text(bag: &ManaBag) -> String {
    let mut s = String::new();
    for t in ManaType::ALL {
        for _ in 0..bag[t.index()] {
            s.push_str(t.symbol());
        }
    }
    s
}

impl Game {
    /// The view for `me`.
    pub fn view(&self, me: PlayerId) -> PlayerView<'_> {
        PlayerView { game: self, me }
    }

    /// Public-only object visibility, independent of any player's private
    /// hand, search choice or library-top permission. No arbitrary seat is used
    /// as a spectator authority.
    pub fn public_object(&self, id: ObjectId) -> Option<VisibleObject> {
        self.is_object_public(id)
            .then(|| self.view(PlayerId(0)).object(id))
            .flatten()
    }

    /// Cheap visibility predicate for public projections; no object/card clone.
    pub fn is_object_public(&self, id: ObjectId) -> bool {
        self.obj(id).is_some_and(|object| match object.zone {
            ZoneId::Hand(_) | ZoneId::Library(_) => false,
            ZoneId::Exile => !self.face_down.contains(&id),
            _ => true,
        })
    }

    /// Invariant 5: the view snapshot for `me` exposes no hidden object
    /// (another player's hand, any library).
    pub fn audit_view(&self, me: PlayerId) -> Result<(), String> {
        let snap = self.view(me).snapshot();
        let mut exposed: Vec<ObjectId> = snap
            .hand
            .iter()
            .chain(&snap.battlefield)
            .chain(&snap.exile)
            .chain(&snap.command)
            .chain(&snap.library_top)
            .chain(&snap.controlled_hand)
            .map(|o| o.id)
            .collect();
        // An ability's source may have left play (CR 113.7a); only spells are stack objects.
        exposed.extend(
            snap.stack
                .iter()
                .filter(|e| e.ability.is_none())
                .map(|e| e.object),
        );
        exposed.extend(snap.graveyards.iter().flatten().map(|o| o.id));
        for id in exposed {
            let Some(o) = self.obj(id) else {
                return Err(format!("view exposes dead object {id}"));
            };
            match o.zone {
                ZoneId::Library(p)
                    if !(self.sees_as(me, p) && self.top_card_visible(p) == Some(id))
                        && self.top_card_revealed(p) != Some(id) =>
                {
                    return Err(format!("view for {me} exposes library object {id}"));
                }
                ZoneId::Hand(p) if !self.sees_as(me, p) => {
                    return Err(format!("view for {me} exposes {p}'s hand object {id}"));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn name_of(&self, id: ObjectId) -> String {
        // Its current name (a copy has the copied name, CR 707.2).
        self.object_name(id)
            .map_or_else(|| format!("{id}"), str::to_owned)
    }

    /// A short label for option `i` of the pending decision, used by scenario
    /// scripts and human/LLM interfaces. Labels name cards, not ids.
    pub fn option_label(&self, i: usize) -> Option<String> {
        let d = self.pending.as_ref()?;
        Some(self.label(d, i))
    }

    fn label(&self, d: &PendingDecision, i: usize) -> String {
        self.label_with_names(d, i, |id| self.name_of(id))
    }

    fn label_with_names(
        &self,
        d: &PendingDecision,
        i: usize,
        name: impl Fn(ObjectId) -> String,
    ) -> String {
        let who = |id: ObjectId| {
            let n = name(id);
            match self.obj(id) {
                Some(o) if o.zone == ZoneId::Battlefield => format!("{n} ({})", o.controller),
                _ => n,
            }
        };
        match &d.kind {
            DecisionKind::Mulligan { .. } => if i == 0 { "Keep" } else { "Mulligan" }.to_owned(),
            DecisionKind::BottomCard { cards, .. } => format!("Bottom {}", name(cards[i])),
            DecisionKind::Discard { cards, .. } => format!("Discard {}", name(cards[i])),
            DecisionKind::Priority { actions } => match actions[i] {
                Action::Pass => "Pass".into(),
                Action::PlayLand(id) => format!("Play {}", name(id)),
                Action::Cast(id) => format!("Cast {}", name(id)),
                Action::ActivateMana { source, ability } => {
                    let list = self.mana_abilities_of(source);
                    let m = list.get(ability as usize).copied();
                    let verb = if m.is_some_and(|(_, m)| m.tap_only) {
                        "Tap"
                    } else {
                        "Activate"
                    };
                    let controller = self.obj(source).map_or(d.player, |o| o.controller);
                    let bags = m.map(|(r, m)| self.mana_ability_bags(r, m, source, controller));
                    let what = match bags.as_deref() {
                        Some([bag]) => bag_text(bag),
                        _ => "mana".to_owned(),
                    };
                    format!("{verb} {} for {what}", name(source))
                }
                // Abilities are numbered from 1 in printed order (labels avoid YAML-hostile brackets).
                // CR 702.37e: the decider controls it, so they know the card.
                Action::Activate { source, ability }
                    if self.face_down_card(source).is_some()
                        && self
                            .abilities_of(source)
                            .get(usize::from(ability))
                            .is_some_and(|(_, a)| {
                                matches!(a, kiln_cards::ir::Ability::Activated(x)
                                if matches!(x.effect, kiln_cards::ir::Effect::TurnFaceUp { .. }))
                            }) =>
                {
                    let real = self
                        .face_down_card(source)
                        .map(|d| self.def(d).name.clone());
                    format!("Turn {} face up", real.unwrap_or_default())
                }
                Action::Activate { source, ability } => {
                    format!("Activate {} ability {}", name(source), ability + 1)
                }
            },
            DecisionKind::ChooseTarget { targets, .. } => match targets[i] {
                None => "No more targets".into(),
                Some(Target::Player(p)) => format!("Target {p}"),
                Some(Target::Object(id)) => format!("Target {}", who(id)),
                Some(Target::StackAbility {
                    source,
                    ability,
                    nth,
                }) => stack_ability_label("Target", &name(source), ability, nth),
            },
            DecisionKind::PayMana { plans, .. } => match plans.get(i) {
                None => "Pay manually".into(),
                Some(plan) => {
                    let mut parts: Vec<String> = plan
                        .activations
                        .iter()
                        .map(|(id, _, _)| name(*id))
                        .collect();
                    let produced: u32 = plan
                        .activations
                        .iter()
                        .map(|(_, _, bag)| bag.iter().map(|n| u32::from(*n)).sum::<u32>())
                        .sum();
                    let pool_used = plan.spend.iter().sum::<u32>().saturating_sub(produced);
                    if pool_used > 0 {
                        parts.push(format!("{pool_used} from pool"));
                    }
                    format!("Pay with {}", parts.join(", "))
                }
            },
            DecisionKind::ManaStep { steps, spell } => match steps[i] {
                ManaStep::Activate {
                    source,
                    ability: crate::mana::DELVE,
                    ..
                } => format!("Delve {}", name(source)),
                ManaStep::Activate {
                    source,
                    bag,
                    ability: crate::mana::CONVOKE,
                } => {
                    // Improvise taps artifacts (CR 702.126a); convoke, creatures.
                    let improvise = self.obj(*spell).is_some_and(|o| {
                        self.def(o.def)
                            .abilities
                            .contains(&kiln_cards::ir::Ability::Keyword(
                                kiln_cards::ir::Keyword::Improvise,
                            ))
                    });
                    let how = if improvise { "Improvise" } else { "Convoke" };
                    format!("{how} with {} for {}", name(source), bag_text(&bag))
                }
                ManaStep::Activate { source, bag, .. } => {
                    format!("Tap {} for {}", name(source), bag_text(&bag))
                }
                ManaStep::Spend(m) => format!("Spend {m}"),
            },
            DecisionKind::DeclareAttacker {
                creature,
                targets,
                planeswalkers,
            } => match targets.get(i) {
                Some(None) => format!("{} doesn't attack", name(*creature)),
                Some(Some(p)) => format!("{} attacks {p}", name(*creature)),
                None => format!(
                    "{} attacks {}",
                    name(*creature),
                    who(planeswalkers[i - targets.len()])
                ),
            },
            DecisionKind::DeclareBlocker {
                creature,
                attackers,
            } => match attackers[i] {
                None => format!("{} doesn't block", name(*creature)),
                Some(a) => format!("{} blocks {}", name(*creature), who(a)),
            },
            DecisionKind::AssignDamage { recipients, .. } => match recipients[i] {
                DamageRecipient::Creature(id) => format!("1 damage to {}", who(id)),
                DamageRecipient::Player(p) => format!("1 damage to {p}"),
            },
            // Same-name permanents are told apart by position (1-based, battlefield order).
            DecisionKind::LegendRule { candidates } => {
                format!("Keep {} [{}]", name(candidates[i]), i + 1)
            }
            DecisionKind::CommanderZone { commander, to } => {
                let zone = match to {
                    ZoneId::Hand(_) => "hand",
                    ZoneId::Library(_) => "library",
                    ZoneId::Graveyard(_) => "graveyard",
                    _ => "exile",
                };
                let already = self.obj(*commander).is_some_and(|o| o.zone == *to);
                match (i, already) {
                    (0, true) => format!("Leave {} in {zone}", name(*commander)),
                    (0, false) => format!("Put {} into {zone}", name(*commander)),
                    _ => format!("Put {} into the command zone", name(*commander)),
                }
            }
            DecisionKind::Optional { kind, source } => match (kind, i) {
                (OptionalKind::May | OptionalKind::IfDoes, 0) => "No".into(),
                (OptionalKind::May | OptionalKind::IfDoes, _) => "Yes".into(),
                (OptionalKind::PayUnless, 0) => "Don't pay".into(),
                (OptionalKind::PayUnless, _) => "Pay".into(),
                // Casualty's optional sacrifice is offered as kicker's is
                // (CR 702.153a).
                (OptionalKind::Kicker, i)
                    if self.obj_def(*source).is_some_and(|d| {
                        d.abilities.iter().any(|a| {
                            matches!(
                                a,
                                kiln_cards::ir::Ability::Keyword(
                                    kiln_cards::ir::Keyword::Casualty(_)
                                )
                            )
                        })
                    }) =>
                {
                    if i == 0 {
                        "Don't pay casualty"
                    } else {
                        "Pay casualty"
                    }
                    .into()
                }
                // Conspire's optional tapping (CR 702.78a).
                (OptionalKind::Kicker, i)
                    if self.obj_def(*source).is_some_and(|d| {
                        d.abilities.contains(&kiln_cards::ir::Ability::Keyword(
                            kiln_cards::ir::Keyword::Conspire,
                        ))
                    }) =>
                {
                    if i == 0 { "Don't conspire" } else { "Conspire" }.into()
                }
                (OptionalKind::Kicker, 0) => "Don't kick".into(),
                (OptionalKind::Kicker, _) => "Kick".into(),
                (OptionalKind::Multikicker, 0) => "Don't pay multikicker".into(),
                (OptionalKind::Multikicker, _) => "Pay multikicker".into(),
                (OptionalKind::Replicate, 0) => "Don't replicate".into(),
                (OptionalKind::Replicate, _) => "Replicate".into(),
                (OptionalKind::Squad, 0) => "Don't pay squad".into(),
                (OptionalKind::Squad, _) => "Pay squad".into(),
                (OptionalKind::Buyback, 0) => "Don't pay buyback".into(),
                (OptionalKind::Buyback, _) => "Pay buyback".into(),
                (OptionalKind::ExploreToGraveyard(c), 0) => format!("Keep {} on top", name(*c)),
                (OptionalKind::ExploreToGraveyard(c), _) => {
                    format!("Put {} into the graveyard", name(*c))
                }
                (OptionalKind::Myriad(p), 0) => format!("No copy attacking {p}"),
                (OptionalKind::Myriad(p), _) => format!("Create a copy attacking {p}"),
                (OptionalKind::Proliferate(p), 0) => format!("Don't proliferate {p}"),
                (OptionalKind::Proliferate(p), _) => format!("Proliferate {p}"),
                (OptionalKind::Bargain, 0) => "Don't bargain".into(),
                (OptionalKind::Bargain, _) => "Bargain".into(),
                (OptionalKind::Gift, 0) => "Don't promise a gift".into(),
                (OptionalKind::Gift, _) => "Promise a gift".into(),
                (OptionalKind::Repeat, 0) => "Stop".into(),
                (OptionalKind::Repeat, _) => "Repeat".into(),
                (OptionalKind::KeepTapped, 0) => format!("Untap {}", name(*source)),
                (OptionalKind::KeepTapped, _) => format!("Keep {} tapped", name(*source)),
                (OptionalKind::Exert, 0) => format!("Don't exert {}", name(*source)),
                (OptionalKind::Exert, _) => format!("Exert {}", name(*source)),
                (OptionalKind::AssignAsUnblocked, 0) => "Assign to blockers".into(),
                (OptionalKind::AssignAsUnblocked, _) => "Assign as though unblocked".into(),
                (OptionalKind::TapOrUntap, 0) => "Tap".into(),
                (OptionalKind::TapOrUntap, _) => "Untap".into(),
            },
            DecisionKind::ChooseCard { purpose, cards, .. } => match cards[i] {
                None => "Stop".into(),
                Some(id) => {
                    let verb = match purpose {
                        CardPurpose::Search => "Find",
                        CardPurpose::Discard => "Discard",
                        CardPurpose::Sacrifice => "Sacrifice",
                        CardPurpose::Tap => "Tap",
                        CardPurpose::Exile => "Exile",
                        CardPurpose::PutOnTop => "Put on top",
                        CardPurpose::PutOnBottom => "Put on bottom",
                        CardPurpose::Take => "Take",
                        CardPurpose::ReturnToHand => "Return to hand",
                        CardPurpose::Untap => "Untap",
                        CardPurpose::PutOntoBattlefield => "Put onto the battlefield",
                        CardPurpose::PutIntoGraveyard => "Put into graveyard",
                        CardPurpose::PutCounters => "Put counters on",
                        CardPurpose::Copy => "Copy",
                        CardPurpose::Damage => "Damage",
                        CardPurpose::Enchant => "Enchant",
                        // A Chancellor's opening-hand action is a reveal
                        // (CR 103.6); a Leyline's begins on the battlefield.
                        CardPurpose::BeginOnBattlefield
                            if self.obj_def(id).and_then(|d| d.opening_hand()).is_some_and(
                                |(_, o)| {
                                    matches!(&o.effect, kiln_cards::ir::Effect::Seq(v)
                                        if matches!(v.first(), Some(kiln_cards::ir::Effect::Reveal(_))))
                                },
                            ) =>
                        {
                            "Reveal from your opening hand"
                        }
                        CardPurpose::BeginOnBattlefield => "Begin the game with",
                        CardPurpose::Splice => "Splice",
                        CardPurpose::Choose => "Choose",
                        CardPurpose::Encode => "Encode on",
                        CardPurpose::Enlist => "Enlist",
                    };
                    format!("{verb} {}", who(id))
                }
            },
            DecisionKind::ChoosePlayer { players, .. } => format!("Choose {}", players[i]),
            DecisionKind::ChooseCreatureType { types, .. } => format!("Choose {}", types[i]),
            DecisionKind::ChooseAdditionalCost { spell, options } => {
                let parts = self
                    .obj(*spell)
                    .and_then(|o| self.def(o.def).spell())
                    .and_then(|s| s.additional_cost_options.get(usize::from(options[i])))
                    .map(|v| {
                        v.iter()
                            .map(|p| match p {
                                kiln_cards::ir::CostPart::Mana(m) => m.clone(),
                                kiln_cards::ir::CostPart::PayLife(
                                    kiln_cards::ir::Quantity::Fixed(n),
                                ) => format!("{n} life"),
                                // "Discard a card", "Sacrifice an artifact".
                                other => {
                                    kiln_cards::render::render_costs(std::slice::from_ref(other))
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(" and ")
                    })
                    .unwrap_or_default();
                if parts.starts_with('{') || parts.ends_with(" life") {
                    format!("Pay {parts}")
                } else {
                    let mut c = parts.chars();
                    c.next()
                        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                        .unwrap_or_default()
                }
            }
            DecisionKind::ChooseFace { faces, .. } => {
                let face = self.def(faces[i]);
                let verb = if face.is(kiln_types::CardType::Land) {
                    "Play"
                } else {
                    "Cast"
                };
                format!("{verb} {}", face.name)
            }
            DecisionKind::ChooseAttacked {
                creature,
                players,
                planeswalkers,
            } => match players.get(i) {
                Some(p) => format!("{} attacks {p}", name(*creature)),
                None => format!(
                    "{} attacks {}",
                    name(*creature),
                    who(planeswalkers[i - players.len()])
                ),
            },
            DecisionKind::Vote { choices, extra, .. } => match (extra, i) {
                (true, 0) => "Don't vote again".into(),
                (true, _) => format!("Vote {}", choices[i - 1]),
                (false, _) => format!("Vote {}", choices[i]),
            },
            DecisionKind::ChooseMana { options, .. } => {
                let mut s = String::from("Add ");
                for t in ManaType::ALL {
                    for _ in 0..options[i][t.index()] {
                        s.push_str(t.symbol());
                    }
                }
                s
            }
            DecisionKind::ChooseName { names, .. } => match names[i] {
                Some(d) => format!("Name {}", self.def(d).name),
                None => "Name a card not in this game".into(),
            },
            k @ DecisionKind::ChooseNumber { .. } => format!("Choose {}", k.number_at(i)),
            DecisionKind::ChooseColor { colors, .. } => match colors.get(i) {
                Some(c) => format!("Choose {c:?}"),
                None => "Choose colorless".to_owned(),
            },
            DecisionKind::OrderTriggers { triggers } => {
                let (source, def, ability) = triggers[i];
                // A granted ability's definition is synthetic: name the
                // permanent that has it (Tabernacle's creatures).
                if self.def(def).name == "Granted ability" {
                    format!(
                        "Put {}'s granted ability on the stack",
                        self.name_of(source)
                    )
                } else {
                    format!(
                        "Put {} ability {} on the stack",
                        self.def(def).name,
                        ability + 1
                    )
                }
            }
            DecisionKind::ProposeShortcut { counts } => match i {
                0 => "Don't take a shortcut".into(),
                _ => format!("Repeat the loop {} times", counts[i - 1]),
            },
            DecisionKind::RespondShortcut { proposed, stops } => match (i, proposed) {
                (0, Some(n)) => format!("Accept {n} iterations"),
                (0, None) => "Let the loop continue".into(),
                _ if stops[i - 1] == 0 => "Act before the next iteration".into(),
                _ => format!("Stop after {} iterations", stops[i - 1]),
            },
            DecisionKind::ChangeTarget {
                options,
                must: true,
                ..
            } => match options[i] {
                Target::Player(p) => format!("Change the target to {p}"),
                Target::Object(id) => format!("Change the target to {}", who(id)),
                Target::StackAbility {
                    source,
                    ability,
                    nth,
                } => stack_ability_label("Change the target to", &name(source), ability, nth),
            },
            DecisionKind::ChangeTarget {
                current, options, ..
            } => match i {
                0 => match current {
                    Target::Player(p) => format!("Keep target {p}"),
                    Target::Object(id) => format!("Keep target {}", who(*id)),
                    Target::StackAbility {
                        source,
                        ability,
                        nth,
                    } => stack_ability_label("Keep target", &name(*source), *ability, *nth),
                },
                _ => match options[i - 1] {
                    Target::Player(p) => format!("New target {p}"),
                    Target::Object(id) => format!("New target {}", who(id)),
                    Target::StackAbility {
                        source,
                        ability,
                        nth,
                    } => stack_ability_label("New target", &name(source), ability, nth),
                },
            },
            DecisionKind::RemoveCounterAmong { options } => {
                let (id, kind) = options[i];
                format!(
                    "Remove a {} counter from {}",
                    kiln_cards::render::counter_word(&kind),
                    self.name_of(id)
                )
            }
            DecisionKind::ChooseReplacement { options } => {
                let (_, def, ability) = options[i];
                format!("Apply {} ability {}", self.def(def).name, ability + 1)
            }
            DecisionKind::ChooseMode { modes, .. } => match modes[i] {
                None => "No more modes".into(),
                Some(m) => format!("Mode {}", m + 1),
            },
            DecisionKind::ChooseCost { spell, options } => match options[i] {
                CastCost::Normal => "Pay the mana cost".into(),
                // CR 702.113a: awaken is named.
                CastCost::Alternative(a)
                    if self.obj(*spell).is_some_and(|o| {
                        self.def(o.def)
                            .spell()
                            .and_then(|s| s.alternative_costs.get(usize::from(a)))
                            .is_some_and(|c| c.awaken)
                    }) =>
                {
                    "Pay the awaken cost".into()
                }
                CastCost::Alternative(a) => format!("Pay alternative cost {}", a + 1),
                CastCost::WithoutPaying => "Cast without paying its mana cost".into(),
                CastCost::Dash => "Pay the dash cost".into(),
                CastCost::Prowl => "Pay the prowl cost".into(),
                CastCost::Blitz => "Pay the blitz cost".into(),
                CastCost::Warp => "Pay the warp cost".into(),
                CastCost::Converted => "Cast it converted (More Than Meets the Eye)".into(),
                CastCost::Disturb => "Cast it transformed (disturb)".into(),
                CastCost::Sneak => "Pay the sneak cost".into(),
                CastCost::Surge => "Pay the surge cost".into(),
                CastCost::FaceDown => "Cast it face down".into(),
                CastCost::Madness => "Pay the madness cost".into(),
                CastCost::Retrace => "Retrace (discard a land card)".into(),
                CastCost::Foretell => "Pay the foretell cost".into(),
                CastCost::Escape => "Pay the escape cost".into(),
                CastCost::OwnEscape => "Pay its escape cost".into(),
                CastCost::Flashback => "Pay the flashback cost".into(),
                CastCost::Harmonize { tap: None } => "Pay the harmonize cost".into(),
                CastCost::Spectacle => "Pay the spectacle cost".into(),
                CastCost::Emerge { sacrifice } => {
                    format!("Pay the emerge cost, sacrificing {}", name(sacrifice))
                }
                CastCost::Harmonize { tap: Some(c) } => {
                    format!("Pay the harmonize cost, tapping {}", name(c))
                }
                CastCost::LifeInsteadOfMana => "Pay life equal to its mana value".into(),
            },
            DecisionKind::ChooseSymbolPay {
                symbol, options, ..
            } => match options[i] {
                SymbolPay::Mana(t) => format!("Pay {symbol} with {t}"),
                SymbolPay::TwoGeneric => format!("Pay {symbol} with {{2}}"),
                SymbolPay::TwoLife => format!("Pay {symbol} with 2 life"),
            },
        }
    }
}

impl<'g> PlayerView<'g> {
    pub fn me(&self) -> PlayerId {
        self.me
    }

    pub fn turn(&self) -> &'g TurnState {
        &self.game.turn
    }

    pub fn player_count(&self) -> usize {
        self.game.players.len()
    }

    /// The pending decision, if this viewer makes it (their own, or the
    /// player they control's, CR 723.5).
    pub fn pending(&self) -> Option<&'g PendingDecision> {
        self.game
            .pending
            .as_ref()
            .filter(|d| self.game.decider_for(d.player) == self.me)
    }

    pub fn option_label(&self, i: usize) -> Option<String> {
        let pending = self.pending().filter(|d| i < d.option_count())?;
        Some(self.game.label_with_names(pending, i, |id| {
            if self.can_see(id) {
                self.game.object_name(id).unwrap_or("a card").to_owned()
            } else {
                "a hidden card".to_owned()
            }
        }))
    }

    /// The authorized decider's exact remaining manual mana cost. This reads
    /// the suspended casting task; clients must not reconstruct payment rules.
    pub fn remaining_mana_cost(&self) -> Option<crate::mana::CostReq> {
        let pending = self.pending()?;
        let DecisionKind::ManaStep { spell, .. } = pending.kind else {
            return None;
        };
        match self.game.tasks.last()? {
            crate::engine::Task::ManualPay(task)
                if task.spell == spell && task.payer == pending.player =>
            {
                Some(task.remaining)
            }
            _ => None,
        }
    }

    pub fn player(&self, p: PlayerId) -> PublicPlayer {
        let pl = self.game.player(p);
        PublicPlayer {
            id: p,
            in_game: pl.in_game(),
            life: pl.life,
            poison: pl.poison,
            hand_count: pl.hand.len(),
            library_count: pl.library.len(),
            mana_pool: pl.pool.0,
        }
    }

    /// Whether the pending "keep it tapped" choice's permanent is the source
    /// of an effect lasting "for as long as it remains tapped" (CR 611.2b).
    pub fn holds_while_tapped(&self, d: &crate::decision::PendingDecision) -> bool {
        let DecisionKind::Optional { source, .. } = &d.kind else {
            return false;
        };
        self.game.effects.iter().any(|e| {
            matches!(e.duration, crate::layers::Duration::WhileTapped { source: s, .. } if s == *source)
        }) || self.game.held_tapped.iter().any(|(_, s, _)| s == source)
    }

    /// Spells player `p` has cast this turn, copies they cast included
    /// (public: storm counts them, CR 702.40a).
    pub fn spells_cast_this_turn(&self, p: PlayerId) -> usize {
        self.game
            .cast_this_turn
            .iter()
            .filter(|c| c.player == p)
            .count()
    }

    /// Whether the viewer may see object `id` (CR 400.2).
    pub fn can_see(&self, id: ObjectId) -> bool {
        let Some(object) = self.game.obj(id) else {
            return false;
        };
        // Public objects and whole-hand access do not require a linear scan of
        // a potentially large private search choice.
        let ordinary = match object.zone {
            // Bolas's Citadel: its controller may look at their top card; a
            // revealed top card (Oracle of Mul Daya) is public.
            ZoneId::Library(p) => {
                (self.game.sees_as(self.me, p) && self.game.top_card_visible(p) == Some(id))
                    || self.game.top_card_revealed(p) == Some(id)
            }
            // CR 723.4: also the hand of the player `me` controls.
            ZoneId::Hand(p) => self.game.sees_as(self.me, p),
            // CR 406.3
            ZoneId::Exile => !self.game.face_down.contains(&id),
            _ => true,
        };
        if ordinary {
            return true;
        }
        // The cards the viewer's own pending choice offers are in front of
        // them: a library they search (CR 701.23a), cards they look at
        // (Brainstorm, scry), a hand they look through. The option labels
        // name them already.
        self.pending().is_some_and(|d| {
            matches!(&d.kind, DecisionKind::ChooseCard { cards, .. } if cards.contains(&Some(id)))
        })
    }

    /// The definition of a visible object.
    pub fn card(&self, id: ObjectId) -> Option<&'g CardDef> {
        if self.can_see(id) {
            self.game.obj_def(id)
        } else {
            None
        }
    }

    /// Ability `i` of a visible object as it is now (CR 613): the index an
    /// `Action::Activate` carries.
    pub fn object_ability(&self, id: ObjectId, i: u8) -> Option<&'g kiln_cards::ir::Ability> {
        if !self.can_see(id) {
            return None;
        }
        // CR 708.5: only its controller may look at a face-down permanent.
        if self.game.face_down_card(id).is_some()
            && self.game.obj(id).is_some_and(|o| o.controller != self.me)
            && usize::from(i) >= self.game.characteristic_ability_count(id)
        {
            return None;
        }
        self.game
            .abilities_of(id)
            .get(usize::from(i))
            .map(|(_, a)| *a)
    }

    pub fn object(&self, id: ObjectId) -> Option<VisibleObject> {
        if !self.can_see(id) {
            return None;
        }
        let o = self.game.obj(id)?;
        // What it is now (a copy shows what it copies, CR 707.2).
        let def_id = self.game.chars(id).map_or(o.def, |c| c.def_id());
        let def = self.game.def(def_id);
        let combat = self.game.combat.as_ref();
        Some(VisibleObject {
            id,
            def: def_id,
            name: def.name.clone(),
            owner: o.owner,
            controller: o.controller,
            zone: o.zone,
            tapped: o.tapped,
            damage: o.damage,
            // A noncreature permanent has no power or toughness, printed or
            // not (CR 208.3: Heliod below five devotion, an uncrewed Vehicle).
            power: def
                .power
                .filter(|_| o.zone != ZoneId::Battlefield || self.game.is_creature(id))
                .map(|p| {
                    if o.zone == ZoneId::Battlefield {
                        self.game.power(id)
                    } else {
                        p
                    }
                }),
            toughness: def
                .toughness
                .filter(|_| o.zone != ZoneId::Battlefield || self.game.is_creature(id))
                .map(|t| {
                    if o.zone == ZoneId::Battlefield {
                        self.game.toughness(id)
                    } else {
                        t
                    }
                }),
            attacking: combat.and_then(|c| c.attacker(id)).map(|a| a.defending),
            blocking: combat.and_then(|c| c.blocks.iter().find(|(b, _)| *b == id).map(|(_, a)| *a)),
            counters: self.game.counters_of(id),
            token: def.token,
            commander: self.game.is_commander(id),
        })
    }

    /// The logged events as this viewer may know them, from index `from` on
    /// (a card moving between hidden zones is "a card"). Empty unless the
    /// game logs events.
    pub fn events_since(&self, from: usize) -> Vec<crate::describe::DescribedEvent> {
        if self.game.retained_event_range().start == 0 {
            let mut v = self.game.describe_events_for(Some(self.me));
            v.drain(..from.min(v.len()));
            return v;
        }
        let mut out = Vec::new();
        self.visit_events(
            (from as u64).min(self.logged_event_count())..self.logged_event_count(),
            |row| {
                out.push(crate::describe::DescribedEvent {
                    index: usize::try_from(row.index)
                        .map_err(|_| crate::history::HistoryError::Range)?,
                    cr: row.cr,
                    text: row.text,
                });
                Ok(())
            },
        )
        .expect("archived history unavailable; use fallible PlayerView::visit_events");
        out
    }

    /// Project a bounded absolute history range through the same description
    /// visibility rules as events_since. Does not expose raw Event payloads.
    /// Archive errors propagate; consumers must discard incomplete results.
    /// This preserves existing view semantics, not a friend-session security
    /// certification of every event kind or historical information transition.
    pub fn visit_events(
        &self,
        range: std::ops::Range<u64>,
        visitor: impl FnMut(crate::describe::HistoryDescription) -> crate::history::HistoryResult<()>,
    ) -> crate::history::HistoryResult<()> {
        self.game
            .visit_described_history_for(range, Some(self.me), visitor)
    }

    pub fn logged_event_count(&self) -> u64 {
        self.game.logged_event_count()
    }

    /// How many events the game has logged.
    pub fn event_count(&self) -> usize {
        usize::try_from(self.game.logged_event_count())
            .expect("legacy event cursor exceeds usize; use absolute archive cursors")
    }

    /// The exile zone (public, CR 406.3; face-down cards hide themselves
    /// through [`PlayerView::object`]).
    pub fn exile(&self) -> &'g [ObjectId] {
        &self.game.exile
    }

    /// How the game ended, if it has (public).
    pub fn result(&self) -> Option<&'g crate::engine::GameResult> {
        self.game.result()
    }

    /// An owned copy of the game behind this view, for sandboxes that need
    /// a `'static` handle (playbooks). Read it only through
    /// [`Game::view`] for the same viewer, so nothing hidden leaks.
    pub fn game_copy(&self) -> Game {
        self.game.clone()
    }

    /// A player's graveyard (public, CR 404.2).
    pub fn graveyard(&self, p: PlayerId) -> &'g [ObjectId] {
        &self.game.player(p).graveyard
    }

    /// The command zone (public, CR 408).
    pub fn command(&self) -> &'g [ObjectId] {
        &self.game.cmd.zone
    }

    pub fn hand(&self) -> &'g [ObjectId] {
        &self.game.player(self.me).hand
    }

    /// Whole-hand visibility is independent of who currently decides. A player
    /// still sees their own hand while controlled, and a controller may also
    /// see the controlled player's hand (CR 723.4). A search/look choice does
    /// not grant visibility of an entire unrelated hand.
    pub fn visible_hand(&self, player: PlayerId) -> Option<&'g [ObjectId]> {
        self.game
            .sees_as(self.me, player)
            .then(|| self.game.player(player).hand.as_slice())
    }

    /// A top library card the viewer may look at, including a controlled
    /// player's authorized top card. Callers must not expose library identity
    /// or order when projecting this known card for remote clients.
    pub fn visible_library_top(&self, player: PlayerId) -> Option<VisibleObject> {
        self.game
            .sees_as(self.me, player)
            .then(|| self.game.top_card_visible(player))
            .flatten()
            .and_then(|id| self.object(id))
    }

    /// What visible object `id` is attached to (public, CR 701.3).
    pub fn attached_to(&self, id: ObjectId) -> Option<Target> {
        if !self.can_see(id) {
            return None;
        }
        self.game.attached_to(id)
    }

    pub fn battlefield(&self) -> &'g [ObjectId] {
        &self.game.battlefield
    }

    /// The stack, bottom first (public, CR 400.2).
    pub fn stack(&self) -> Vec<StackEntry> {
        self.game
            .stack
            .iter()
            .map(|s| StackEntry {
                object: s.object,
                def: s.source_def,
                name: self.game.def(s.source_def).name.clone(),
                controller: s.controller,
                ability: s.ability,
                targets: s.targets.to_vec(),
                cause: s.trigger.and_then(|t| t.object),
            })
            .collect()
    }

    /// What the viewer's own library holds, sorted (never its order). A player
    /// knows their deck list and every card that has left the library, so the
    /// contents are theirs to deduce; the order stays hidden (CR 401.2).
    pub fn own_library_contents(&self) -> Vec<DefId> {
        let mut v: Vec<DefId> = self
            .game
            .player(self.me)
            .library
            .iter()
            .filter_map(|&id| self.game.object(id).map(|o| o.def))
            .collect();
        v.sort_unstable();
        v
    }

    /// Card definitions are public knowledge; this gives a definition by id
    /// (for reasoning about stack entries whose source has left play).
    pub fn definition(&self, def: DefId) -> &'g CardDef {
        self.game.def(def)
    }

    /// The untapped creatures `p` controls (public: they could block).
    /// Combat damage commander `source` has dealt `p` so far (public, CR
    /// 903.10a); `None` if `source` isn't a commander.
    pub fn commander_damage(&self, source: ObjectId, p: PlayerId) -> Option<u32> {
        let i = self.game.commander_index(source)?;
        Some(self.game.commander_damage(i, p))
    }

    pub fn untapped_creatures(&self, p: PlayerId) -> Vec<ObjectId> {
        self.game
            .battlefield
            .iter()
            .copied()
            .filter(|id| {
                self.game
                    .obj(*id)
                    .is_some_and(|o| o.controller == p && !o.tapped)
                    && self.game.is_creature(*id)
            })
            .collect()
    }

    pub fn snapshot(&self) -> ViewSnapshot {
        let objs = |ids: &[ObjectId]| {
            ids.iter()
                .filter_map(|id| self.object(*id))
                .collect::<Vec<_>>()
        };
        ViewSnapshot {
            me: self.me,
            turn: self.game.turn.number,
            active: self.game.turn.active,
            step: self.game.turn.step,
            players: self
                .game
                .players
                .iter()
                .map(|p| self.player(p.id))
                .collect(),
            hand: objs(self.hand()),
            battlefield: objs(&self.game.battlefield),
            stack: self.stack(),
            graveyards: self
                .game
                .players
                .iter()
                .map(|p| objs(&p.graveyard))
                .collect(),
            exile: objs(&self.game.exile),
            command: objs(&self.game.cmd.zone),
            library_top: self
                .game
                .top_card_visible(self.me)
                .and_then(|id| self.object(id)),
            controlled_hand: match self.game.controlled {
                Some((p, c)) if c == self.me && p != self.me => objs(&self.game.player(p).hand),
                _ => Vec::new(),
            },
        }
    }
}

#[cfg(test)]
mod hand_visibility_tests {
    use super::*;
    #[test]
    fn own_and_controlled_hands_follow_engine_visibility_without_granting_other_hands() {
        use std::sync::Arc;
        let pool = Arc::new(crate::CardPool::test_set());
        let forest = pool.by_name("Test Forest").expect("forest");
        let mut game = crate::GameBuilder::new(pool, 3)
            .hand(PlayerId(0), vec![forest])
            .hand(PlayerId(1), vec![forest, forest])
            .hand(PlayerId(2), vec![forest])
            .build();
        assert_eq!(
            game.view(PlayerId(0))
                .visible_hand(PlayerId(0))
                .expect("own")
                .len(),
            1
        );
        assert!(game.view(PlayerId(0)).visible_hand(PlayerId(1)).is_none());
        game.controlled = Some((PlayerId(1), PlayerId(0)));
        assert_eq!(
            game.view(PlayerId(0))
                .visible_hand(PlayerId(1))
                .expect("controlled")
                .len(),
            2
        );
        assert_eq!(
            game.view(PlayerId(1))
                .visible_hand(PlayerId(1))
                .expect("own while controlled")
                .len(),
            2
        );
        assert!(game.view(PlayerId(1)).visible_hand(PlayerId(0)).is_none());
        assert!(game.view(PlayerId(0)).visible_hand(PlayerId(2)).is_none());
    }
}

#[cfg(test)]
mod public_visibility_tests {
    use super::*;
    use std::sync::Arc;
    fn fixture() -> Game {
        let pool = Arc::new(crate::CardPool::test_set());
        let forest = pool.by_name("Test Forest").expect("forest");
        let bear = pool.by_name("Test Bear").expect("bear");
        crate::GameBuilder::new(pool, 2)
            .hand(PlayerId(0), vec![forest])
            .hand(PlayerId(1), vec![bear])
            .library(PlayerId(0), vec![bear; 10])
            .library(PlayerId(1), vec![forest; 10])
            .build()
    }
    #[test]
    fn public_visibility_never_inherits_seat_zero_private_choice() {
        let mut game = fixture();
        let own = game.player(PlayerId(0)).hand[0];
        let library = game.player(PlayerId(0)).library[0];
        let hidden = game
            .move_object(game.player(PlayerId(1)).hand[0], ZoneId::Exile, true)
            .expect("exile");
        game.face_down.push(hidden);
        game.decide(
            PlayerId(0),
            DecisionKind::ChooseCard {
                source: own,
                purpose: CardPurpose::Take,
                cards: vec![Some(hidden), Some(library)],
            },
            "701.23a",
        );
        assert!(game.view(PlayerId(0)).object(hidden).is_some());
        assert!(game.view(PlayerId(0)).object(library).is_some());
        let hash = game.state_hash();
        for id in [own, library, hidden] {
            assert!(!game.is_object_public(id));
            assert!(game.public_object(id).is_none());
        }
        assert!(!game.view(PlayerId(1)).can_see(hidden));
        assert_eq!(game.state_hash(), hash);
        game.face_down.clear();
        assert!(game.public_object(hidden).is_some());
    }
    #[test]
    fn authorized_option_labels_redact_hidden_targets_and_dead_id_fallback() {
        let mut game = fixture();
        let source = game.player(PlayerId(0)).hand[0];
        let hidden = game
            .move_object(game.player(PlayerId(1)).hand[0], ZoneId::Exile, true)
            .expect("exile");
        game.face_down.push(hidden);
        game.decide(
            PlayerId(0),
            DecisionKind::ChooseTarget {
                spell: source,
                slot: 0,
                targets: vec![Some(Target::Object(hidden))],
            },
            "601.2c",
        );
        assert!(
            game.option_label(0)
                .expect("owner label")
                .contains("Test Bear")
        );
        let label = game.view(PlayerId(0)).option_label(0).expect("seat label");
        assert!(label.contains("a hidden card"));
        assert!(!label.contains("Test Bear"));
        assert!(!label.contains(&hidden.to_string()));
        assert!(game.view(PlayerId(1)).option_label(0).is_none());
        assert!(game.view(PlayerId(0)).option_label(1).is_none());
        let old = source;
        game.move_object(source, ZoneId::Graveyard(PlayerId(0)), true)
            .expect("move");
        game.decide(
            PlayerId(0),
            DecisionKind::ChooseTarget {
                spell: old,
                slot: 0,
                targets: vec![Some(Target::Object(old))],
            },
            "601.2c",
        );
        let label = game
            .view(PlayerId(0))
            .option_label(0)
            .expect("dead target label");
        assert!(!label.contains(&old.to_string()));
    }
    #[test]
    fn own_private_search_labels_keep_names_without_granting_public_visibility() {
        let mut game = fixture();
        let source = game.player(PlayerId(0)).hand[0];
        let library = game.player(PlayerId(0)).library[0];
        game.decide(
            PlayerId(0),
            DecisionKind::ChooseCard {
                source,
                purpose: CardPurpose::Search,
                cards: vec![Some(library)],
            },
            "701.23a",
        );
        let hash = game.state_hash();
        assert_eq!(game.view(PlayerId(0)).option_label(0), game.option_label(0));
        assert!(
            game.view(PlayerId(0))
                .option_label(0)
                .expect("label")
                .contains("Test Bear")
        );
        assert!(game.public_object(library).is_none());
        assert!(game.view(PlayerId(1)).option_label(0).is_none());
        assert_eq!(game.state_hash(), hash);
    }
}
