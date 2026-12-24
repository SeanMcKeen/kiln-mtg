//! Opening-hand statistics need counts, not a retained corpus of hands.
use super::*;
use std::{collections::BTreeSet, sync::atomic::AtomicBool};

#[derive(Debug)]
pub struct OpeningHandAccumulator {
    deck: String,
    hands: u64,
    players: Option<usize>,
    kept: BTreeMap<u32, u64>,
    features: Vec<(String, BTreeSet<String>, u64)>,
}
impl OpeningHandAccumulator {
    pub fn new(spec: &Spec, deck: &str) -> Result<Self, ExperimentError> {
        if spec.mode != Mode::OpeningHands || !spec.decks.iter().any(|d| d.id == deck) {
            return Err(failure("opening-hand accumulator requires a frozen deck"));
        }
        Ok(Self {
            deck: deck.into(),
            hands: 0,
            players: None,
            kept: BTreeMap::new(),
            features: spec
                .opening_hands
                .iter()
                .flat_map(|o| &o.features)
                .map(|(name, cards)| {
                    (
                        name.clone(),
                        cards.iter().map(|c| c.to_lowercase()).collect(),
                        0,
                    )
                })
                .collect(),
        })
    }
    pub fn observe(
        &mut self,
        record: &GameRecord,
        cancel: &AtomicBool,
    ) -> Result<(), ExperimentError> {
        crate::experiment::control::check(cancel)?;
        if record.config != self.deck {
            return Err(failure("opening-hand record differs from accumulator deck"));
        }
        let kept = *record
            .mulligans
            .first()
            .ok_or_else(|| failure("opening-hand record omits mulligans"))?;
        self.hands = self
            .hands
            .checked_add(1)
            .ok_or_else(|| failure("opening-hand count overflow"))?;
        self.players.get_or_insert(record.seats.len());
        *self.kept.entry(kept).or_default() += 1;
        if self.features.is_empty() {
            return Ok(());
        }
        let mut hand = BTreeSet::new();
        for (index, card) in record.hand.iter().flatten().enumerate() {
            if index.is_multiple_of(128) {
                crate::experiment::control::check(cancel)?;
            }
            hand.insert(card.to_lowercase());
        }
        for (index, (_, wanted, count)) in self.features.iter_mut().enumerate() {
            if index.is_multiple_of(128) {
                crate::experiment::control::check(cancel)?;
            }
            if !hand.is_disjoint(wanted) {
                *count += 1;
            }
        }
        Ok(())
    }
    pub fn finish(self, cancel: &AtomicBool) -> Result<OpeningHandStats, ExperimentError> {
        crate::experiment::control::check(cancel)?;
        let most = self.kept.last_key_value().map_or(0, |(key, _)| *key);
        let mut kept_at = Vec::new();
        for index in 0..=most {
            if index.is_multiple_of(128) {
                crate::experiment::control::check(cancel)?;
            }
            kept_at.push(rate(
                self.kept.get(&index).copied().unwrap_or(0),
                self.hands,
            ));
        }
        let mut features = BTreeMap::new();
        for (index, (name, _, count)) in self.features.into_iter().enumerate() {
            if index.is_multiple_of(128) {
                crate::experiment::control::check(cancel)?;
            }
            features.insert(name, rate(count, self.hands));
        }
        Ok(OpeningHandStats {
            deck: self.deck,
            hands: self.hands,
            hand_sizes: hand_sizes(most as usize, self.players.unwrap_or(4)),
            kept_at,
            features,
        })
    }
}
fn failure(message: &str) -> ExperimentError {
    ExperimentError::Run(message.into())
}
