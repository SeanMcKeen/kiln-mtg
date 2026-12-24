//! Incremental per-seat facts (Metrics Catalog `per_card`, `interaction`,
//! `mana`). Legacy extraction and future archive consumers share one collector.
use kiln_engine::history::HistoryResult;
use kiln_engine::ir::Effect;
use kiln_engine::{CardPool, DefId, Event, Game, ZoneId};
use kiln_protocol::record::{CardFact, SeatCards, SeatInteraction, SeatMana};
use kiln_types::ObjectId;
use std::{borrow::Borrow, collections::BTreeMap};

#[derive(Debug, Clone, Copy)]
pub struct Want<'a> {
    pub card_seats: &'a [bool],
    pub interaction: bool,
    pub mana: bool,
}
#[derive(Debug, Default)]
pub struct Facts {
    pub cards: Option<Vec<SeatCards>>,
    pub interaction: Option<Vec<SeatInteraction>>,
    pub mana: Option<Vec<SeatMana>>,
}
fn is_counterspell(pool: &CardPool, def: DefId) -> bool {
    pool.get(def).spell().is_some_and(|s| {
        let mut found = false;
        s.effect.walk(&mut |e| {
            found |= matches!(e, Effect::Counter(_) | Effect::CounterAndExile(_));
        });
        found
    })
}

/// Historical object association storage. Hosts may keep this scratch lookup
/// on disk; failures abort fact extraction rather than publishing partial data.
pub trait ObjectFactStore: std::fmt::Debug {
    fn remember(&mut self, object: ObjectId, def: DefId, seat: usize) -> HistoryResult<()>;
    fn lookup(&self, object: ObjectId) -> HistoryResult<Option<(DefId, usize)>>;
}

impl<S: ObjectFactStore + ?Sized> ObjectFactStore for Box<S> {
    fn remember(&mut self, object: ObjectId, def: DefId, seat: usize) -> HistoryResult<()> {
        (**self).remember(object, def, seat)
    }
    fn lookup(&self, object: ObjectId) -> HistoryResult<Option<(DefId, usize)>> {
        (**self).lookup(object)
    }
}

#[derive(Debug, Default)]
pub struct MemoryObjectFacts(BTreeMap<ObjectId, (DefId, usize)>);
impl ObjectFactStore for MemoryObjectFacts {
    fn remember(&mut self, object: ObjectId, def: DefId, seat: usize) -> HistoryResult<()> {
        self.0.insert(object, (def, seat));
        Ok(())
    }
    fn lookup(&self, object: ObjectId) -> HistoryResult<Option<(DefId, usize)>> {
        Ok(self.0.get(&object).copied())
    }
}

