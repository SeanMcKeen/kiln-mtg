//! Events in words, each with its rule (the judge tool and live play, M10;
//! [[Judge Tool UX]]: "every event shows its CR rule").

use std::collections::BTreeMap;

use kiln_types::{CrRef, ObjectId};

use crate::engine::Game;
use crate::events::Event;
use crate::history::HistoryResult;
use crate::state::{Target, ZoneId};

/// One logged event: its index in [`Game::events`], its rule and a sentence.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DescribedEvent {
    pub index: usize,
    pub cr: CrRef,
    pub text: String,
}

/// Owner-analysis description at an absolute logged cursor, including archives.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HistoryDescription {
    pub index: u64,
    pub cr: CrRef,
    pub text: String,
}

pub(crate) fn zone(z: ZoneId) -> String {
    match z {
        ZoneId::Library(p) => format!("{p}'s library"),
        ZoneId::Hand(p) => format!("{p}'s hand"),
        ZoneId::Graveyard(p) => format!("{p}'s graveyard"),
        ZoneId::Battlefield => "the battlefield".into(),
        ZoneId::Stack => "the stack".into(),
        ZoneId::Exile => "exile".into(),
        ZoneId::Command => "the command zone".into(),
    }
}

impl Game {
    /// Every logged event, described with card names (objects keep the name
    /// they had, even after leaving play). Needs `GameRules::log_events`.
    pub fn describe_events(&self) -> Vec<DescribedEvent> {
        self.describe_events_for(None)
    }

    /// [`Game::describe_events`] as `viewer` may know them (CR 400.2): a
    /// card moving between zones the viewer can't see (another player's
    /// library and hand) is "a card". `None` sees everything (the judge).
    pub fn describe_events_for(&self, viewer: Option<kiln_types::PlayerId>) -> Vec<DescribedEvent> {
        assert_eq!(
            self.event_base, 0,
            "archived Game: description requires an archive-side authorized name/causal index"
        );
        let mut names: BTreeMap<ObjectId, String> = BTreeMap::new();
        let mut out = Vec::with_capacity(self.events.len());
        for (index, e) in self.events.iter().enumerate() {
            if let Event::ZoneChange { def, old, new, .. } = e {
                let n = self.def(*def).name.clone();
                names.insert(*old, n.clone());
                names.insert(*new, n);
            }
            if let Event::TokenCreated { object, def, .. } | Event::SpellCast { object, def, .. } =
                e
            {
                names.insert(*object, self.def(*def).name.clone());
            }
            let name = |id: &ObjectId| {
                names
                    .get(id)
                    .cloned()
                    .or_else(|| self.object_name(*id).map(str::to_owned))
                    .unwrap_or_else(|| format!("{id}"))
            };
            let text = self
                .describe_event(e, viewer, |id| Ok(name(id)))
                .expect("buffered description performs no archive I/O");
            out.push(DescribedEvent {
                index,
                cr: e.cr(),
                text,
            });
        }
        out
    }

    /// Stream owner-analysis descriptions with absolute cursors. Archive
    /// failures propagate before emitting the affected row. This is not a
    /// seat-safe projection and must not be sent to friend/session clients.
    pub fn visit_described_history(
        &self,
        range: std::ops::Range<u64>,
        visitor: impl FnMut(HistoryDescription) -> HistoryResult<()>,
    ) -> HistoryResult<()> {
        self.visit_described_history_for(range, None, visitor)
    }

    pub(crate) fn visit_described_history_for(
        &self,
        range: std::ops::Range<u64>,
        viewer: Option<kiln_types::PlayerId>,
        mut visitor: impl FnMut(HistoryDescription) -> HistoryResult<()>,
    ) -> HistoryResult<()> {
        self.visit_event_history(range, |index, event| {
            let text = self.describe_event(event, viewer, |id| {
                Ok(self
                    .historical_definition_at(index, *id)?
                    .map(|def| self.def(def).name.clone())
                    .or_else(|| self.object_name(*id).map(str::to_owned))
                    .unwrap_or_else(|| format!("{id}")))
            })?;
            visitor(HistoryDescription {
                index,
                cr: event.cr(),
                text,
            })
        })
    }

