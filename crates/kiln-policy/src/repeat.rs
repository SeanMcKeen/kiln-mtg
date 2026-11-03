//! Repeated activations (M13 13.1, ADR-0015, Q49).
//!
//! The baselines used to activate each ability at most once a turn, which
//! ended loops that change nothing (a free re-equip, Basalt Monolith paying
//! for its own untap, Q37) but also every combo that uses an ability twice:
//! Kinnan with Basalt Monolith, Isochron Scepter with Dramatic Reversal,
//! Kiki-Jiki with Deceiver Exarch, Walking Ballista with Heliod, Aetherflux
//! Reservoir with Exquisite Blood, Najeela's extra combats.
//!
//! Now an ability's first activation in a turn is free, as before, and a
//! repeat is allowed in the same step while the player's public position
//! has improved since that ability's last activation ([`Progress`]): an
//! opponent lost life, cards or the game; the player gained life, mana,
//! permanents, counters or cards; or cast another spell. A loop that
//! changes none of these stops after one round. [`REPEAT_BUDGET`] bounds the
//! rest, and long loops reach the engine's shortcuts (CR 732.2a), which
//! repeat them in one step.
//!
//! Combos loop within a step. In a later step the position has usually moved
//! for other reasons (combat damage, a draw), so an ability used earlier in
//! the turn stays used, as before; Najeela's next combat has the same steps,
//! so her extra combats repeat.
//!
//! Everything read here is public (CR 400.2): life, poison, hand and library
//! sizes, mana pools, permanents, counters and spells cast this turn.

use kiln_engine::{PlayerView, Step};
use kiln_types::{ObjectId, PlayerId};

/// Activations of one ability in one turn.
pub const REPEAT_BUDGET: u32 = 64;

/// The player's public position, as quantities that are better when larger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Progress([i64; 10]);

impl Progress {
    /// `view.me()`'s position.
    pub fn of(view: &PlayerView<'_>) -> Self {
        let me = view.me();
        let mut q = [0i64; 10];
        for i in 0..view.player_count() {
            let p = view.player(PlayerId(u8::try_from(i).unwrap_or(u8::MAX)));
            let size = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
            if p.id == me {
                q[4] = p.life;
                q[5] = p.mana_pool.iter().map(|m| i64::from(*m)).sum();
                q[8] = size(p.hand_count);
            } else if !p.in_game {
                q[0] += 1;
            } else {
                q[1] -= p.life;
                q[2] += i64::from(p.poison);
                q[3] -= size(p.library_count);
            }
        }
        for id in view.battlefield() {
            let Some(o) = view.object(*id) else { continue };
            if o.controller != me {
                continue;
            }
            q[6] += 1;
            q[7] += o.counters.iter().map(|(_, n)| i64::from(*n)).sum::<i64>();
        }
        q[9] = i64::try_from(view.spells_cast_this_turn(me)).unwrap_or(i64::MAX);
        Self(q)
    }

    /// Whether some quantity is larger than it was in `earlier`.
    pub fn improves_on(&self, earlier: &Self) -> bool {
        self.0.iter().zip(&earlier.0).any(|(now, then)| now > then)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Record {
    source: ObjectId,
    ability: u8,
    count: u32,
    step: Step,
    at: Progress,
}

/// The abilities a player activated this turn, and where they stood each
/// time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Repeats {
    turn: u32,
    records: Vec<Record>,
}

impl Repeats {
    /// Forgets the last game.
    pub fn clear(&mut self) {
        self.turn = 0;
        self.records.clear();
    }

    fn sync(&mut self, view: &PlayerView<'_>) {
        let turn = view.turn().number;
        if turn != self.turn {
            self.turn = turn;
            self.records.clear();
        }
    }

    fn find(&self, view: &PlayerView<'_>, source: ObjectId, ability: u8) -> Option<&Record> {
        (self.turn == view.turn().number)
            .then(|| {
                self.records
                    .iter()
                    .find(|r| r.source == source && r.ability == ability)
            })
            .flatten()
    }

    /// Whether activating `source`'s ability `ability` now is a first
    /// activation this turn, or a repeat that follows progress and fits the
    /// budget.
    pub fn allows(&self, view: &PlayerView<'_>, source: ObjectId, ability: u8) -> bool {
        match self.find(view, source, ability) {
            None => true,
            Some(r) => {
                r.count < REPEAT_BUDGET
                    && r.step == view.turn().step
                    && Progress::of(view).improves_on(&r.at)
            }
        }
    }

    /// Notes that the player activates it now.
    pub fn record(&mut self, view: &PlayerView<'_>, source: ObjectId, ability: u8) {
        self.sync(view);
        let at = Progress::of(view);
        let step = view.turn().step;
        match self
            .records
            .iter_mut()
            .find(|r| r.source == source && r.ability == ability)
        {
            Some(r) => {
                r.count += 1;
                r.step = step;
                r.at = at;
            }
            None => self.records.push(Record {
                source,
                ability,
                count: 1,
                step,
                at,
            }),
        }
    }

    /// How often it was activated this turn.
    pub fn times(&self, view: &PlayerView<'_>, source: ObjectId, ability: u8) -> u32 {
        self.find(view, source, ability).map_or(0, |r| r.count)
    }

    /// Whether it was activated this turn at all.
    pub fn used(&self, view: &PlayerView<'_>, source: ObjectId, ability: u8) -> bool {
        self.find(view, source, ability).is_some()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kiln_engine::{CardPool, Game, GameBuilder, Step};

    use super::*;

    fn game(opponent_life: i64, turn: u32, step: Step) -> Game {
        GameBuilder::new(Arc::new(CardPool::test_set()), 2)
            .life(PlayerId(1), opponent_life)
            .turn(turn, PlayerId(0), step)
            .build()
    }

    #[test]
    fn progress_is_any_quantity_getting_better() {
        let (a, b) = (
            game(20, 3, Step::PrecombatMain),
            game(19, 3, Step::PrecombatMain),
        );
        let pa = Progress::of(&a.view(PlayerId(0)));
        let pb = Progress::of(&b.view(PlayerId(0)));
        assert!(pb.improves_on(&pa), "an opponent lost life");
        assert!(!pa.improves_on(&pb));
        assert!(!pa.improves_on(&pa), "nothing changed");
    }

    #[test]
    fn repeats_need_progress_in_the_same_step() {
        let source = ObjectId {
            index: 0,
            generation: 0,
        };
        let mut r = Repeats::default();
        let start = game(20, 3, Step::PrecombatMain);
        assert!(
            r.allows(&start.view(PlayerId(0)), source, 1),
            "a first activation"
        );
        r.record(&start.view(PlayerId(0)), source, 1);
        assert!(
            !r.allows(&start.view(PlayerId(0)), source, 1),
            "no progress"
        );
        let hit = game(19, 3, Step::PrecombatMain);
        assert!(
            r.allows(&hit.view(PlayerId(0)), source, 1),
            "progress, same step"
        );
        let later = game(19, 3, Step::PostcombatMain);
        assert!(
            !r.allows(&later.view(PlayerId(0)), source, 1),
            "used earlier this turn"
        );
        let next = game(20, 4, Step::PrecombatMain);
        assert!(r.allows(&next.view(PlayerId(0)), source, 1), "a new turn");
        assert_eq!(r.times(&hit.view(PlayerId(0)), source, 1), 1);
    }
}