/// Feed original events exactly once and in order. A fallible archive reader
/// can stop without publishing partial facts. The default map retains historical
/// associations; managed hosts can supply disk storage with with_objects.
#[derive(Debug)]
pub struct FactsAccumulator<'a, S = MemoryObjectFacts> {
    pool: &'a CardPool,
    commanders: &'a [Vec<DefId>],
    want: Want<'a>,
    cards: Vec<BTreeMap<DefId, (u32, Option<u32>)>>,
    inter: Vec<SeatInteraction>,
    mana: Vec<SeatMana>,
    objects: S,
    turn: u32,
    active: Option<usize>,
    own_turns: Vec<u32>,
    landed: bool,
}
impl<'a> FactsAccumulator<'a> {
    pub fn new(
        pool: &'a CardPool,
        n: usize,
        hands: &[Vec<DefId>],
        commanders: &'a [Vec<DefId>],
        want: Want<'a>,
    ) -> Self {
        Self::with_objects(
            pool,
            n,
            hands,
            commanders,
            want,
            MemoryObjectFacts::default(),
        )
    }
    pub fn push(&mut self, event: &Event) {
        self.try_push(event)
            .expect("in-memory object facts perform no I/O");
    }
}
impl<'a, S: ObjectFactStore> FactsAccumulator<'a, S> {
    pub fn with_objects(
        pool: &'a CardPool,
        n: usize,
        hands: &[Vec<DefId>],
        commanders: &'a [Vec<DefId>],
        want: Want<'a>,
        objects: S,
    ) -> Self {
        let mut cards: Vec<BTreeMap<DefId, (u32, Option<u32>)>> = vec![BTreeMap::new(); n];
        for (seat, hand) in hands.iter().enumerate() {
            if want.card_seats.get(seat).copied().unwrap_or(false) {
                for def in hand {
                    cards[seat].entry(*def).or_insert((0, None));
                }
            }
        }
        Self {
            pool,
            commanders,
            want,
            cards,
            inter: vec![SeatInteraction::default(); n],
            mana: vec![SeatMana::default(); n],
            objects,
            turn: 0,
            active: None,
            own_turns: vec![0; n],
            landed: false,
        }
    }
    fn tracked(&self, seat: usize) -> bool {
        self.want.card_seats.get(seat).copied().unwrap_or(false)
    }
    fn close_turn(&mut self) {
        if let Some(active) = self.active
            && self.own_turns[active] <= 5
            && !self.landed
        {
            self.mana[active].missed_land_drops += 1;
        }
    }
    fn cast(&mut self, seat: usize, def: DefId) {
        if self.tracked(seat) && !self.pool.get(def).token && !self.commanders[seat].contains(&def)
        {
            let entry = self.cards[seat].entry(def).or_insert((self.turn, None));
            entry.1.get_or_insert(self.turn);
        }
    }
    pub fn try_push(&mut self, event: &Event) -> HistoryResult<()> {
        match event {
            Event::TurnBegan { number, active } => {
                self.close_turn();
                self.turn = *number;
                let seat = usize::from(active.0);
                self.active = Some(seat);
                self.landed = false;
                self.own_turns[seat] += 1;
                if self.own_turns[seat] <= 5 {
                    self.mana[seat].early_turns += 1;
                }
            }
            Event::ZoneChange {
                def,
                controller,
                to,
                new,
                ..
            } => {
                self.objects
                    .remember(*new, *def, usize::from(controller.0))?;
                if let ZoneId::Hand(player) = to {
                    let seat = usize::from(player.0);
                    if self.turn >= 1
                        && self.tracked(seat)
                        && !self.pool.get(*def).token
                        && !self.commanders[seat].contains(def)
                    {
                        self.cards[seat].entry(*def).or_insert((self.turn, None));
                    }
                }
            }
            Event::SpellCast {
                player,
                object,
                def,
            } => {
                let seat = usize::from(player.0);
                self.objects.remember(*object, *def, seat)?;
                self.cast(seat, *def);
                if self.want.interaction && is_counterspell(self.pool, *def) {
                    self.inter[seat].counterspells += 1;
                }
            }
            Event::LandPlayed { player, object, .. } => {
                let seat = usize::from(player.0);
                self.mana[seat].lands_played += 1;
                if self.active == Some(seat) {
                    self.landed = true;
                }
                if let Some((def, _)) = self.objects.lookup(*object)? {
                    self.cast(seat, def);
                }
            }
            Event::Countered { object } => {
                if let Some((_, seat)) = self.objects.lookup(*object)? {
                    self.inter[seat].countered += 1;
                }
            }
            Event::BecameTarget {
                target, controller, ..
            } => {
                if let Some((_, owner)) = self.objects.lookup(*target)?
                    && owner != usize::from(controller.0)
                {
                    self.inter[usize::from(controller.0)].targeted_opponents += 1;
                }
            }
            Event::ManaAdded { player, .. } => self.mana[usize::from(player.0)].mana_produced += 1,
            _ => {}
        }
        Ok(())
    }
    pub fn finish(mut self) -> Facts {
        self.close_turn();
        let want = self.want;
        let pool = self.pool;
        Facts {
            cards: want.card_seats.iter().any(|t| *t).then(|| {
                self.cards
                    .into_iter()
                    .enumerate()
                    .filter(|(seat, _)| want.card_seats.get(*seat).copied().unwrap_or(false))
                    .map(|(seat, cards)| SeatCards {
                        seat,
                        cards: cards
                            .into_iter()
                            .map(|(def, (seen, cast))| CardFact {
                                name: pool.get(def).name.clone(),
                                seen,
                                cast,
                            })
                            .collect(),
                    })
                    .collect()
            }),
            interaction: want.interaction.then_some(self.inter),
            mana: want.mana.then_some(self.mana),
        }
    }
}
/// Legacy entry point: complete buffered events, identical collector semantics.
pub fn extract(
    game: &Game,
    hands: &[Vec<DefId>],
    commanders: &[Vec<DefId>],
    want: Want<'_>,
) -> Facts {
    extract_events(
        game.card_pool(),
        game.player_count(),
        game.events(),
        hands,
        commanders,
        want,
    )
}
/// Borrowed and owned event iterators share the same incremental collector.
pub fn extract_events<I>(
    pool: &CardPool,
    n: usize,
    events: I,
    hands: &[Vec<DefId>],
    commanders: &[Vec<DefId>],
    want: Want<'_>,
) -> Facts
where
    I: IntoIterator,
    I::Item: Borrow<Event>,
{
    let mut accumulator = FactsAccumulator::new(pool, n, hands, commanders, want);
    for event in events {
        accumulator.push(event.borrow());
    }
    accumulator.finish()
}

/// Fallible original-history extraction. The host controls object-map storage;
/// all rows must be acknowledged/readable before returning any report facts.
/// Partial accumulations are discarded on archive/storage failure.
pub fn extract_history_with_objects<S: ObjectFactStore>(
    game: &Game,
    hands: &[Vec<DefId>],
    commanders: &[Vec<DefId>],
    want: Want<'_>,
    objects: S,
) -> HistoryResult<Facts> {
    let mut accumulator = FactsAccumulator::with_objects(
        game.card_pool(),
        game.player_count(),
        hands,
        commanders,
        want,
        objects,
    );
    game.visit_event_history(0..game.logged_event_count(), |_, event| {
        accumulator.try_push(event)
    })?;
    Ok(accumulator.finish())
}