    pub(crate) fn describe_event(
        &self,
        e: &Event,
        viewer: Option<kiln_types::PlayerId>,
        name: impl Fn(&ObjectId) -> HistoryResult<String>,
    ) -> HistoryResult<String> {
        // Libraries are hidden from everyone (CR 401.2), hands from all but
        // their owner (CR 402.3).
        let hidden = |z: &ZoneId| match (viewer, z) {
            (Some(_), ZoneId::Library(_)) => true,
            (Some(v), ZoneId::Hand(p)) => !self.sees_as(v, *p),
            _ => false,
        };
        let target = |t: &Target| match t {
            Target::Player(p) => Ok(p.to_string()),
            Target::Object(o) => name(o),
            Target::StackAbility { source, .. } => Ok(format!("an ability of {}", name(source)?)),
        };
        let ability =
            |def: &crate::card::DefId, i: &u8| format!("{} ability {}", self.def(*def).name, i + 1);
        Ok(match e {
            Event::GameStarted { starting_player } => {
                format!("the game starts; {starting_player} goes first")
            }
            Event::Mulligan { player, count } => format!("{player} takes mulligan {count}"),
            Event::Kept { player, hand_size } => format!("{player} keeps {hand_size} cards"),
            Event::TurnBegan { number, active } => format!("turn {number} ({active}) begins"),
            Event::StepBegan { step } => format!("{step:?} step begins"),
            Event::Drew { player, .. } => format!("{player} draws a card"),
            Event::ZoneChange {
                def,
                from,
                to,
                controller,
                ..
            } => format!(
                "{} moves from {} to {} ({controller})",
                if hidden(from) && hidden(to) {
                    "a card"
                } else {
                    self.def(*def).name.as_str()
                },
                zone(*from),
                zone(*to)
            ),
            Event::LandPlayed { player, object, .. } => format!("{player} plays {}", name(object)?),
            Event::SpellCast { player, def, .. } => {
                format!("{player} casts {}", self.def(*def).name)
            }
            Event::Triggered {
                def,
                ability: a,
                controller,
                ..
            } => {
                format!("{} triggers ({controller})", ability(def, a))
            }
            Event::AbilityActivated {
                player,
                def,
                ability: a,
                ..
            } => {
                format!("{player} activates {}", ability(def, a))
            }
            Event::Resolved { def, .. } => format!("{} resolves", self.def(*def).name),
            Event::DidNotResolve { def, .. } => {
                format!(
                    "{} doesn't resolve (its targets are illegal)",
                    self.def(*def).name
                )
            }
            Event::BecameTarget {
                target: t, source, ..
            } => {
                format!("{} becomes the target of {}", name(t)?, name(source)?)
            }
            Event::Damage {
                source,
                target: t,
                amount,
                combat,
            } => format!(
                "{} deals {amount}{} damage to {}",
                name(source)?,
                if *combat { " combat" } else { "" },
                target(t)?
            ),
            Event::DamagePrevented {
                source,
                target: t,
                amount,
            } => {
                format!(
                    "{amount} damage from {} to {} is prevented",
                    name(source)?,
                    target(t)?
                )
            }
            Event::LifeGained { player, amount } => format!("{player} gains {amount} life"),
            Event::LifeLost { player, amount } => format!("{player} loses {amount} life"),
            Event::Tapped { object } => format!("{} taps", name(object)?),
            Event::Untapped { object } => format!("{} untaps", name(object)?),
            Event::AttackerDeclared { object, defending } => {
                format!("{} attacks {defending}", name(object)?)
            }
            Event::EnteredAttacking { object, defending } => {
                format!("{} enters attacking {defending}", name(object)?)
            }
            Event::BlockerDeclared { blocker, attacker } => {
                format!("{} blocks {}", name(blocker)?, name(attacker)?)
            }
            Event::Unblocked { attacker } => format!("{} isn't blocked", name(attacker)?),
            Event::Destroyed { object } => format!("{} is destroyed", name(object)?),
            Event::Sacrificed { object } => format!("{} is sacrificed", name(object)?),
            Event::Countered { object } => format!("{} is countered", name(object)?),
            Event::Discarded { player, object } => {
                format!("{player} discards {}", name(object)?)
            }
            Event::Revealed { player, objects } => format!(
                "{player} reveals {}",
                objects
                    .iter()
                    .map(&name)
                    .collect::<HistoryResult<Vec<_>>>()?
                    .join(", ")
            ),
            Event::Shuffled { player } => format!("{player} shuffles their library"),
            Event::Searched { player, found } => {
                format!("{player} searches their library and finds {found}")
            }
            Event::Scried { player, count } => format!("{player} scries {count}"),
            Event::Chose { player, choice } => format!("{player} chooses {choice}"),
            Event::CountersPut {
                object,
                counter,
                amount,
            } => {
                format!("{amount} {counter:?} counter(s) put on {}", name(object)?)
            }
            Event::CountersRemoved {
                object,
                counter,
                amount,
            } => {
                format!(
                    "{amount} {counter:?} counter(s) removed from {}",
                    name(object)?
                )
            }
            Event::TappedForMana { player, source, .. } => {
                format!("{player} taps {} for mana", name(source)?)
            }
            Event::ManaAdded { player, mana, .. } => format!("{player} adds {mana:?}"),
            Event::TokenCreated { player, def, .. } => {
                format!("{player} creates a {} token", self.def(*def).name)
            }
            Event::Attached { object, to } => {
                format!("{} becomes attached to {}", name(object)?, target(to)?)
            }
            Event::CopyCreated { object, of } => {
                format!("{} is created as a copy of {}", name(object)?, name(of)?)
            }
            Event::Replaced {
                def, ability: a, ..
            } => format!("{} replaces an event", ability(def, a)),
            Event::TriggerRemoved {
                def, ability: a, ..
            } => {
                format!("{} is removed from the stack", ability(def, a))
            }
            Event::AbilityCopied {
                source,
                ability: a,
                controller,
            } => {
                format!("{controller} copies ability {} of {}", a + 1, name(source)?)
            }
            Event::Voted { player, choice } => format!("{player} votes for {choice}"),
            Event::LookedAtHand { viewer, player } => {
                format!("{viewer} looks at {player}'s hand")
            }
            Event::ShortcutTaken { iterations, .. } => {
                format!("a loop is shortcut: {iterations} iterations")
            }
            Event::LoopDraw => "the game is a draw (an unbreakable loop)".into(),
            Event::WonByEffect { player } => format!("{player} wins the game by an effect"),
            Event::PlayerLost { player, reason } => {
                format!("{player} loses the game ({reason:?})")
            }
            Event::PlayerLeft { player } => format!("{player} leaves the game"),
            Event::GameOver => "the game is over".into(),
            Event::CommittedCrime { player } => format!("{player} commits a crime"),
            Event::DieRolled {
                player,
                sides,
                result,
            } => format!("{player} rolls {result} on a d{sides}"),
            Event::CoinFlipped { player, won } => format!(
                "{player} {} a coin flip",
                if *won { "wins" } else { "loses" }
            ),
            Event::Explored { object } => format!("{} explores", name(object)?),
            Event::Exerted { object } => format!("{} is exerted", name(object)?),
            Event::Enlisted { object, enlisted } => {
                format!("{} enlists {}", name(object)?, name(enlisted)?)
            }
            Event::LookedAtCard { viewer, .. } => format!("{viewer} looks at a card"),
            Event::AttackedAlone { object } => format!("{} attacks alone", name(object)?),
            Event::PlayerAttacked { player, attacker } => format!("{attacker} attacks {player}"),
            Event::AttacksDeclared { player, .. } => format!("{player} attacks"),
            Event::CombatDamageBatch { player, .. } => format!("{player} is dealt combat damage"),
            Event::Transformed { object } => format!("{} transforms", name(object)?),
            Event::TurnedFaceUp { object } => format!("{} is turned face up", name(object)?),
            Event::Cycled { player, object } => format!("{player} cycles {}", name(object)?),
            Event::ClassLevel { object, level } => {
                format!("{} became level {level}", name(object)?)
            }
            Event::BecameMonstrous { object } => format!("{} became monstrous", name(object)?),
            Event::Exploited { object, .. } => format!("{} exploited a creature", name(object)?),
            Event::BecameMonarch { player } => format!("{player} becomes the monarch"),
            Event::RingTempted {
                player,
                bearer: Some(b),
            } => format!(
                "the Ring tempts {player}; {} is their Ring-bearer",
                name(b)?
            ),
            Event::RingTempted {
                player,
                bearer: None,
            } => format!("the Ring tempts {player}"),
        })
    }

    /// Why event `index` happened: the latest cast, activation, trigger or
    /// resolution before it (the cause, in the judge tool's `why`).
    pub fn cause_of(&self, index: usize) -> Option<usize> {
        assert_eq!(
            self.event_base, 0,
            "archived Game: cause lookup requires its archive index"
        );
        self.events
            .get(..index)?
            .iter()
            .rposition(crate::history::is_causal_event)
    }
}
